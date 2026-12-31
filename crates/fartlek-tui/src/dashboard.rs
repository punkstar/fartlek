//! The home screen: every runner of the machine, live.

use std::collections::BTreeSet;
use std::time::Duration;

use crossterm::event::KeyCode;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget, Wrap};

use crate::acts;
use crate::adding::Adding;
use crate::away;
use crate::doctor::Doctor;
use crate::keys::{Binding, Key, Shown, action, shown};
use crate::list::{Order, Place, rows};
use crate::machine::Link;
use crate::orders::About;
use crate::prose::{count, prose};
use crate::runner::Row;
use crate::runner_view::RunnerView;
use crate::table::{Mark, Table, shorten};
use crate::theme;
use crate::view::{Context, Next, View, page_in};

#[derive(Default)]
pub struct Dashboard {
    place: Place,
    order: Order,
    filter: Filter,
    /// Names. A runner that the filter hides stays selected, and nothing is done to it.
    selected: BTreeSet<String>,
}

/// What the list is narrowed down to.
#[derive(Default)]
struct Filter {
    /// Empty for everything.
    words: String,
    /// Whether it is being typed.
    is_typed: bool,
}

#[derive(Clone, Copy)]
enum Action {
    Down,
    Up,
    First,
    Last,
    Open,
    Logs,
    Add,
    Select,
    Filter,
    Order,
    Doctor,
}

/// What keys do while the filter is typed. All others are what is typed.
#[derive(Clone, Copy)]
enum Typing {
    Keep,
    Drop,
    Down,
    Up,
}

const TYPING_KEYS: &[Binding<Typing>] = &[
    Binding {
        on: &[Key::of(KeyCode::Enter)],
        action: Typing::Keep,
        shown: "Enter",
        hint: "Enter keep",
        help: "go back to the list, and keep it narrowed down",
    },
    Binding {
        on: &[Key::of(KeyCode::Esc)],
        action: Typing::Drop,
        shown: "Esc",
        hint: "Esc show all",
        help: "show every runner again",
    },
    Binding {
        on: &[Key::of(KeyCode::Down)],
        action: Typing::Down,
        shown: "↓",
        hint: "",
        help: "go to the next runner",
    },
    Binding {
        on: &[Key::of(KeyCode::Up)],
        action: Typing::Up,
        shown: "↑",
        hint: "",
        help: "go to the runner before",
    },
];

/// The most important first: in a narrow window the last hints go first.
const KEYS: &[Binding<Action>] = &[
    Binding {
        on: &[Key::of(KeyCode::Enter)],
        action: Action::Open,
        shown: "Enter",
        hint: "Enter open",
        help: "show everything about the runner",
    },
    Binding {
        on: &[Key::char('l')],
        action: Action::Logs,
        shown: "l",
        hint: "l logs",
        help: "show the runner's log",
    },
    Binding {
        on: &[Key::char('a')],
        action: Action::Add,
        shown: "a",
        hint: "a add",
        help: "add a runner",
    },
    Binding {
        on: &[Key::char(' ')],
        action: Action::Select,
        shown: "Space",
        hint: "Space select",
        help: "select the runner, or take it out, and go to the next",
    },
    Binding {
        on: &[Key::char('/')],
        action: Action::Filter,
        shown: "/",
        hint: "/ filter",
        help: "show only runners with what you type. Esc shows all again",
    },
    Binding {
        on: &[Key::char('o')],
        action: Action::Order,
        shown: "o",
        hint: "o order",
        help: "order by name, state, target or time",
    },
    Binding {
        on: &[Key::char('D')],
        action: Action::Doctor,
        shown: "D",
        hint: "D doctor",
        help: "show what is wrong with this machine, and what to do about it",
    },
    Binding {
        on: &[Key::char('j'), Key::of(KeyCode::Down)],
        action: Action::Down,
        shown: "j ↓",
        hint: "j down",
        help: "go to the next runner",
    },
    Binding {
        on: &[Key::char('k'), Key::of(KeyCode::Up)],
        action: Action::Up,
        shown: "k ↑",
        hint: "k up",
        help: "go to the runner before",
    },
    Binding {
        on: &[Key::char('g'), Key::of(KeyCode::Home)],
        action: Action::First,
        shown: "g Home",
        hint: "",
        help: "go to the first runner",
    },
    Binding {
        on: &[Key::char('G'), Key::of(KeyCode::End)],
        action: Action::Last,
        shown: "G End",
        hint: "",
        help: "go to the last runner",
    },
];

