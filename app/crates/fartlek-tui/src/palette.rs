//! Finds an action or a runner by a few letters, and runs it (TUI-71).
//!
//! An action is a key of the screen below, and running it presses that key there. So the palette can do
//! nothing that a key does not, and does it in the same way.

use crossterm::event::KeyCode;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use unicode_width::UnicodeWidthStr;

use crate::field::Field;
use crate::keys::{Binding, Key, Shown, action, shown};
use crate::list::{Order, rows};
use crate::prose::count;
use crate::table::shorten;
use crate::theme;
use crate::view::{Context, Next, View, page_in};

pub struct Palette {
    typed: Field,
    actions: Vec<Action>,
    /// The runners that an action is for.
    runners: Vec<String>,
    /// The place in the list, and how many lines are above the window.
    at: usize,
    above: usize,
}

/// What to do once the palette is closed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    /// Presses this key.
    Press(Key),
    /// Goes back to the dashboard, and presses it there.
    PressAtHome(Key),
    /// Asks whether to repair these runners.
    Repair(Vec<String>),
    /// Saves the fallback action's token for what these runners are for.
    FallbackToken(Vec<String>),
    /// Shows this runner.
    Runner(String),
}

struct Action {
    /// What the line at the bottom calls it.
    name: &'static str,
    key: &'static str,
    help: &'static str,
    choice: Choice,
}

/// One line of the list.
struct Item {
    symbol: &'static str,
    style: Style,
    name: String,
    about: String,
    key: &'static str,
    choice: Choice,
}

#[derive(Clone, Copy)]
enum Do {
    Run,
    Down,
    Up,
    Close,
}

const KEYS: &[Binding<Do>] = &[
    Binding {
        on: &[Key::of(KeyCode::Enter)],
        action: Do::Run,
        shown: "Enter",
        hint: "Enter run",
        help: "run the action, or show the runner",
    },
    Binding {
        on: &[Key::of(KeyCode::Down), Key::of(KeyCode::Tab)],
        action: Do::Down,
        shown: "↓",
        hint: "↓ down",
        help: "go to the next one",
    },
    Binding {
        on: &[Key::of(KeyCode::Up), Key::of(KeyCode::BackTab)],
        action: Do::Up,
        shown: "↑",
        hint: "↑ up",
        help: "go to the one before",
    },
    Binding {
        on: &[Key::of(KeyCode::Esc)],
        action: Do::Close,
        shown: "Esc",
        hint: "Esc close",
        help: "run nothing, and go back",
    },
];

/// Lines above the list: what is typed, whom the actions are for, and a free one.
const ABOVE_THE_LIST: u16 = 3;

/// How wide the column with the names is at most.
const WIDEST_NAME: usize = 24;

impl Action {
    /// `None` for keys that only move about, which are no use from here, and for those that only the help
    /// lists.
    fn of(shown: &Shown, choice: fn(Key) -> Choice) -> Option<Self> {
        let (_, name) = shown.hint.split_once(' ')?;
        let moves = matches!(name, "down" | "up");
        Some(Self {
            name,
            key: shown.shown,
            help: shown.help,
            choice: choice(shown.key.filter(|_| !moves)?),
        })
    }
}

impl Palette {
    /// `here` are the keys of the screen below, and `at_home` the ones that need no runner and work only on
    /// the dashboard.
    pub fn new(here: &[Shown], at_home: &[Shown], runners: Vec<String>) -> Self {
        let here = here.iter().filter_map(|key| Action::of(key, Choice::Press));
        let at_home = at_home.iter();
        let at_home = at_home.filter_map(|key| Action::of(key, Choice::PressAtHome));
        // The actions without a key.
        let repair = (!runners.is_empty()).then(|| Action {
            name: "repair",
            key: "",
            help: "install the runner anew, and register it again. It asks first",
            choice: Choice::Repair(runners.clone()),
        });
        let token = (!runners.is_empty()).then(|| Action {
            name: "fallback token",
            key: "",
            help: "save the token that the fallback action needs as a secret of the repository",
            choice: Choice::FallbackToken(runners.clone()),
        });
        Self {
            typed: Field::default(),
            actions: here.chain(at_home).chain(repair).chain(token).collect(),
            runners,
            at: 0,
            above: 0,
        }
    }

    /// Everything with every word that was typed. What is called that comes before what only has to do with
    /// it.
    fn items(&self, cx: Context) -> Vec<Item> {
        let typed = self.typed.text().to_lowercase();
        let words: Vec<_> = typed.split_whitespace().collect();
        let actions = self.actions.iter().map(|action| Item {
            symbol: " ",
            style: Style::new(),
            name: action.name.to_owned(),
            about: action.help.to_owned(),
            key: action.key,
            choice: action.choice.clone(),
        });
        let runners = rows(&cx.machine.known, Order::Name, "").into_iter();
        let runners = runners.map(|row| {
            let (symbol, style) = row.look(cx.now);
            Item {
                symbol,
                style,
                about: format!("{} · {}", row.word(), row.target),
                key: "",
                choice: Choice::Runner(row.name.clone()),
                name: row.name,
            }
        });
        let rank = |item: &Item| {
            let name = item.name.to_lowercase();
            let about = item.about.to_lowercase();
            let is_in_name = |word: &&str| name.contains(word);
            if words.iter().all(|word| name.starts_with(word)) {
                Some(0)
            } else if words.iter().all(is_in_name) {
                Some(1)
            } else {
                let is_there = |word: &&str| is_in_name(word) || about.contains(*word);
                words.iter().all(is_there).then_some(2)
            }
        };
        let all = actions.chain(runners);
        let mut items: Vec<_> = all.filter_map(|item| Some((rank(&item)?, item))).collect();
        items.sort_by_key(|(rank, _)| *rank);
        items.into_iter().map(|(_, item)| item).collect()
    }

