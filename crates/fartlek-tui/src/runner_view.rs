//! One runner, opened from the dashboard with `Enter`. It has a tab for each thing that there is to see.

mod jobs;
mod overview;

use std::time::Duration;

use crossterm::event::KeyCode;
use fartlek_api::runners::v1::Runner;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use crate::away;
use crate::keys::{Binding, Key, Shown, action, shown};
use crate::runner::Row;
use crate::scroll::{self, Scroll};
use crate::table::shorten;
use crate::theme;
use crate::view::{Context, Next, View};
use crate::wishes::{Answer, Wish};

use jobs::Jobs;

pub struct RunnerView {
    name: String,
    tab: Tab,
    overview: Scroll,
    jobs: Jobs,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Overview,
    Jobs,
}

/// From left to right, each with what stands on it. The number is the key that opens it.
const TABS: [(Tab, &str); 2] = [(Tab::Overview, " 1 Overview "), (Tab::Jobs, " 2 Jobs ")];

#[derive(Clone, Copy)]
enum To {
    Next,
    Previous,
    Tab(Tab),
}

const TAB_KEYS: &[Binding<To>] = &[
    Binding {
        on: &[Key::of(KeyCode::Tab)],
        action: To::Next,
        shown: "Tab",
        hint: "Tab next tab",
        help: "go to the next tab",
    },
    Binding {
        on: &[Key::of(KeyCode::BackTab)],
        action: To::Previous,
        shown: "Shift-Tab",
        hint: "",
        help: "go to the tab before",
    },
    Binding {
        on: &[Key::char('1')],
        action: To::Tab(Tab::Overview),
        shown: "1",
        hint: "",
        help: "show the overview",
    },
    Binding {
        on: &[Key::char('2')],
        action: To::Tab(Tab::Jobs),
        shown: "2",
        hint: "",
        help: "show the jobs that it ran",
    },
];

/// Where each tab is, in the first line of the body.
fn tabs(body: Rect) -> impl Iterator<Item = (Rect, Tab, &'static str)> {
    let all = TABS.iter().map(|(_, text)| text.width() as u16);
    let mut x = body.right().saturating_sub(all.sum::<u16>() + 1);
    TABS.into_iter().map(move |(tab, text)| {
        let place = Rect::new(x, body.y, text.width() as u16, 1);
        x += place.width;
        (place, tab, text)
    })
}

/// The part of the body below the line with the name. It leaves a line and a column free.
fn page(cx: Context) -> Rect {
    let body = cx.body;
    Rect {
        x: body.x + 1,
        y: body.y + 2,
        width: body.width.saturating_sub(2),
        height: body.height.saturating_sub(2),
    }
}

impl RunnerView {
    pub fn new(name: String) -> Self {
        Self {
            jobs: Jobs::of(name.clone()),
            name,
            tab: Tab::Overview,
            overview: Scroll::default(),
        }
    }

    /// `None` if there is none by this name any more, or while nobody knows.
    fn runner<'a>(&self, cx: Context<'a>) -> Option<&'a Runner> {
        cx.machine.known.runners.get(&self.name)
    }

    fn overview(&self, cx: Context) -> Vec<Line<'static>> {
        let width = page(cx).width.into();
        match self.runner(cx) {
            Some(runner) => overview::lines(runner, &cx.machine.known.accounts, cx.now, width),
            None => overview::gone(&self.name, width),
        }
    }

    fn go(&mut self, to: To) {
        let at = TABS.iter().position(|(tab, _)| *tab == self.tab);
        let at = at.unwrap_or_default();
        self.tab = match to {
            To::Tab(tab) => tab,
            To::Next => TABS[(at + 1) % TABS.len()].0,
            To::Previous => TABS[(at + TABS.len() - 1) % TABS.len()].0,
        };
    }

    /// The runner's name and how it is, whatever is shown below, and the tabs.
    fn draw_title(&self, cx: Context, frame: &mut Buffer) {
        let mut right = cx.body.right();
        for (place, tab, text) in tabs(cx.body) {
            right = right.min(place.x);
            let style = match tab == self.tab {
                true => theme::STRONG.add_modifier(Modifier::REVERSED),
                false => Style::new(),
            };
            frame.set_string(place.x, place.y, text, style);
        }
        let mut state = Line::default();
        if let Some(runner) = self.runner(cx) {
            let row = Row::new(runner);
            let (symbol, style) = row.look(cx.now);
            state.push_span(Span::styled(format!("  {symbol} {}", row.word()), style));
        }
        let (x, y) = (cx.body.x + 1, cx.body.y);
        let room = usize::from(right.saturating_sub(x + 1));
        let name = shorten(&self.name, room.saturating_sub(state.width()));
        frame.set_string(x, y, &name, theme::STRONG);
        frame.set_line(x + name.width() as u16, y, &state, state.width() as u16);
    }
}

