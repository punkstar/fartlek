//! What a runner prints, as it prints it (TUI-32).

mod lines;

use std::time::SystemTime;

use crossterm::event::KeyCode;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget, Wrap};

use crate::Trouble;
use crate::keys::{Binding, Key, action};
use crate::prose::{could_not, count, prose, waiting};
use crate::scroll::Move;
use crate::table::shorten;
use crate::theme;
use crate::view::Next;
use crate::wishes::{Answer, Wish};

use lines::{Lines, MOST_LINES, rows};

pub struct Log {
    runner: String,
    /// The mark of the runner whose log it is. `None` while nobody wants to see it.
    mark: Option<String>,
    state: State,
    lines: Lines,
    /// Whether the window stays at the end.
    follows: bool,
    /// Whether a line that is too long goes on in the next row. If not, it is cut short.
    wraps: bool,
    top: Place,
    /// The number after that of the last line that was in the window.
    seen: u64,
}

enum State {
    /// The daemon has not answered yet.
    Asked,
    Open,
    /// The runner is gone, and nothing more comes.
    Ended,
    Trouble(Trouble),
}

/// A row of a line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Place {
    line: u64,
    /// Always zero if lines are not wrapped.
    row: usize,
}

#[derive(Clone, Copy)]
pub enum Action {
    Move(Move),
    Follow,
    Wrap,
}

pub const KEYS: &[Binding<Action>] = &[
    Binding {
        on: &[Key::char('f')],
        action: Action::Follow,
        shown: "f",
        hint: "f follow",
        help: "follow what the runner prints, or stop following",
    },
    Binding {
        on: &[Key::char('w')],
        action: Action::Wrap,
        shown: "w",
        hint: "w wrap",
        help: "show all of a long line, or cut it short",
    },
    Binding {
        on: &[Key::char('j'), Key::of(KeyCode::Down)],
        action: Action::Move(Move::Down),
        shown: "j ↓",
        hint: "j down",
        help: "go down",
    },
    Binding {
        on: &[Key::char('k'), Key::of(KeyCode::Up)],
        action: Action::Move(Move::Up),
        shown: "k ↑",
        hint: "k up",
        help: "go up, and stop following",
    },
    Binding {
        on: &[Key::char('g'), Key::of(KeyCode::Home)],
        action: Action::Move(Move::First),
        shown: "g Home",
        hint: "",
        help: "go to the oldest line that is kept here",
    },
    Binding {
        on: &[Key::char('G'), Key::of(KeyCode::End)],
        action: Action::Move(Move::Last),
        shown: "G End",
        hint: "",
        help: "go to the end, and follow",
    },
];

impl Log {
    pub fn of(runner: String) -> Self {
        Self {
            runner,
            mark: None,
            state: State::Asked,
            lines: Lines::default(),
            follows: true,
            wraps: false,
            top: Place::default(),
            seen: 0,
        }
    }

    /// Begins to read when it `is_shown` for the first time. Then it goes on, whether or not it is, so
    /// that it is where it was when somebody comes back to it. `mark` is the runner's, if there is one.
    pub fn refresh(&mut self, mark: Option<&str>, is_shown: bool, knows: bool) {
        let is_another = mark.is_some_and(|mark| self.mark.as_deref() != Some(mark));
        if !knows {
            self.begin(None);
        } else if is_another && (is_shown || self.mark.is_some()) {
            self.begin(mark);
        }
    }

    fn begin(&mut self, mark: Option<&str>) {
        self.mark = mark.map(str::to_owned);
        self.state = State::Asked;
        self.empty();
    }

    fn empty(&mut self) {
        self.lines = Lines::default();
        self.follows = true;
        (self.top, self.seen) = (Place::default(), 0);
    }

    pub fn wish(&self) -> Option<Wish> {
        Some(Wish::Log {
            runner: self.runner.clone(),
            mark: self.mark.clone()?,
            // One more than is kept, so that there is something to drop if there are older ones.
            lines: MOST_LINES as u64 + 1,
        })
    }

    pub fn hear(&mut self, answer: Answer) {
        match answer {
            Answer::Jobs(_) => {}
            Answer::LogBegins => {
                self.empty();
                self.state = State::Open;
            }
            Answer::Log(more) => {
                if more.missed {
                    self.lines.missed();
                }
                for piece in &more.pieces {
                    self.lines.add(piece);
                }
            }
            Answer::LogEnds => self.state = State::Ended,
            Answer::Trouble(trouble) => self.state = State::Trouble(trouble),
        }
    }

    pub fn is_loading(&self) -> bool {
        matches!(self.state, State::Asked) && self.mark.is_some()
    }

    pub fn press(&mut self, key: Key, page: Rect) -> Next {
        match action(KEYS, key) {
            Some(Action::Move(Move::Down)) => self.scroll(1, page),
            Some(Action::Move(Move::Up)) => self.scroll(-1, page),
            Some(Action::Move(Move::First)) => self.go_to(self.oldest()),
            Some(Action::Move(Move::Last)) => self.follows = true,
            Some(Action::Follow) => self.follows = !self.follows,
            Some(Action::Wrap) => {
                self.wraps = !self.wraps;
                self.top.row = 0;
            }
            None => return Next::NotMine,
        }
        Next::Stay
    }

