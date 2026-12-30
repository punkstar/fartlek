//! Sentences for people.

use ratatui::text::{Line, Span};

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

/// `1 runner`, `2 runners`.
pub fn count(number: usize, one: &str) -> String {
    match number {
        1 => format!("1 {one}"),
        _ => format!("{number} {one}s"),
    }
}
