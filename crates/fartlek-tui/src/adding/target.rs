//! Step one: what the runner is for (TUI-40).

use crossterm::event::KeyCode;
use fartlek_core::{Target, looks_like_token};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use crate::field::Field;
use crate::keys::{Binding, Key, Shown, action, shown};
use crate::machine::{SignIn, Trouble};
use crate::prose::{marked, waiting, wrapped};
use crate::table::shorten;
use crate::theme;
use crate::view::{Context, Next, page_in};
use crate::wishes::{Answer, Wish};

#[derive(Default)]
pub struct Choosing {
    typed: Field,
    found: Found,
    /// Counts what GitHub was asked.
    turn: u64,
    /// The row that `Enter` takes, and how many are above the window.
    at: usize,
    above: usize,
    /// The target that GitHub is asked about.
    checking: Option<String>,
    /// Why the last one cannot be used.
    why_not: Option<Trouble>,
    /// Whom the list is for.
    login: Option<String>,
}

/// What there is to choose from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Targets {
    /// Repositories, written `owner/name`, and organisations, written as their name.
    pub names: Vec<String>,
    /// Why no organisation is among them, if GitHub did not say which there are. It completes "because …".
    pub no_organisations: Option<String>,
}

#[derive(Default)]
enum Found {
    #[default]
    Waiting,
    Listed(Targets),
    Failed(Trouble),
}

#[derive(Clone, Copy)]
enum Action {
    Take,
    Down,
    Up,
    Leave,
}

const KEYS: &[Binding<Action>] = &[
    Binding {
        on: &[Key::of(KeyCode::Enter)],
        action: Action::Take,
        shown: "Enter",
        hint: "Enter choose",
        help: "add a runner for this one",
    },
    Binding {
        on: &[Key::of(KeyCode::Down), Key::of(KeyCode::Tab)],
        action: Action::Down,
        shown: "↓",
        hint: "↓ down",
        help: "go to the next one",
    },
    Binding {
        on: &[Key::of(KeyCode::Up), Key::of(KeyCode::BackTab)],
        action: Action::Up,
        shown: "↑",
        hint: "↑ up",
        help: "go to the one before",
    },
    Binding {
        on: &[Key::of(KeyCode::Esc)],
        action: Action::Leave,
        shown: "Esc",
        hint: "Esc back",
        help: "add nothing, and go back",
    },
];

/// Where the list may begin at the earliest: below the title and what is typed.
const ABOVE_THE_LIST: u16 = 4;

/// An organisation is marked as `fartlek ls` marks it.
fn with_kind(target: &str) -> String {
    match target.contains('/') {
        true => target.to_owned(),
        false => format!("{target} (org)"),
    }
}

impl Choosing {
    pub fn keys(&self) -> Vec<Shown> {
        shown(KEYS)
    }

    /// The ones that have every word that was typed, and at the end what was typed, if that can be a target
    /// that is not among them.
    fn rows(&self) -> Vec<String> {
        let typed = self.typed.text().trim();
        if looks_like_token(typed) {
            return vec![];
        }
        let words: Vec<_> = typed.split_whitespace().map(str::to_lowercase).collect();
        let names = match &self.found {
            Found::Listed(targets) => &targets.names[..],
            Found::Waiting | Found::Failed(_) => &[],
        };
        let has_all = |name: &&String| {
            let name = with_kind(name).to_lowercase();
            words.iter().all(|word| name.contains(word))
        };
        let mut rows: Vec<_> = names.iter().filter(has_all).cloned().collect();
        let is_there = names.iter().any(|name| name.eq_ignore_ascii_case(typed));
        if !is_there && Target::parse(typed).is_ok() {
            rows.push(typed.to_owned());
        }
        rows
    }

    pub fn press(&mut self, key: Key, cx: Context) -> Next {
        match action(KEYS, key) {
            Some(Action::Down) => self.go_by(1, cx),
            Some(Action::Up) => self.go_by(-1, cx),
            Some(Action::Leave) if self.checking.take().is_none() => return Next::Back,
            Some(Action::Leave) => {}
            Some(Action::Take) => {
                if let Some(target) = self.rows().get(self.at) {
                    self.checking = Some(target.clone());
                    self.why_not = None;
                    self.turn += 1;
                }
            }
            None if self.typed.press(key) => self.was_typed(),
            None => {}
        }
        Next::Stay
    }

    pub fn paste(&mut self, text: &str) {
        self.typed.paste(text);
        self.was_typed();
    }

    fn was_typed(&mut self) {
        (self.at, self.above) = (0, 0);
        self.checking = None;
        self.why_not = None;
    }

    pub fn go_by(&mut self, by: isize, _cx: Context) {
        let last = self.rows().len().saturating_sub(1);
        self.at = self.at.saturating_add_signed(by).min(last);
    }

    pub fn click(&mut self, at: Position, cx: Context) {
        let area = self.list(cx);
        let line = usize::from(at.y.saturating_sub(area.y));
        if area.contains(at) && self.above + line < self.rows().len() {
            self.at = self.above + line;
        }
    }

