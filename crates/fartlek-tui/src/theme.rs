//! What each look means. Views use these and no colours of their own, so that a colour means one
//! thing everywhere (TUI-10, TUI-11).
//!
//! They are the terminal's own colours, which its owner chose to be readable on its background
//! (TUI-7).

use ratatui::style::{Color, Modifier, Style};

/// All is well.
pub const GOOD: Style = Style::new().fg(Color::Green);

/// Work is in progress.
pub const WORKING: Style = Style::new().fg(Color::Blue);

/// A person is needed. Nothing else is amber (TUI-11).
pub const NEEDS_SOMEONE: Style = Style::new().fg(Color::Yellow);

/// It failed, and does not come back by itself.
pub const BROKEN: Style = Style::new().fg(Color::Red);

/// It matters less than what is around it.
pub const QUIET: Style = Style::new().add_modifier(Modifier::DIM);

/// It matters more than what is around it: names, keys, commands to type.
pub const STRONG: Style = Style::new().add_modifier(Modifier::BOLD);

pub const NEEDS_SOMEONE_SYMBOL: &str = "▲";
pub const GOOD_SYMBOL: &str = "●";
pub const BROKEN_SYMBOL: &str = "✗";

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// How long each picture of the spinner is there.
pub const SPINNER_TURN: std::time::Duration = std::time::Duration::from_millis(100);

/// The symbol of work in progress, and the only thing that moves (TUI-12).
pub fn spinner(now: std::time::SystemTime) -> &'static str {
    let since = now.duration_since(std::time::UNIX_EPOCH);
    let turns = since.unwrap_or_default().as_millis() / SPINNER_TURN.as_millis();
    SPINNER[(turns % SPINNER.len() as u128) as usize]
}
