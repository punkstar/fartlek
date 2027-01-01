//! One runner, opened from the dashboard with `Enter`. It has a tab for each thing that there is to see.

mod jobs;
mod log;
mod overview;

use std::time::Duration;

use crossterm::event::KeyCode;
use fartlek_api::runners::v1::Runner;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use crate::acts;
use crate::away;
use crate::keys::{Binding, Key, Shown, action, shown};
use crate::orders::About;
use crate::runner::Row;
use crate::scroll::{self, Scroll};
use crate::table::shorten;
use crate::theme;
use crate::view::{Context, Next, View};
use crate::wishes::{Answer, Wish, Wishes};

use jobs::Jobs;
use log::Log;

pub struct RunnerView {
    name: String,
    tab: Tab,
    overview: Scroll,
    jobs: Jobs,
    log: Log,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Overview,
    Jobs,
    Logs,
}

/// From left to right, each with what stands on it. The number is the key that opens it.
const TABS: [(Tab, &str); 3] = [
    (Tab::Overview, " 1 Overview "),
    (Tab::Jobs, " 2 Jobs "),
    (Tab::Logs, " 3 Logs "),
];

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
    Binding {
        on: &[Key::char('3')],
        action: To::Tab(Tab::Logs),
        shown: "3",
        hint: "",
        help: "show its log",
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

/// The same without a free line above, because a log has never enough room.
fn log_page(cx: Context) -> Rect {
    let page = page(cx);
    Rect {
        y: page.y - 1,
        height: page.height + 1,
        ..page
    }
}

impl RunnerView {
    pub fn new(name: String) -> Self {
        Self {
            jobs: Jobs::of(name.clone()),
            log: Log::of(name.clone()),
            name,
            tab: Tab::Overview,
            overview: Scroll::default(),
        }
    }

    /// With its log on top.
    pub fn at_log(name: String) -> Self {
        Self {
            tab: Tab::Logs,
            ..Self::new(name)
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
            Tab::Logs => "Runner: logs",
        }
    }

    fn keys(&self) -> Vec<Shown> {
        // The most important first.
        let acts = shown(acts::KEYS);
        let [first, then] = match self.tab {
            Tab::Overview | Tab::Jobs => [acts, [shown(TAB_KEYS), shown(scroll::KEYS)].concat()],
            // What is typed would not be a tab's number.
            Tab::Logs if self.log.takes_text() => return self.log.keys(),
            Tab::Logs => [self.log.keys(), [acts, shown(TAB_KEYS)].concat()],
        };
        [first, then].concat()
    }

    fn takes_text(&self) -> bool {
        self.tab == Tab::Logs && self.log.takes_text()
    }

    fn paste(&mut self, text: &str, cx: Context) {
        if self.tab == Tab::Logs {
            self.log.paste(text, log_page(cx));
        }
    }

    fn press(&mut self, key: Key, cx: Context) -> Next {
        if self.takes_text() {
            return self.log.press(key, log_page(cx));
        }
        if let Some(what) = action(acts::KEYS, key) {
            return acts::begin(what, std::slice::from_ref(&self.name), cx);
        }
        if let Some(to) = action(TAB_KEYS, key) {
            self.go(to);
            return Next::Stay;
        }
        if self.tab == Tab::Logs {
            return self.log.press(key, log_page(cx));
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
            Tab::Logs => {}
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
            Tab::Logs => self.log.scroll(by, log_page(cx)),
        }
    }

    fn refresh(&mut self, cx: Context) {
        self.scroll(0, cx);
        let (runner, knows) = (self.runner(cx), cx.machine.knows());
        let status = runner.and_then(|runner| runner.status.as_ref());
        self.jobs.refresh(status, self.tab == Tab::Jobs, knows);
        let mark = runner.map(|runner| runner.mark.as_str());
        self.log.refresh(mark, self.tab == Tab::Logs, knows);
        self.log.settle(log_page(cx));
    }

    fn wishes(&self) -> Wishes {
        let jobs = self.jobs.wish().filter(|_| self.tab == Tab::Jobs);
        // Once it was looked at, it goes on, so that it is where it was when somebody comes back to it.
        [jobs, self.log.wish(), None]
    }

    fn hear(&mut self, wish: &Wish, answer: Answer, _cx: Context) {
        match wish {
            Wish::Jobs { .. } => self.jobs.hear(answer),
            Wish::Log { .. } => self.log.hear(answer),
            Wish::Removal { .. }
            | Wish::Repair { .. }
            | Wish::Targets { .. }
            | Wish::Target { .. }
            | Wish::TokenPage { .. }
            | Wish::Open { .. } => {}
        }
    }

    fn acts_on(&self, _cx: Context) -> Vec<String> {
        vec![self.name.clone()]
    }

    fn about(&self) -> About<'_> {
        About::Runner(&self.name)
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
            Tab::Logs => self.log.status(),
        }
    }

    fn moves_in(&self, cx: Context) -> Option<Duration> {
        let row = self.runner(cx).map(Row::new);
        let is_in_progress = row.as_ref().is_some_and(Row::is_in_progress);
        let is_loading = match self.tab {
            Tab::Overview => false,
            Tab::Jobs => self.jobs.is_loading(),
            Tab::Logs => self.log.is_loading(),
        };
        if is_in_progress || is_loading {
            return Some(theme::SPINNER_TURN);
        }
        // Times are counted in seconds: how long it is in its state, and how long jobs have been running.
        let counts = self.tab != Tab::Logs && row?.since.is_some();
        counts.then_some(Duration::from_secs(1))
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
            Tab::Logs => self.log.draw(cx.now, log_page(cx), frame),
        }
    }
}
