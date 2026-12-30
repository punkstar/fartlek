//! The home screen: every runner of the machine, live.

use std::time::Duration;

use crossterm::event::KeyCode;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget, Wrap};

use crate::adding::Adding;
use crate::keys::{Binding, Key, Shown, action, shown};
use crate::list::{Place, rows};
use crate::machine::{Link, Machine, Trouble};
use crate::prose::{count, prose};
use crate::runner::Row;
use crate::table::Table;
use crate::theme;
use crate::view::{Context, Next, View, page_in};

#[derive(Default)]
pub struct Dashboard {
    place: Place,
}

#[derive(Clone, Copy)]
enum Action {
    Down,
    Up,
    First,
    Last,
    Add,
}

/// The most important first: in a narrow window the last hints go first.
const KEYS: &[Binding<Action>] = &[
    Binding {
        on: &[Key::char('a')],
        action: Action::Add,
        shown: "a",
        hint: "a add",
        help: "add a runner",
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

/// How many runners fit below the headings.
fn room(cx: Context) -> usize {
    usize::from(cx.body.height.saturating_sub(1))
}

impl Dashboard {
    fn rows(&self, cx: Context) -> Vec<Row> {
        rows(&cx.machine.known)
    }
}

impl View for Dashboard {
    fn title(&self) -> &'static str {
        "Dashboard"
    }

    fn keys(&self) -> Vec<Shown> {
        shown(KEYS)
    }

    fn press(&mut self, key: Key, cx: Context) -> Next {
        let Some(action) = action(KEYS, key) else {
            return Next::NotMine;
        };
        let rows = self.rows(cx);
        match action {
            Action::Down => self.place.go_by(1, &rows),
            Action::Up => self.place.go_by(-1, &rows),
            Action::First => self.place.go_to(0, &rows),
            Action::Last => self.place.go_to(usize::MAX, &rows),
            Action::Add => return Next::Open(Box::new(Adding)),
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
    }

    fn status(&self, cx: Context) -> Line<'static> {
        let all: Vec<_> = cx.machine.known.runners.values().map(Row::new).collect();
        if all.is_empty() {
            return Line::default();
        }
        let mut status = count(all.len(), "runner");
        let busy = all.iter().filter(|row| row.has_a_job()).count();
        if busy > 0 {
            status += &format!(" · {busy} busy");
        }
        let mut status = Line::raw(status);
        let waiting = match all.iter().filter(|row| row.needs_someone()).count() {
            0 => return status,
            1 => "1 needs you".to_owned(),
            several => format!("{several} need you"),
        };
        status.push_span(Span::raw(" · "));
        status.push_span(Span::styled(waiting, theme::NEEDS_SOMEONE));
        status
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
        match &cx.machine.link {
            Link::Connecting => return connecting(cx).render(page, frame),
            Link::Down(trouble) => return cannot_reach(trouble, cx.machine).render(page, frame),
            Link::Up | Link::CatchingUp => {}
        }
        if cx.machine.known.runners.is_empty() {
            return no_runners().render(page, frame);
        }
        let rows = self.rows(cx);
        let table = Table::fit(&rows, cx.body.width);
        let line = |y| Rect {
            y,
            height: 1,
            ..cx.body
        };
        table.draw_headings(line(cx.body.y), frame);
        let shown = rows.iter().skip(self.place.above()).take(room(cx));
        for (y, row) in (cx.body.y + 1..).zip(shown) {
            let is_current = self.place.current() == Some(&row.name);
            table.draw_row(row, is_current, cx.now, line(y), frame);
        }
    }
}

fn connecting(cx: Context) -> Paragraph<'static> {
    // Somebody answered before.
    let again = if cx.machine.info.is_some() {
        " again"
    } else {
        ""
    };
    Paragraph::new(Line::from(vec![
        Span::styled(theme::spinner(cx.now), theme::WORKING),
        Span::raw(format!(" Connecting to the daemon{again}…")),
    ]))
}

/// What Fartlek is, and how to begin (TUI-24).
fn no_runners() -> Paragraph<'static> {
    let page = vec![
        Line::raw(
            "Fartlek sets up GitHub Actions runners on this machine, and keeps them running, so \
             that your workflows run here.",
        ),
        Line::default(),
        Line::from(vec![
            Span::raw("Press "),
            Span::styled("a", theme::STRONG),
            Span::raw(" to add the first runner."),
        ]),
    ];
    Paragraph::new(page).wrap(Wrap { trim: false })
}

/// Says why the daemon cannot be reached, and what to do (TUI-25). It is the CLI's own message.
fn cannot_reach<'a>(trouble: &'a Trouble, machine: &Machine) -> Paragraph<'a> {
    let Trouble { what, why, next } = trouble;
    let mut page = vec![
        Line::from(vec![
            Span::styled(theme::NEEDS_SOMEONE_SYMBOL, theme::NEEDS_SOMEONE),
            Span::raw(format!(" Could not {what}, because {why}.")),
        ]),
        Line::default(),
        prose(next),
        Line::default(),
    ];
    if machine.info.is_some() {
        page.push(Line::raw("The runners go on without the daemon."));
    }
    page.push(Line::styled(
        "This screen connects by itself as soon as the daemon answers.",
        theme::QUIET,
    ));
    Paragraph::new(page).wrap(Wrap { trim: false })
}
