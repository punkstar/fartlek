//! Sentences for people.

use std::time::SystemTime;

use ratatui::style::Style;
use ratatui::text::{Line, Span};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::machine::Trouble;
use crate::theme;

/// Has the commands in a sentence stand out. They stand between backticks, which stay, so that they
/// can be told without the style too.
pub fn prose(text: &str) -> Line<'_> {
    let spans = text.split_inclusive('`').enumerate().map(|(index, part)| {
        // Every second part is a command, with the backtick that ends it.
        match index % 2 {
            0 => Span::raw(part),
            _ => Span::styled(part, theme::STRONG),
        }
    });
    spans.collect()
}

/// What went wrong, and what to do. For what failed, and not for what waits for a person.
pub fn could_not(trouble: &Trouble) -> Vec<Line<'_>> {
    let Trouble { what, why, next } = trouble;
    let first = Line::from(vec![
        Span::styled(theme::BROKEN_SYMBOL, theme::BROKEN),
        Span::raw(format!(" Could not {what}, because {why}.")),
    ]);
    vec![first, Line::default(), prose(next)]
}

/// That something is not there yet.
pub fn waiting(now: SystemTime, what: &str) -> Vec<Line<'static>> {
    let line = vec![
        Span::styled(theme::spinner(now), theme::WORKING),
        Span::raw(format!(" {what}")),
    ];
    vec![Line::from(line)]
}

/// `1 runner`, `2 runners`.
pub fn count(number: usize, one: &str) -> String {
    match number {
        1 => format!("1 {one}"),
        _ => format!("{number} {one}s"),
    }
}

/// The same as [`prose`], in lines of at most so many columns, for a page that has to know how many
/// there are. A line ends between words, unless a word is longer than a line.
pub fn wrapped(text: &str, width: usize) -> Vec<Line<'static>> {
    let mut lines = vec![Line::default()];
    let mut used = 0;
    let mut in_command = false;
    for word in text.split(' ') {
        if used > 0 {
            if used + 1 + word.width() > width {
                lines.push(Line::default());
                used = 0;
            } else {
                add(&mut lines, ' ', look(in_command));
                used += 1;
            }
        }
        for letter in word.chars() {
            let columns = letter.width().unwrap_or(0);
            if used > 0 && used + columns > width {
                lines.push(Line::default());
                used = 0;
            }
            used += columns;
            let is_edge = letter == '`';
            add(&mut lines, letter, look(in_command || is_edge));
            in_command ^= is_edge;
        }
    }
    lines
}

/// Sentences beside a symbol.
pub fn marked(symbol: Span<'static>, text: &str, width: usize) -> Vec<Line<'static>> {
    beside(symbol, 2, wrapped(text, width.saturating_sub(2)))
}

/// Puts something before the first of these lines, and as much space before the others.
pub fn beside(
    first: Span<'static>,
    columns: usize,
    lines: Vec<Line<'static>>,
) -> Vec<Line<'static>> {
    let space = columns.saturating_sub(first.width());
    let mut before = vec![first, Span::raw(" ".repeat(space))];
    let mut beside = vec![];
    for line in lines {
        let mut spans = std::mem::replace(&mut before, vec![Span::raw(" ".repeat(columns))]);
        spans.extend(line.spans);
        beside.push(Line::from(spans));
    }
    beside
}

fn look(in_command: bool) -> Style {
    if in_command {
        theme::STRONG
    } else {
        Style::new()
    }
}

/// Adds a letter to the last line.
fn add(lines: &mut [Line<'static>], letter: char, style: Style) {
    let Some(line) = lines.last_mut() else { return };
    match line.spans.last_mut() {
        Some(span) if span.style == style => span.content.to_mut().push(letter),
        _ => line.push_span(Span::styled(letter.to_string(), style)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(text: &str, width: usize) -> Vec<String> {
        let lines = wrapped(text, width).into_iter();
        lines.map(|line| line.to_string()).collect()
    }

    #[test]
    fn tui_30_a_long_sentence_is_wrapped_and_its_commands_stand_out() {
        let text = "Run `fartlek start web`. Then wait.";
        assert_eq!(texts(text, 80), [text]);
        let expected = ["Run", "`fartlek", "start", "web`. Then", "wait."];
        assert_eq!(texts(text, 10), expected);
        let strong: Vec<_> = wrapped(text, 16)
            .iter()
            .flat_map(|line| &line.spans)
            .filter(|span| span.style == theme::STRONG)
            .map(|span| span.content.to_string())
            .collect();
        assert_eq!(strong, ["`fartlek", "start web`"]);
        // A word that is too long for any line, and letters that are two columns wide.
        assert_eq!(texts("ab abcdef", 4), ["ab", "abcd", "ef"]);
        assert_eq!(texts("日本語", 4), ["日本", "語"]);
        assert_eq!(texts("", 4), [""]);
    }
}
