//! The part of a log that is kept to be shown. It is limited, however much a runner prints (TUI-33).

use std::collections::VecDeque;

use fartlek_api::runners::v1::LogPiece;
use fartlek_core::runner::log::spelled_out;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// How many lines are kept at most. This is far more than anybody scrolls through, and about what the
/// last two or three jobs print.
pub const MOST_LINES: usize = 50_000;

/// How many bytes they have at most, with what it takes to keep them.
pub const MOST_BYTES: usize = 16 * 1024 * 1024;

/// A line that is longer goes on in another one. A runner can print for ever without ending a line.
const LONGEST: usize = 64 * 1024;

/// How far apart the places are that a tab goes to.
const TAB: usize = 8;

/// Every line has a number, which it keeps when older ones are dropped.
#[derive(Default)]
pub struct Lines {
    kept: VecDeque<Line>,
    /// The number of the first that is kept.
    first: u64,
    bytes: usize,
    /// Whether the last line goes on in the next piece.
    is_open: bool,
}

pub struct Line {
    /// Safe to show, and without tabs.
    pub text: String,
    /// Whether the runner printed it. Otherwise it says that something is missing.
    pub is_printed: bool,
}

impl Line {
    fn size(&self) -> usize {
        self.text.capacity() + size_of::<Self>()
    }
}

impl Lines {
    /// The number of the first line that is kept.
    pub fn first(&self) -> u64 {
        self.first
    }

    /// The number that the next line will have.
    pub fn end(&self) -> u64 {
        self.first + self.kept.len() as u64
    }

    pub fn is_empty(&self) -> bool {
        self.kept.is_empty()
    }

    pub fn get(&self, number: u64) -> Option<&Line> {
        let index = number.checked_sub(self.first)?;
        self.kept.get(usize::try_from(index).ok()?)
    }

    /// Adds what the runner printed.
    pub fn add(&mut self, piece: &LogPiece) {
        let mut text = spelled_out(&piece.text, !piece.continues);
        let last = self.kept.back_mut().filter(|_| self.is_open);
        let last = last.filter(|last| last.text.len() + text.len() <= LONGEST);
        if text.contains('\t') {
            let before = last.as_ref().map_or(0, |last| last.text.width());
            text = without_tabs(&text, before);
        }
        match last {
            Some(last) => {
                self.bytes -= last.size();
                last.text += &text;
                self.bytes += last.size();
            }
            None => self.push(Line {
                text,
                is_printed: true,
            }),
        }
        self.is_open = piece.continues;
        self.limit();
    }

    /// Says that something is missing here, because it was deleted before it was read (RUN-77).
    pub fn missed(&mut self) {
        self.push(Line {
            text: "Some lines are missing here. The runner prints faster than they could be read."
                .to_owned(),
            is_printed: false,
        });
        self.is_open = false;
        self.limit();
    }

    fn push(&mut self, line: Line) {
        self.bytes += line.size();
        self.kept.push_back(line);
    }

    /// Drops the oldest until the rest is within the limits.
    fn limit(&mut self) {
        while self.kept.len() > MOST_LINES || self.bytes > MOST_BYTES {
            let Some(oldest) = self.kept.pop_front() else {
                return;
            };
            self.bytes -= oldest.size();
            self.first += 1;
        }
    }

    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        let all: usize = self.kept.iter().map(Line::size).sum();
        assert_eq!(self.bytes, all);
        all
    }
}

/// Puts spaces in the place of tabs, as a terminal does, in a line that has so many columns already.
fn without_tabs(text: &str, before: usize) -> String {
    let mut column = before;
    let mut spaced = String::with_capacity(text.len() + TAB);
    for letter in text.chars() {
        if letter == '\t' {
            let spaces = TAB - column % TAB;
            spaced.extend(std::iter::repeat_n(' ', spaces));
            column += spaces;
        } else {
            spaced.push(letter);
            column += letter.width().unwrap_or(0);
        }
    }
    spaced
}

/// Cuts a line into rows of at most so many columns, as a terminal does. There is at least one.
pub fn rows(text: &str, width: usize) -> impl Iterator<Item = &str> {
    let mut rest = Some(text);
    std::iter::from_fn(move || {
        let text = rest?;
        let mut used = 0;
        for (at, letter) in text.char_indices() {
            used += letter.width().unwrap_or(0);
            // A letter that is wider than the window has a row of its own.
            if used > width && at > 0 {
                let (row, after) = text.split_at(at);
                rest = Some(after);
                return Some(row);
            }
        }
        rest = None;
        Some(text)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece(text: &[u8], continues: bool) -> LogPiece {
        LogPiece {
            text: text.to_vec(),
            continues,
            ..Default::default()
        }
    }

    fn texts(lines: &Lines) -> Vec<&str> {
        let numbers = lines.first()..lines.end();
        numbers
            .filter_map(|number| Some(lines.get(number)?.text.as_str()))
            .collect()
    }

    #[test]
    fn tui_32_run_76_a_line_is_put_together_and_can_do_nothing_to_the_terminal() {
        let mut lines = Lines::default();
        lines.add(&piece(b"ab\tc", true));
        lines.add(&piece(b"d\te\r", false));
        lines.add(&piece(b"", false));
        lines.add(&piece(b"\x1b[2J\xff\r!", false));
        let expected = ["ab      cd      e", "", "\\u{1b}[2J\\xff\\r!"];
        assert_eq!(texts(&lines), expected);
        // What is missing belongs to neither line.
        lines.add(&piece(b"begun", true));
        lines.missed();
        lines.add(&piece(b"ended", false));
        let texts = texts(&lines);
        assert_eq!((texts[3], texts[5]), ("begun", "ended"));
        assert!(texts[4].starts_with("Some lines are missing here."));
    }

    #[test]
    fn tui_33_no_more_is_kept_than_the_limits_allow() {
        let mut lines = Lines::default();
        // More bytes than are kept, in fewer lines.
        let long = piece(&[b'a'; 1000], false);
        for _ in 0..20_000 {
            lines.add(&long);
        }
        assert!(lines.bytes() <= MOST_BYTES);
        assert_eq!(lines.end(), 20_000);
        assert!(lines.first() > 0);
        // More lines than are kept.
        for number in 0..60_000 {
            lines.add(&piece(number.to_string().as_bytes(), false));
        }
        assert_eq!(lines.end() - lines.first(), MOST_LINES as u64);
        assert_eq!(texts(&lines).last(), Some(&"59999"));
        assert!(lines.bytes() <= MOST_BYTES);
        // A line that never ends.
        let endless = piece(&[b'\x1b'; 8 * 1024], true);
        for _ in 0..1000 {
            lines.add(&endless);
        }
        assert!(lines.bytes() <= MOST_BYTES);
        assert!(texts(&lines).iter().all(|text| text.len() <= LONGEST));
    }

    #[test]
    fn tui_32_a_line_is_cut_into_rows_of_the_windows_width() {
        let rows = |text, width| rows(text, width).collect::<Vec<_>>();
        assert_eq!(rows("abcdefgh", 3), ["abc", "def", "gh"]);
        assert_eq!(rows("abc", 3), ["abc"]);
        assert_eq!(rows("", 3), [""]);
        assert_eq!(rows("日本語", 5), ["日本", "語"]);
        assert_eq!(rows("日本", 1), ["日", "本"]);
    }
}
