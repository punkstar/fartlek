//! One runner, opened from the dashboard with `Enter`.

mod overview;

use std::time::Duration;

use fartlek_api::runners::v1::Runner;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use crate::away;
use crate::keys::{Key, Shown, action, shown};
use crate::runner::Row;
use crate::scroll::{self, Scroll};
use crate::table::shorten;
use crate::theme;
use crate::view::{Context, Next, View};

pub struct RunnerView {
    name: String,
    overview: Scroll,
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
            name,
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

    /// The runner's name and how it is, whatever is shown below.
    fn draw_title(&self, cx: Context, frame: &mut Buffer) {
        let mut state = Line::default();
        if let Some(runner) = self.runner(cx) {
            let row = Row::new(runner);
            let (symbol, style) = row.look(cx.now);
            state.push_span(Span::styled(format!("  {symbol} {}", row.word()), style));
        }
        let Rect { x, y, width, .. } = cx.body;
        let room = usize::from(width).saturating_sub(2 + state.width());
        let name = shorten(&self.name, room);
        frame.set_string(x + 1, y, &name, theme::STRONG);
        frame.set_line(x + 1 + name.width() as u16, y, &state, state.width() as u16);
    }
}

impl View for RunnerView {
    fn title(&self) -> &'static str {
        "Runner"
    }

    fn keys(&self) -> Vec<Shown> {
        shown(scroll::KEYS)
    }

    fn press(&mut self, key: Key, cx: Context) -> Next {
        let Some(to) = action(scroll::KEYS, key) else {
            return Next::NotMine;
        };
        let all = self.overview(cx).len();
        self.overview.go(to, all, page(cx).height.into());
        Next::Stay
    }

    fn scroll(&mut self, by: isize, cx: Context) {
        let all = self.overview(cx).len();
        self.overview.go_by(by, all, page(cx).height.into());
    }

    fn refresh(&mut self, cx: Context) {
        self.scroll(0, cx);
    }

    fn status(&self, cx: Context) -> Line<'static> {
        if !cx.machine.knows() {
            return Line::default();
        }
        let below = self
            .overview(cx)
            .len()
            .saturating_sub(self.overview.above());
        match below > page(cx).height.into() {
            true => Line::raw("more below"),
            false => Line::default(),
        }
    }

    fn moves_in(&self, cx: Context) -> Option<Duration> {
        let row = Row::new(self.runner(cx)?);
        if row.is_in_progress() {
            return Some(theme::SPINNER_TURN);
        }
        // The time in its state is counted in seconds.
        row.since.map(|_| Duration::from_secs(1))
    }

    fn draw(&self, cx: Context, frame: &mut Buffer) {
        self.draw_title(cx, frame);
        let page = page(cx);
        if away::draw(cx, page, frame) {
            return;
        }
        let lines = self.overview(cx).into_iter().skip(self.overview.above());
        for (y, line) in (page.top()..page.bottom()).zip(lines) {
            frame.set_line(page.x, y, &line, page.width);
        }
    }
}
