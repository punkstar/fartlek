//! Which part of a page that is longer than the window is shown.

use crossterm::event::KeyCode;

use crate::keys::{Binding, Key};

#[derive(Default)]
pub struct Scroll {
    /// How many lines are above the window.
    above: usize,
}

#[derive(Clone, Copy)]
pub enum Move {
    Down,
    Up,
    First,
    Last,
}

/// The keys of a page that has nothing to choose.
pub const KEYS: &[Binding<Move>] = &[
    Binding {
        on: &[Key::char('j'), Key::of(KeyCode::Down)],
        action: Move::Down,
        shown: "j ↓",
        hint: "j down",
        help: "go down",
    },
    Binding {
        on: &[Key::char('k'), Key::of(KeyCode::Up)],
        action: Move::Up,
        shown: "k ↑",
        hint: "k up",
        help: "go up",
    },
    Binding {
        on: &[Key::char('g'), Key::of(KeyCode::Home)],
        action: Move::First,
        shown: "g Home",
        hint: "",
        help: "go to the beginning",
    },
    Binding {
        on: &[Key::char('G'), Key::of(KeyCode::End)],
        action: Move::Last,
        shown: "G End",
        hint: "",
        help: "go to the end",
    },
];

impl Scroll {
    pub fn above(&self) -> usize {
        self.above
    }

    /// Moves in a page of `all` lines, of which `room` are in the window.
    pub fn go(&mut self, to: Move, all: usize, room: usize) {
        match to {
            Move::Down => self.go_by(1, all, room),
            Move::Up => self.go_by(-1, all, room),
            Move::First => self.above = 0,
            Move::Last => self.go_by(isize::MAX, all, room),
        }
    }

    /// With zero, it only makes sure that the window is not behind the end.
    pub fn go_by(&mut self, by: isize, all: usize, room: usize) {
        let most = all.saturating_sub(room);
        self.above = self.above.saturating_add_signed(by).min(most);
    }
}
