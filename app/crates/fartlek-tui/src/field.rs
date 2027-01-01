//! A line that a person types into.

use crossterm::event::KeyCode;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::keys::Key;

/// Text is typed at its end, as in the filter of the dashboard.
#[derive(Clone, Debug, Default)]
pub struct Field {
    text: String,
}

impl Field {
    pub fn with(text: String) -> Self {
        Self { text }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Returns whether the key was one that types.
    pub fn press(&mut self, key: Key) -> bool {
        match key.code {
            KeyCode::Backspace => _ = self.text.pop(),
            KeyCode::Char('u') if key.ctrl => self.text.clear(),
            KeyCode::Char(letter) if !key.ctrl => self.text.push(letter),
            _ => return false,
        }
        true
    }

    pub fn paste(&mut self, text: &str) {
        self.text.extend(text.chars().filter(|c| !c.is_control()));
    }

    /// Draws it in one line. Of a text that is too long for it, the end is shown, where the next letter
    /// goes if it `is_typed` into.
    pub fn draw(&self, is_typed: bool, area: Rect, frame: &mut Buffer) {
        let shown = self.end(area.width.saturating_sub(1).into());
        frame.set_string(area.x, area.y, shown, Style::new());
        if is_typed && area.width > 0 {
            let x = area.x + shown.width() as u16;
            frame.set_string(x, area.y, " ", Modifier::REVERSED);
        }
    }

    /// As much of its end as so many columns have room for.
    pub fn end(&self, room: usize) -> &str {
        let mut shown = self.text.as_str();
        while shown.width() > room {
            let first = shown.chars().next().map_or(0, char::len_utf8);
            shown = &shown[first..];
            // What takes no room goes with the letter before it.
            while shown.chars().next().is_some_and(|c| c.width() == Some(0)) {
                shown = &shown[shown.chars().next().map_or(0, char::len_utf8)..];
            }
        }
        shown
    }
}