/// How many of these come before the ones that do something to a runner.
const BEFORE_ACTS: usize = 3;

/// How much of the filter the line at the bottom shows, once it is typed.
const LONGEST_FILTER: usize = 20;

/// How many runners fit below the headings.
fn room(cx: Context) -> usize {
    usize::from(cx.body.height.saturating_sub(1))
}

/// The keys that need no runner. They do the same wherever a person is.
pub fn general_keys() -> Vec<Shown> {
    let general = KEYS.iter();
    let general = general.filter(|key| matches!(key.action, Action::Add | Action::Doctor));
    general.map(Shown::from).collect()
}

impl Dashboard {
    fn rows(&self, cx: Context) -> Vec<Row> {
        rows(&cx.machine.known, self.order, &self.filter.words)
    }

    /// What is to be done to several runners is done to these: the ones that are selected and shown, or
    /// else the current one (TUI-23).
    pub fn chosen(&self, cx: Context) -> Vec<String> {
        let shown = self.rows(cx).into_iter().map(|row| row.name);
        let shown: Vec<_> = shown.collect();
        let is_selected = |name: &&String| self.selected.contains(*name);
        let selected: Vec<_> = shown.iter().filter(is_selected).cloned().collect();
        if !selected.is_empty() {
            return selected;
        }
        let current = self.place.current().map(str::to_owned);
        current
            .into_iter()
            .filter(|name| shown.contains(name))
            .collect()
    }

    fn type_filter(&mut self, key: Key, cx: Context) {
        let typing = action(TYPING_KEYS, key);
        match (typing, key.code) {
            (Some(Typing::Keep), _) => self.filter.is_typed = false,
            (Some(Typing::Drop), _) => self.filter = Filter::default(),
            (Some(Typing::Down), _) => self.place.go_by(1, &self.rows(cx)),
            (Some(Typing::Up), _) => self.place.go_by(-1, &self.rows(cx)),
            (None, KeyCode::Backspace) => _ = self.filter.words.pop(),
            (None, KeyCode::Char(letter)) if !key.ctrl => self.filter.words.push(letter),
            (None, _) => {}
        }
    }

    /// The current runner, if it is among these.
    fn current(&self, rows: &[Row]) -> Option<String> {
        let current = self.place.current();
        let current = current.filter(|name| rows.iter().any(|row| row.name == **name));
        current.map(str::to_owned)
    }

    /// Selects the current runner, or takes it out, and goes on to the next.
    fn select(&mut self, rows: &[Row]) {
        let Some(name) = self.current(rows) else {
            return;
        };
        if !self.selected.remove(&name) {
            self.selected.insert(name);
        }
        self.place.go_by(1, rows);
    }

    /// Goes back one step: from the filter, and then from the selection.
    fn back(&mut self) -> bool {
        if !self.filter.words.is_empty() {
            self.filter = Filter::default();
        } else if !self.selected.is_empty() {
            self.selected.clear();
        } else {
            return false;
        }
        true
    }
}

