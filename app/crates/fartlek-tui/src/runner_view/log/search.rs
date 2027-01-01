//! Looking for something in a log.

use std::ops::Range;

use crossterm::event::KeyCode;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::Place;
use super::lines::Lines;
use crate::keys::{Binding, Key};
use crate::table::shorten;
use crate::theme;

pub struct Search {
    /// Large and small letters are the same.
    pub words: String,
    /// Whether it is being typed.
    pub is_typed: bool,
    /// The line where it was found last.
    pub at: Option<u64>,
    /// Whether no line had it when it was last looked for.
    pub failed: bool,
    /// Where the window was when this began, and whether it followed.
    pub before: (Place, bool),
}

/// What keys do while it is typed. All others are what is typed.
#[derive(Clone, Copy)]
pub enum Typing {
    Keep,
    Drop,
}

pub const KEYS: &[Binding<Typing>] = &[
    Binding {
        on: &[Key::of(KeyCode::Enter)],
        action: Typing::Keep,
        shown: "Enter",
        hint: "Enter keep",
        help: "stay there. Then n goes to the next line with it",
    },
    Binding {
        on: &[Key::of(KeyCode::Esc)],
        action: Typing::Drop,
        shown: "Esc",
        hint: "Esc go back",
        help: "go back to where you were",
    },
];

/// How much of it is shown at the bottom, once it is typed.
const LONGEST_WORDS: usize = 20;

impl Search {
    pub fn from(before: (Place, bool)) -> Self {
        Self {
            words: String::new(),
            is_typed: true,
            at: None,
            failed: false,
            before,
        }
    }

    /// The log begins again, and nothing is where it was.
    pub fn forget(&mut self) {
        self.at = None;
        self.failed = false;
        self.before = (Place::default(), true);
    }

    /// The first of these lines that has it.
    pub fn down(&self, lines: &Lines, mut among: Range<u64>) -> Option<u64> {
        among.find(|line| self.is_in(lines, *line))
    }

    /// The last of these lines that has it.
    pub fn up(&self, lines: &Lines, among: Range<u64>) -> Option<u64> {
        among.rev().find(|line| self.is_in(lines, *line))
    }

    fn is_in(&self, lines: &Lines, line: u64) -> bool {
        let line = lines.get(line);
        line.is_some_and(|line| found(&line.text, &self.words).next().is_some())
    }

    pub fn status(&self) -> Line<'static> {
        let words = match self.is_typed {
            true => self.words.clone(),
            false => shorten(&self.words, LONGEST_WORDS),
        };
        let mut status = Line::styled(format!("/{words}"), Style::new());
        status.spans[0].style = theme::STRONG;
        if self.is_typed {
            // Where the next letter goes.
            status.push_span(Span::styled(" ", Modifier::REVERSED));
        }
        if self.failed {
            status.push_span(Span::raw(if self.is_typed { "  " } else { ": " }));
            status.push_span(Span::raw("no line has it"));
        }
        status
    }
}

/// Where these words are in a text, in bytes. Nothing is nowhere.
pub fn found(text: &str, words: &str) -> impl Iterator<Item = Range<usize>> {
    let small = |c: char| c.to_lowercase().next().unwrap_or(c);
    let words: Vec<_> = words.chars().map(small).collect();
    let mut from = 0;
    std::iter::from_fn(move || {
        let first = words.first()?;
        for (start, letter) in text[from..].char_indices() {
            if small(letter) != *first {
                continue;
            }
            let start = from + start;
            let mut rest = text[start..].char_indices();
            let has_all = words
                .iter()
                .all(|word| rest.next().is_some_and(|(_, c)| small(c) == *word));
            if has_all {
                let end = rest.next().map_or(text.len(), |(after, _)| start + after);
                from = end;
                return Some(start..end);
            }
        }
        from = text.len();
        None
    })
}

/// The part of a line that is shown where there is room for so many columns.
pub struct Part {
    pub range: Range<usize>,
    /// Whether something is cut off before it, which takes a column to say, and after it.
    pub has_before: bool,
    pub has_after: bool,
}

/// Cuts a line short. If `mark` would not be in the part from the beginning, it is another part.
pub fn part(text: &str, mark: Option<Range<usize>>, width: usize) -> Part {
    let whole = Part {
        range: 0..text.len(),
        has_before: false,
        has_after: false,
    };
    if text.width() <= width {
        return whole;
    }
    let end = fits(text, width - 1);
    let Some(mark) = mark.filter(|mark| mark.end > end) else {
        return Part {
            range: 0..end,
            has_after: true,
            ..whole
        };
    };
    // Some of what is before it shows where it is.
    let before = width / 3;
    let mut start = mark.start;
    let mut used = 0;
    for (at, letter) in text[..mark.start].char_indices().rev() {
        used += letter.width().unwrap_or(0);
        if used > before {
            break;
        }
        start = at;
    }
    let rest = &text[start..];
    let has_after = rest.width() > width - 1;
    let end = match has_after {
        true => start + fits(rest, width - 2),
        false => text.len(),
    };
    Part {
        range: start..end,
        has_before: true,
        has_after,
    }
}

/// How many bytes of a text fit in so many columns.
fn fits(text: &str, width: usize) -> usize {
    let mut used = 0;
    let too_far = text.char_indices().find(|(_, letter)| {
        used += letter.width().unwrap_or(0);
        used > width
    });
    too_far.map_or(text.len(), |(at, _)| at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tui_32_words_are_found_whatever_the_size_of_their_letters() {
        let found = |text: &str, words| -> Vec<_> {
            let found = found(text, words);
            found.map(|range| text[range].to_owned()).collect()
        };
        assert_eq!(found("Error: an ERROR", "error"), ["Error", "ERROR"]);
        assert_eq!(found("aaaa", "AA"), ["aa", "aa"]);
        assert_eq!(found("aab", "ab"), ["ab"]);
        assert_eq!(found("日本語 √ Ärger", "ä"), ["Ä"]);
        assert_eq!(found("日本語", "本語"), ["本語"]);
        assert!(found("text", "").is_empty());
        assert!(found("tex", "text").is_empty());
    }

    #[test]
    fn tui_32_a_line_is_cut_so_that_what_was_found_is_shown() {
        let cut = |text: &str, words: &str, width| {
            let mark = found(text, words).next();
            let part = part(text, mark, width);
            let edge = |is_there| if is_there { "…" } else { "" };
            let shown = &text[part.range];
            format!("{}{shown}{}", edge(part.has_before), edge(part.has_after))
        };
        let text = "abcdefghijklmnopqrstuvwxyz";
        assert_eq!(cut(text, "", 26), text);
        assert_eq!(cut(text, "", 12), "abcdefghijk…");
        assert_eq!(cut(text, "jk", 12), "abcdefghijk…");
        assert_eq!(cut(text, "kl", 12), "…ghijklmnop…");
        assert_eq!(cut(text, "yz", 12), "…uvwxyz");
        for text in ["日本語日本語日本語x日本語日本語", text] {
            for width in 4..30 {
                assert!(cut(text, "x", width).width() <= width, "{width}");
            }
        }
    }
}
