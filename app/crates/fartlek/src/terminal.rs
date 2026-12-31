//! What each output stream can show (CLI-3).

use std::env;
use std::io::IsTerminal;
use std::os::fd::AsFd;

use clap::ValueEnum;

/// The width used for a terminal that does not say how wide it is.
const USUAL_WIDTH: usize = 80;

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum When {
    /// When the output is a terminal that shows colour.
    Auto,
    Always,
    Never,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stream {
    pub color: bool,
    /// Whether text can link to a page.
    pub links: bool,
    /// How many columns fit on a line. `None` when it is not a terminal, and any number do.
    pub width: Option<usize>,
    /// Whether it is a terminal where what is already there can be drawn again.
    pub live: bool,
}

impl Stream {
    pub fn detect(stream: impl AsFd + IsTerminal, color: When) -> Self {
        let terminal = stream.is_terminal();
        let set = |name| env::var_os(name).is_some_and(|value| !value.is_empty());
        let dumb = env::var_os("TERM").is_some_and(|term| term == "dumb");
        let width = || match rustix::termios::tcgetwinsize(&stream) {
            Ok(size) if size.ws_col > 0 => usize::from(size.ws_col),
            _ => USUAL_WIDTH,
        };
        Self {
            color: shows_color(color, terminal, set("NO_COLOR") || dumb),
            links: terminal && !dumb && supports_hyperlinks::supports_hyperlinks(),
            width: terminal.then(width),
            live: terminal && !dumb,
        }
    }
}

/// How many lines fit on a terminal, if it says.
pub fn rows(stream: impl AsFd) -> Option<usize> {
    let size = rustix::termios::tcgetwinsize(stream).ok()?;
    (size.ws_row > 0).then_some(usize::from(size.ws_row))
}

fn shows_color(asked: When, terminal: bool, turned_off: bool) -> bool {
    match asked {
        When::Always => true,
        When::Never => false,
        When::Auto => terminal && !turned_off,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_3_colour_needs_a_terminal_unless_it_is_asked_for() {
        assert!(shows_color(When::Auto, true, false));
        assert!(!shows_color(When::Auto, false, false));
        assert!(!shows_color(When::Auto, true, true));
        assert!(shows_color(When::Always, false, true));
        assert!(!shows_color(When::Never, true, false));
    }
}