impl View for RunnerView {
    fn title(&self) -> &'static str {
        match self.tab {
            Tab::Overview => "Runner: overview",
            Tab::Jobs => "Runner: jobs",
        }
    }

    fn keys(&self) -> Vec<Shown> {
        let mut keys = shown(TAB_KEYS);
        keys.extend(shown(scroll::KEYS));
        keys
    }

    fn press(&mut self, key: Key, cx: Context) -> Next {
        if let Some(to) = action(TAB_KEYS, key) {
            self.go(to);
            return Next::Stay;
        }
        let Some(to) = action(scroll::KEYS, key) else {
            return Next::NotMine;
        };
        let page = page(cx);
        match self.tab {
            Tab::Overview => {
                let all = self.overview(cx).len();
                self.overview.go(to, all, page.height.into());
            }
            Tab::Jobs => self.jobs.go(to, page),
        }
        Next::Stay
    }

    fn click(&mut self, at: Position, cx: Context) {
        let mut tabs = tabs(cx.body);
        if let Some((_, tab, _)) = tabs.find(|(place, ..)| place.contains(at)) {
            self.go(To::Tab(tab));
        }
    }

    fn scroll(&mut self, by: isize, cx: Context) {
        let page = page(cx);
        match self.tab {
            Tab::Overview => {
                let all = self.overview(cx).len();
                self.overview.go_by(by, all, page.height.into());
            }
            Tab::Jobs => self.jobs.scroll(by, page),
        }
    }

    fn refresh(&mut self, cx: Context) {
        self.scroll(0, cx);
        let status = self.runner(cx).and_then(|runner| runner.status.as_ref());
        let is_shown = self.tab == Tab::Jobs;
        self.jobs.refresh(status, is_shown, cx.machine.knows());
    }

    fn wish(&self) -> Option<Wish> {
        match self.tab {
            Tab::Overview => None,
            Tab::Jobs => self.jobs.wish(),
        }
    }

    fn hear(&mut self, answer: Answer, _cx: Context) {
        self.jobs.hear(answer);
    }

    fn status(&self, cx: Context) -> Line<'static> {
        if !cx.machine.knows() {
            return Line::default();
        }
        match self.tab {
            Tab::Overview => {
                let below = self
                    .overview(cx)
                    .len()
                    .saturating_sub(self.overview.above());
                match below > page(cx).height.into() {
                    true => Line::raw("more below"),
                    false => Line::default(),
                }
            }
            Tab::Jobs => self.jobs.status(),
        }
    }

    fn moves_in(&self, cx: Context) -> Option<Duration> {
        let row = self.runner(cx).map(Row::new);
        let is_in_progress = row.as_ref().is_some_and(Row::is_in_progress);
        if is_in_progress || self.tab == Tab::Jobs && self.jobs.is_loading() {
            return Some(theme::SPINNER_TURN);
        }
        // Times are counted in seconds: how long it is in its state, and how long jobs have been running.
        row?.since.map(|_| Duration::from_secs(1))
    }

    fn draw(&self, cx: Context, frame: &mut Buffer) {
        self.draw_title(cx, frame);
        let page = page(cx);
        if away::draw(cx, page, frame) {
            return;
        }
        match self.tab {
            Tab::Overview => {
                let lines = self.overview(cx).into_iter().skip(self.overview.above());
                for (y, line) in (page.top()..page.bottom()).zip(lines) {
                    frame.set_line(page.x, y, &line, page.width);
                }
            }
            Tab::Jobs => self.jobs.draw(cx.now, page, frame),
        }
    }
}