impl View for Dashboard {
    fn title(&self) -> &'static str {
        "Dashboard"
    }

    fn keys(&self) -> Vec<Shown> {
        match self.filter.is_typed {
            true => shown(TYPING_KEYS),
            false => {
                let mut keys = shown(KEYS);
                keys.splice(BEFORE_ACTS..BEFORE_ACTS, shown(acts::KEYS));
                keys
            }
        }
    }

    fn takes_text(&self) -> bool {
        self.filter.is_typed
    }

    fn paste(&mut self, text: &str, _cx: Context) {
        if self.filter.is_typed {
            let text = text.chars().filter(|c| !c.is_control());
            self.filter.words.extend(text);
        }
    }

    fn press(&mut self, key: Key, cx: Context) -> Next {
        if self.filter.is_typed {
            self.type_filter(key, cx);
            return Next::Stay;
        }
        if key == Key::of(KeyCode::Esc) && self.back() {
            return Next::Stay;
        }
        if let Some(what) = action(acts::KEYS, key) {
            return acts::begin(what, &self.chosen(cx), cx);
        }
        let Some(action) = action(KEYS, key) else {
            return Next::NotMine;
        };
        let rows = self.rows(cx);
        match action {
            Action::Down => self.place.go_by(1, &rows),
            Action::Up => self.place.go_by(-1, &rows),
            Action::First => self.place.go_to(0, &rows),
            Action::Last => self.place.go_to(usize::MAX, &rows),
            Action::Select => self.select(&rows),
            Action::Filter => self.filter.is_typed = true,
            Action::Order => self.order = self.order.next(),
            Action::Open => {
                if let Some(name) = self.current(&rows) {
                    return Next::Open(Box::new(RunnerView::new(name)));
                }
            }
            Action::Logs => {
                if let Some(name) = self.current(&rows) {
                    return Next::Open(Box::new(RunnerView::at_log(name)));
                }
            }
            Action::Doctor => return Next::Open(Box::new(Doctor::default())),
            Action::Add => return Next::Open(Box::new(Adding::default())),
        }
        Next::Stay
    }

    fn click(&mut self, at: Position, cx: Context) {
        let rows = self.rows(cx);
        // The first line has the headings.
        let line = usize::from(at.y - cx.body.y);
        if let Some(line) = line.checked_sub(1)
            && self.place.above() + line < rows.len()
        {
            self.place.go_to(self.place.above() + line, &rows);
        }
    }

    fn scroll(&mut self, by: isize, cx: Context) {
        self.place.scroll(by, &self.rows(cx), room(cx));
    }

    fn refresh(&mut self, cx: Context) {
        self.place.refresh(&self.rows(cx), room(cx));
        // While the daemon is away nothing is known, and that does not mean that they are gone.
        if cx.machine.link == Link::Up {
            let known = &cx.machine.known.runners;
            self.selected.retain(|name| known.contains_key(name));
        }
    }

    fn acts_on(&self, cx: Context) -> Vec<String> {
        self.chosen(cx)
    }

    fn about(&self) -> About<'_> {
        About::Everything
    }

    fn choose(&mut self, runner: &str) {
        // It is not to be hidden.
        self.filter = Filter::default();
        self.place.choose(runner);
    }

    fn status(&self, cx: Context) -> Line<'static> {
        let all: Vec<_> = cx.machine.known.runners.values().map(Row::new).collect();
        if self.filter.is_typed {
            let found = self.rows(cx).len();
            return Line::from(vec![
                Span::styled(format!("/{}", self.filter.words), theme::STRONG),
                // Where the next letter goes.
                Span::styled(" ", Modifier::REVERSED),
                Span::raw(format!("  {found} of {}", all.len())),
            ]);
        }
        let mut parts = vec![];
        if !all.is_empty() {
            let rows = self.rows(cx);
            parts.push(Span::raw(match self.filter.words.is_empty() {
                true => count(all.len(), "runner"),
                false => {
                    let words = shorten(&self.filter.words, LONGEST_FILTER);
                    format!("/{words}: {} of {}", rows.len(), all.len())
                }
            }));
            let selected = |row: &&Row| self.selected.contains(&row.name);
            let selected = rows.iter().filter(selected).count();
            if selected > 0 {
                parts.push(Span::raw(format!("{selected} selected")));
            }
        }
        let needs = needs_someone(&all, cx);
        let busy = all.iter().filter(|row| row.has_a_job()).count();
        if busy > 0 {
            let busy = Span::raw(format!("{busy} busy"));
            // What needs somebody is worth more than what is at work.
            let width = |parts: &[Span]| parts.iter().map(|part| part.width() + 3).sum::<usize>();
            if width(&parts) + busy.width() + 3 + width(&needs) <= cx.body.width.into() {
                parts.push(busy);
            }
        }
        parts.extend(needs);
        Line::from_iter(parts.into_iter().enumerate().flat_map(|(index, part)| {
            let between = (index > 0).then(|| Span::raw(" · "));
            between.into_iter().chain([part])
        }))
    }

    fn moves_in(&self, cx: Context) -> Option<Duration> {
        let rows = self.rows(cx);
        if rows.iter().any(Row::is_in_progress) {
            return Some(theme::SPINNER_TURN);
        }
        // Times are counted in seconds (TUI-22).
        let counts = rows.iter().any(|row| row.since.is_some());
        counts.then_some(Duration::from_secs(1))
    }

    fn draw(&self, cx: Context, frame: &mut Buffer) {
        let page = page_in(cx.body);
        if away::draw(cx, page, frame) {
            return;
        }
        if cx.machine.known.runners.is_empty() {
            return no_runners(is_set_up(cx)).render(page, frame);
        }
        let rows = self.rows(cx);
        if rows.is_empty() {
            let words = &self.filter.words;
            let text = format!("No runner has “{words}” in its row. Esc shows all of them.");
            let page_of = Paragraph::new(text).wrap(Wrap { trim: false });
            return page_of.render(page, frame);
        }
        let table = Table::fit(&rows, self.order, cx.body.width);
        let line = |y| Rect {
            y,
            height: 1,
            ..cx.body
        };
        table.draw_headings(line(cx.body.y), frame);
        let shown = rows.iter().skip(self.place.above()).take(room(cx));
        for (y, row) in (cx.body.y + 1..).zip(shown) {
            let mark = Mark {
                current: self.place.current() == Some(&row.name),
                selected: self.selected.contains(&row.name),
            };
            table.draw_row(row, mark, cx.now, line(y), frame);
        }
    }
}

