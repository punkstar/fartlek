//! Keys, and what they do. A view lists its keys once, as [`Binding`]s. What a key does, the line
//! at the bottom and the help all come from that list, so they cannot disagree (TUI-3).

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

/// A key as a person thinks of it. A capital letter is a key of its own, without Shift.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    pub code: KeyCode,
    pub ctrl: bool,
}

impl Key {
    pub const fn of(code: KeyCode) -> Self {
        Self { code, ctrl: false }
    }

    pub const fn char(letter: char) -> Self {
        Self::of(KeyCode::Char(letter))
    }

    pub const fn ctrl(letter: char) -> Self {
        Self {
            code: KeyCode::Char(letter),
            ctrl: true,
        }
    }

    /// `None` for a key that is let go, and for combinations that Fartlek has no use for.
    pub fn pressed(event: KeyEvent) -> Option<Self> {
        let other = KeyModifiers::ALT | KeyModifiers::SUPER | KeyModifiers::META;
        if event.kind == KeyEventKind::Release || event.modifiers.intersects(other) {
            return None;
        }
        Some(Self {
            code: event.code,
            ctrl: event.modifiers.contains(KeyModifiers::CONTROL),
        })
    }
}

/// Keys that do the same thing.
pub struct Binding<A: 'static> {
    pub on: &'static [Key],
    pub action: A,
    /// How the keys are written, such as `j ↓`.
    pub shown: &'static str,
    /// A key and what it does in a word, for the line at the bottom, such as `? help`. Empty if only
    /// the help lists it.
    pub hint: &'static str,
    /// What the help says it does.
    pub help: &'static str,
}

/// What a key does here.
pub fn action<A: Copy>(bindings: &[Binding<A>], key: Key) -> Option<A> {
    let binding = bindings.iter().find(|binding| binding.on.contains(&key));
    binding.map(|binding| binding.action)
}

/// A binding, as it is shown to people.
#[derive(Clone, Copy, Debug)]
pub struct Shown {
    /// What a click on it presses.
    pub key: Option<Key>,
    pub shown: &'static str,
    pub hint: &'static str,
    pub help: &'static str,
}

impl<A> From<&Binding<A>> for Shown {
    fn from(binding: &Binding<A>) -> Self {
        Self {
            key: binding.on.first().copied(),
            shown: binding.shown,
            hint: binding.hint,
            help: binding.help,
        }
    }
}

pub fn shown<A>(bindings: &[Binding<A>]) -> Vec<Shown> {
    bindings.iter().map(Shown::from).collect()
}

/// What works on every screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Everywhere {
    Help,
    Palette,
    Back,
    Quit,
}

pub const EVERYWHERE: &[Binding<Everywhere>] = &[
    Binding {
        on: &[Key::char('?')],
        action: Everywhere::Help,
        shown: "?",
        hint: "? help",
        help: "show every key, or hide them again",
    },
    Binding {
        on: &[Key::char(':'), Key::ctrl('p')],
        action: Everywhere::Palette,
        shown: ": Ctrl-P",
        hint: "",
        help: "find an action or a runner by a few letters, and run it",
    },
    Binding {
        on: &[Key::of(KeyCode::Esc)],
        action: Everywhere::Back,
        shown: "Esc",
        hint: "",
        help: "go back one step",
    },
    Binding {
        on: &[Key::char('q'), Key::ctrl('c')],
        action: Everywhere::Quit,
        shown: "q Ctrl-C",
        hint: "q quit",
        help: "leave. The daemon and the runners go on",
    },
];