    /// Goes down by so many rows, or up. Up is where nothing new comes, so that ends following.
    pub fn scroll(&mut self, by: isize, page: Rect) {
        let rows = by.unsigned_abs();
        let top = match by < 0 {
            true => self.above(self.top, rows, page),
            false => self.below(self.top, rows, page),
        };
        self.go_to(top);
    }

    /// The top of all that is kept.
    fn oldest(&self) -> Place {
        Place {
            line: self.lines.first(),
            row: 0,
        }
    }

    /// Has the window begin there. If that is further up, it ends following.
    fn go_to(&mut self, top: Place) {
        self.follows &= top >= self.top;
        self.top = top;
    }

    /// Finds the window again, after there are other lines or it has another size.
    pub fn settle(&mut self, page: Rect) {
        let oldest = self.oldest();
        let room = usize::from(page.height).max(1);
        // The last row of all is the last in the window.
        let last = Place {
            line: self.lines.end().saturating_sub(1).max(oldest.line),
            row: 0,
        };
        let last = Place {
            row: self.rows_of(last.line, page) - 1,
            ..last
        };
        let lowest = self.above(last, room - 1, page);
        if self.follows {
            self.top = lowest;
        } else {
            let row = self.top.row.min(self.rows_of(self.top.line, page) - 1);
            self.top = Place { row, ..self.top }.max(oldest).min(lowest);
        }
        if !self.lines.is_empty() {
            let bottom = self.below(self.top, room - 1, page);
            self.seen = self.seen.max(bottom.line + 1);
        }
    }

    /// How many rows a line takes.
    fn rows_of(&self, line: u64, page: Rect) -> usize {
        match self.lines.get(line) {
            Some(line) if self.wraps => rows(&line.text, page.width.into()).count(),
            _ => 1,
        }
    }

    fn above(&self, from: Place, mut by: usize, page: Rect) -> Place {
        let mut at = from;
        while by > at.row {
            if at.line <= self.lines.first() {
                return Place { row: 0, ..at };
            }
            by -= at.row + 1;
            let line = at.line - 1;
            let row = self.rows_of(line, page) - 1;
            at = Place { line, row };
        }
        Place {
            row: at.row - by,
            ..at
        }
    }

    fn below(&self, from: Place, mut by: usize, page: Rect) -> Place {
        let mut at = from;
        loop {
            let left = self.rows_of(at.line, page).saturating_sub(at.row + 1);
            if by <= left || at.line + 1 >= self.lines.end() {
                return Place {
                    row: at.row + by.min(left),
                    ..at
                };
            }
            by -= left + 1;
            at = Place {
                line: at.line + 1,
                row: 0,
            };
        }
    }

    pub fn status(&self) -> Line<'static> {
        if self.lines.is_empty() {
            return Line::default();
        }
        let mut status = Line::raw(match (&self.state, self.follows) {
            (State::Ended, _) => "the runner was removed",
            (_, true) => "following",
            (_, false) => "paused",
        });
        let newer = self.lines.end().saturating_sub(self.seen);
        if newer > 0 {
            let newer = count(usize::try_from(newer).unwrap_or(usize::MAX), "newer line");
            status.push_span(Span::raw(" · "));
            status.push_span(Span::styled(format!("↓ {newer}"), theme::STRONG));
        }
        let oldest = self.lines.first();
        if !self.follows && oldest > 0 && self.top.line == oldest {
            let command = format!(" · older ones: `fartlek logs {}`", self.runner);
            status.extend(prose(&command).spans.into_iter().map(|span| {
                let text = span.content.into_owned();
                Span::styled(text, span.style)
            }));
        }
        status
    }

    pub fn draw(&self, now: SystemTime, page: Rect, frame: &mut Buffer) {
        // As on the other tabs, sentences have a free line above them.
        let sentences = Rect {
            y: page.y + 1,
            height: page.height - 1,
            ..page
        };
        let say = |lines: Vec<Line>, frame: &mut Buffer| {
            let page_of = Paragraph::new(lines).wrap(Wrap { trim: false });
            page_of.render(sentences, frame);
        };
        let runner = &self.runner;
        match &self.state {
            State::Trouble(trouble) => return say(could_not(trouble), frame),
            State::Asked if self.mark.is_none() => {
                let text = format!("{runner} was removed, and its log with it.");
                return say(vec![Line::raw(text)], frame);
            }
            State::Asked => return say(waiting(now, "Reading the log…"), frame),
            State::Open | State::Ended if self.lines.is_empty() => {
                let text = match self.state {
                    State::Ended => format!("{runner} was removed, and its log with it."),
                    _ => format!(
                        "{runner} has printed nothing yet. What it prints appears here as soon as it does."
                    ),
                };
                return say(vec![Line::raw(text)], frame);
            }
            State::Open | State::Ended => {}
        }
        let width = usize::from(page.width);
        let mut y = page.top();
        for number in self.top.line..self.lines.end() {
            let Some(line) = self.lines.get(number) else {
                return;
            };
            let style = match line.is_printed {
                true => Style::new(),
                false => theme::QUIET,
            };
            let short;
            let (text, skipped) = match self.wraps {
                true if number == self.top.line => (line.text.as_str(), self.top.row),
                true => (line.text.as_str(), 0),
                false => {
                    short = shorten(&line.text, width);
                    (short.as_str(), 0)
                }
            };
            for row in rows(text, width).skip(skipped) {
                if y == page.bottom() {
                    return;
                }
                frame.set_stringn(page.x, y, row, width, style);
                y += 1;
            }
        }
    }
}