    pub fn refresh(&mut self, cx: Context) {
        // Somebody else can use other targets.
        if let Some(SignIn::As(login)) = &cx.machine.sign_in
            && self.login.as_ref() != Some(login)
        {
            if self.login.is_some() || matches!(self.found, Found::Failed(_)) {
                self.found = Found::Waiting;
                self.turn += 1;
            }
            self.login = Some(login.clone());
        }
        let rows = self.rows().len();
        self.at = self.at.min(rows.saturating_sub(1));
        let room = usize::from(self.list(cx).height).max(1);
        let least = (self.at + 1).saturating_sub(room);
        let most = rows.saturating_sub(room);
        self.above = self.above.min(self.at).max(least).min(most.max(least));
    }

    pub fn wish(&self) -> Option<Wish> {
        let turn = self.turn;
        if let Some(target) = self.checking.clone() {
            return Some(Wish::Target { target, turn });
        }
        matches!(self.found, Found::Waiting).then_some(Wish::Targets { turn })
    }

    pub fn hear(&mut self, wish: &Wish, answer: Answer) {
        match (wish, answer) {
            (_, Answer::Targets(targets)) => self.found = Found::Listed(targets),
            (Wish::Targets { .. }, Answer::Trouble(trouble)) => self.found = Found::Failed(trouble),
            (_, Answer::Trouble(trouble)) => {
                self.checking = None;
                self.why_not = Some(trouble);
            }
            _ => {}
        }
    }

    pub fn was_checked(&mut self) {
        self.checking = None;
    }

    pub fn is_waiting(&self) -> bool {
        self.checking.is_some() || matches!(self.found, Found::Waiting)
    }

    pub fn status(&self) -> Line<'static> {
        match &self.found {
            Found::Listed(targets) if !targets.names.is_empty() => {
                let own = |row: &&String| targets.names.contains(row);
                let shown = self.rows().iter().filter(own).count();
                Line::raw(format!("{shown} of {}", targets.names.len()))
            }
            _ => Line::default(),
        }
    }

    /// What there is to say between what is typed and the list.
    fn notes(&self, cx: Context) -> Vec<Line<'static>> {
        let width = page_in(cx.body).width.into();
        let could_not = |Trouble { what, why, next }: &Trouble| {
            let symbol = Span::styled(theme::BROKEN_SYMBOL, theme::BROKEN);
            marked(
                symbol,
                &format!("Could not {what}, because {why}. {next}"),
                width,
            )
        };
        let mut notes = vec![];
        if looks_like_token(self.typed.text().trim()) {
            let text = "That looks like a token, and not like a target. A token goes to `fartlek auth \
                        login --with-token`.";
            notes.extend(wrapped(text, width));
        } else if let Some(target) = &self.checking {
            let text = format!("Looking whether you can add runners for {target}…");
            notes.extend(waiting(cx.now, &text));
        } else if let Some(trouble) = &self.why_not {
            notes.extend(could_not(trouble));
        } else {
            match &self.found {
                Found::Waiting => {
                    let text = "Asking GitHub for your repositories and organisations…";
                    notes.extend(waiting(cx.now, text));
                }
                Found::Failed(trouble) => {
                    notes.extend(could_not(trouble));
                    let text =
                        "You can type a target in full, as `owner/name` or an organisation's name.";
                    notes.extend(wrapped(text, width));
                }
                Found::Listed(targets) => {
                    if self.rows().is_empty() {
                        let text = "None of yours has that in its name. Type a target in full, as \
                                    `owner/name` or an organisation's name.";
                        notes.extend(wrapped(text, width));
                    } else if let Some(why) = &targets.no_organisations {
                        let text = format!(
                            "Your organisations are not in the list, because {why}. You can type one's \
                             name."
                        );
                        notes.extend(wrapped(&text, width));
                    }
                }
            }
        }
        if !notes.is_empty() {
            notes.push(Line::default());
        }
        notes
    }

    /// The part of the window that the list has.
    fn list(&self, cx: Context) -> Rect {
        let page = page_in(cx.body);
        let above = ABOVE_THE_LIST + self.notes(cx).len() as u16;
        let above = above.min(page.height);
        Rect {
            y: page.y + above,
            height: page.height - above,
            ..page
        }
    }

    pub fn draw(&self, cx: Context, frame: &mut Buffer) {
        let page = page_in(cx.body);
        let title = "What should it run jobs for?";
        frame.set_string(page.x, page.y, title, theme::STRONG);
        frame.set_string(page.x, page.y + 2, "Target  ", theme::QUIET);
        let field = Rect::new(page.x + 8, page.y + 2, page.width.saturating_sub(8), 1);
        match looks_like_token(self.typed.text().trim()) {
            // Whoever looks over a shoulder does not need it (GH-7).
            true => Field::with("…".to_owned()).draw(true, field, frame),
            false => self.typed.draw(true, field, frame),
        }
        let list = self.list(cx);
        for (y, line) in (page.y + ABOVE_THE_LIST..list.y).zip(self.notes(cx)) {
            frame.set_line(page.x, y, &line, page.width);
        }
        let rows = self.rows();
        let rows = rows.iter().enumerate().skip(self.above);
        for (y, (index, row)) in (list.top()..list.bottom()).zip(rows) {
            let text = shorten(&with_kind(row), list.width.saturating_sub(2).into());
            frame.set_string(list.x + 1, y, text, Style::new());
            if index == self.at {
                frame.set_style(Rect::new(list.x, y, list.width, 1), Modifier::REVERSED);
            }
        }
    }
}