/// How much needs somebody: runners, and what is wrong with the machine as a whole, which the list does not
/// show (TUI-60).
fn needs_someone(runners: &[Row], cx: Context) -> Vec<Span<'static>> {
    let (of_machine, not_checked) = cx.checkup.counts();
    let waiting = runners.iter().filter(|row| row.needs_someone()).count() + of_machine;
    let mut parts = vec![];
    parts.extend(match waiting {
        0 => None,
        1 => Some(Span::styled("1 needs you", theme::NEEDS_SOMEONE)),
        _ => {
            let text = format!("{waiting} need you");
            Some(Span::styled(text, theme::NEEDS_SOMEONE))
        }
    });
    // Only if nothing else brings the person to the doctor, who says this too.
    if of_machine == 0 && not_checked > 0 {
        parts.push(Span::raw(format!("{not_checked} not checked")));
    }
    if of_machine + not_checked > 0 {
        parts.push(Span::raw(match waiting + not_checked {
            1 => "D shows it",
            _ => "D shows them",
        }));
    }
    parts
}

/// Whether jobs have somebody to run as. An account is the last thing that `fartlek setup` makes before the
/// first runner, and a daemon that answers and the storage root, which it has from the start, come before.
fn is_set_up(cx: Context) -> bool {
    !cx.machine.known.accounts.is_empty()
}

/// What Fartlek is, and how to begin (TUI-24).
fn no_runners(is_set_up: bool) -> Paragraph<'static> {
    let mut page = vec![
        Line::raw(
            "Fartlek sets up GitHub Actions runners on this machine, and keeps them running, so \
             that your workflows run here.",
        ),
        Line::default(),
    ];
    if !is_set_up {
        page.push(prose(
            "This machine is not set up for that yet. Run `fartlek setup` in another window: it goes \
             through everything step by step, up to the first runner. What it does is seen here.",
        ));
        page.push(Line::default());
    }
    page.push(Line::from(vec![
        Span::raw("Press "),
        Span::styled("a", theme::STRONG),
        Span::raw(" to add the first runner."),
    ]));
    Paragraph::new(page).wrap(Wrap { trim: false })
}