    fn was_typed(&mut self) {
        (self.at, self.above) = (0, 0);
    }

    fn go_by(&mut self, by: isize, cx: Context) {
        let last = self.items(cx).len().saturating_sub(1);
        self.at = self.at.saturating_add_signed(by).min(last);
    }

    /// The part of the window that the list has.
    fn list(cx: Context) -> Rect {
        let page = page_in(cx.body);
        let above = ABOVE_THE_LIST.min(page.height);
        Rect {
            y: page.y + above,
            height: page.height - above,
            ..page
        }
    }
}

impl View for Palette {
    fn title(&self) -> &'static str {
        "Palette"
    }

    fn keys(&self) -> Vec<Shown> {
        shown(KEYS)
    }

    fn takes_text(&self) -> bool {
        true
    }

    fn press(&mut self, key: Key, cx: Context) -> Next {
        match action(KEYS, key) {
            Some(Do::Down) => self.go_by(1, cx),
            Some(Do::Up) => self.go_by(-1, cx),
            Some(Do::Close) => return Next::Back,
            Some(Do::Run) => {
                if let Some(item) = self.items(cx).into_iter().nth(self.at) {
                    return Next::Choose(item.choice);
                }
            }
            None if self.typed.press(key) => self.was_typed(),
            None => {}
        }
        Next::Stay
    }

    fn paste(&mut self, text: &str, _cx: Context) {
        self.typed.paste(text);
        self.was_typed();
    }

    /// The first click chooses, as everywhere. `Enter` runs it.
    fn click(&mut self, at: Position, cx: Context) {
        let list = Self::list(cx);
        let line = usize::from(at.y.saturating_sub(list.y));
        if list.contains(at) && self.above + line < self.items(cx).len() {
            self.at = self.above + line;
        }
    }

    fn scroll(&mut self, by: isize, cx: Context) {
        self.go_by(by, cx);
    }

    fn refresh(&mut self, cx: Context) {
        // Runners come and go while it is open.
        let all = self.items(cx).len();
        self.at = self.at.min(all.saturating_sub(1));
        let room = usize::from(Self::list(cx).height).max(1);
        let least = (self.at + 1).saturating_sub(room);
        let most = all.saturating_sub(room);
        self.above = self.above.min(self.at).max(least).min(most.max(least));
    }

    fn status(&self, cx: Context) -> Line<'static> {
        let all = self.actions.len() + cx.machine.known.runners.len();
        Line::raw(format!("{} of {all}", self.items(cx).len()))
    }

    fn draw(&self, cx: Context, frame: &mut Buffer) {
        let page = page_in(cx.body);
        frame.set_string(page.x, page.y, ":", theme::STRONG);
        let field = Rect::new(page.x + 2, page.y, page.width.saturating_sub(2), 1);
        self.typed.draw(true, field, frame);
        let whom = match &self.runners[..] {
            [] => String::new(),
            [only] => format!("What is done to a runner is done to {only}."),
            several => format!(
                "What is done to a runner is done to {}.",
                count(several.len(), "runner")
            ),
        };
        let width = usize::from(page.width);
        frame.set_string(page.x, page.y + 1, shorten(&whom, width), theme::QUIET);

        let items = self.items(cx);
        let list = Self::list(cx);
        if items.is_empty() {
            let text = "No action and no runner is called that.";
            frame.set_string(list.x, list.y, text, Style::new());
            return;
        }
        let names = items.iter().map(|item| item.name.width()).max();
        let names = names.unwrap_or_default().min(WIDEST_NAME);
        let shown = items.iter().enumerate().skip(self.above);
        for (y, (index, item)) in (list.top()..list.bottom()).zip(shown) {
            frame.set_string(list.x, y, item.symbol, item.style);
            let x = list.x + 2;
            frame.set_string(x, y, shorten(&item.name, names), Style::new());
            let x = x + names as u16 + 2;
            let key = item.key.width() as u16;
            let room = list.right().saturating_sub(x + key + 2);
            frame.set_string(x, y, shorten(&item.about, room.into()), theme::QUIET);
            frame.set_string(list.right() - key, y, item.key, theme::STRONG);
            if index == self.at {
                frame.set_style(Rect::new(list.x, y, list.width, 1), Modifier::REVERSED);
            }
        }
    }
}
