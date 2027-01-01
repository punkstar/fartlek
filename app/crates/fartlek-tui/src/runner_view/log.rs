//! What a runner prints, as it prints it (TUI-32).

mod lines;
mod search;

use std::ops::Range;
use std::time::SystemTime;

use crossterm::event::KeyCode;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget, Wrap};

use crate::Trouble;
use crate::keys::{Binding, Key, Shown, action, shown};
use crate::prose::{could_not, count, prose, waiting};
use crate::scroll::Move;
use crate::theme;
use crate::view::Next;
use crate::wishes::{Answer, Wish};

use lines::{Lines, MOST_LINES, rows};
use search::{Search, Typing, found, part};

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
    /// What is looked for, once something is.
    search: Option<Search>,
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
    Search,
    Next,
    Previous,
}

pub const KEYS: &[Binding<Action>] = &[
    Binding {
        on: &[Key::char('/')],
        action: Action::Search,
        shown: "/",
        hint: "/ search",
        help: "look for what you type. Esc ends the search",
    },
    Binding {
        on: &[Key::char('n')],
        action: Action::Next,
        shown: "n",
        hint: "n next",
        help: "go to the next line with it, and after the last to the first",
    },
    Binding {
        on: &[Key::char('N')],
        action: Action::Previous,
        shown: "N",
        hint: "",
        help: "go to the line with it before, and before the first to the last",
    },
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
        hint: "",
        help: "go down",
    },
    Binding {
        on: &[Key::char('k'), Key::of(KeyCode::Up)],
        action: Action::Move(Move::Up),
        shown: "k ↑",
        hint: "",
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
            search: None,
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
        if let Some(search) = &mut self.search {
            // The numbers of lines begin again.
            search.forget();
        }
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
            Answer::Jobs(_)
            | Answer::Removal(_)
            | Answer::Repair(_)
            | Answer::Targets(_)
            | Answer::Checked(_)
            | Answer::TokenPage(_)
            | Answer::Opened(_) => {}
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
                if let Some(search) = &mut self.search {
                    search.failed = false;
                }
            }
            Answer::LogEnds => self.state = State::Ended,
            Answer::Trouble(trouble) => self.state = State::Trouble(trouble),
        }
    }

    pub fn is_loading(&self) -> bool {
        matches!(self.state, State::Asked) && self.mark.is_some()
    }

    /// Whether letters are what is looked for, and not keys.
    pub fn takes_text(&self) -> bool {
        self.search.as_ref().is_some_and(|search| search.is_typed)
    }

    pub fn keys(&self) -> Vec<Shown> {
        match self.takes_text() {
            true => shown(search::KEYS),
            false => shown(KEYS),
        }
    }

    pub fn paste(&mut self, text: &str, page: Rect) {
        let text = text.chars().filter(|c| !c.is_control()).collect::<String>();
        if self.takes_text() {
            self.type_in(|words| words.push_str(&text), page);
        }
    }

    /// Changes what is looked for, and looks for it from where the window was before.
    fn type_in(&mut self, change: impl FnOnce(&mut String), page: Rect) {
        let Some(search) = &mut self.search else {
            return;
        };
        change(&mut search.words);
        let (top, follows) = search.before;
        (self.top, self.follows) = (top, follows);
        // What is in the window counts, and after that whatever is nearest.
        let found = search
            .down(&self.lines, top.line..self.lines.end())
            .or_else(|| search.up(&self.lines, self.lines.first()..top.line));
        self.arrive(found, page);
    }

    /// Goes to another line that has what is looked for.
    fn step(&mut self, down: bool, page: Rect) {
        let Some(search) = &self.search else { return };
        let (first, end) = (self.lines.first(), self.lines.end());
        let found = match down {
            true => {
                let from = search
                    .at
                    .map_or(self.top.line, |at| at + 1)
                    .clamp(first, end);
                let below = search.down(&self.lines, from..end);
                below.or_else(|| search.down(&self.lines, first..from))
            }
            false => {
                let to = search.at.unwrap_or(self.top.line).clamp(first, end);
                let above = search.up(&self.lines, first..to);
                above.or_else(|| search.up(&self.lines, to..end))
            }
        };
        self.arrive(found, page);
    }

    /// Has the window show the line that was found, if one was. It then stays there.
    fn arrive(&mut self, line: Option<u64>, page: Rect) {
        let Some(search) = &mut self.search else {
            return;
        };
        search.at = line;
        search.failed = line.is_none() && !search.words.is_empty();
        let Some(line) = line else { return };
        self.follows = false;
        let at = Place {
            line,
            row: self.row_found(line, page),
        };
        let room = usize::from(page.height).max(1);
        let is_shown = self.top <= at && at <= self.below(self.top, room - 1, page);
        if !is_shown {
            self.top = self.above(at, room / 2, page);
        }
    }

    /// In which row of a line it is what is looked for.
    fn row_found(&self, line: u64, page: Rect) -> usize {
        let (Some(line), Some(search)) = (self.lines.get(line), &self.search) else {
            return 0;
        };
        let Some(range) = found(&line.text, &search.words).next() else {
            return 0;
        };
        if !self.wraps {
            return 0;
        }
        let mut end = 0;
        let rows = rows(&line.text, page.width.into());
        let ends = rows.map(|row| {
            end += row.len();
            end
        });
        ends.take_while(|end| *end <= range.start).count()
    }

    pub fn press(&mut self, key: Key, page: Rect) -> Next {
        if self.takes_text() {
            self.press_in_search(key, page);
            return Next::Stay;
        }
        if key == Key::of(KeyCode::Esc) && self.search.take().is_some() {
            return Next::Stay;
        }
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
            Some(Action::Search) => {
                self.search = Some(Search::from((self.top, self.follows)));
            }
            Some(Action::Next) => self.step(true, page),
            Some(Action::Previous) => self.step(false, page),
            None => return Next::NotMine,
        }
        Next::Stay
    }

    fn press_in_search(&mut self, key: Key, page: Rect) {
        let Some(search) = &mut self.search else {
            return;
        };
        match (action(search::KEYS, key), key.code) {
            (Some(Typing::Keep), _) if search.words.is_empty() => self.search = None,
            (Some(Typing::Keep), _) => search.is_typed = false,
            (Some(Typing::Drop), _) => {
                (self.top, self.follows) = search.before;
                self.search = None;
            }
            (None, KeyCode::Backspace) => self.type_in(|words| _ = words.pop(), page),
            (None, KeyCode::Char(letter)) if !key.ctrl => {
                self.type_in(|words| words.push(letter), page);
            }
            (None, _) => {}
        }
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
        let search = self.search.as_ref();
        if let Some(search) = search.filter(|search| search.is_typed) {
            return search.status();
        }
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
        if let Some(search) = search {
            status.push_span(Span::raw(" · "));
            status.extend(search.status().spans);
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
        self.draw_lines(page, frame);
    }

    fn draw_lines(&self, page: Rect, frame: &mut Buffer) {
        let width = usize::from(page.width);
        let search = self.search.as_ref();
        let words = search.map_or("", |search| search.words.as_str());
        let mut y = page.top();
        for number in self.top.line..self.lines.end() {
            let Some(line) = self.lines.get(number) else {
                return;
            };
            let style = match line.is_printed {
                true => Style::new(),
                false => theme::QUIET,
            };
            let is_current = search.is_some_and(|search| search.at == Some(number));
            let marks: Vec<_> = found(&line.text, words).collect();
            if !self.wraps {
                // Where it was found has to be in the window.
                let first = marks.first().filter(|_| is_current).cloned();
                let part = part(&line.text, first, width);
                let shown = part.range.clone();
                let x = page.x + u16::from(part.has_before);
                draw_marked(&line.text, shown, &marks, (x, y), style, frame);
                if part.has_before {
                    frame.set_string(page.x, y, "…", style);
                }
                if part.has_after {
                    frame.set_string(page.right() - 1, y, "…", style);
                }
                if is_current {
                    frame.set_string(page.x - 1, y, CURRENT, theme::STRONG);
                }
                y += 1;
                if y == page.bottom() {
                    return;
                }
                continue;
            }
            let skipped = match number == self.top.line {
                true => self.top.row,
                false => 0,
            };
            let mut end = 0;
            for (index, row) in rows(&line.text, width).enumerate() {
                let start = end;
                end += row.len();
                if index < skipped {
                    continue;
                }
                draw_marked(&line.text, start..end, &marks, (page.x, y), style, frame);
                if is_current && index == 0 {
                    frame.set_string(page.x - 1, y, CURRENT, theme::STRONG);
                }
                y += 1;
                if y == page.bottom() {
                    return;
                }
            }
        }
    }
}

/// Stands before the line that was found last.
const CURRENT: &str = "▸";

/// Draws a part of a line, and has what was found in the line stand out.
fn draw_marked(
    text: &str,
    shown: Range<usize>,
    marks: &[Range<usize>],
    (mut x, y): (u16, u16),
    style: Style,
    frame: &mut Buffer,
) {
    let mut at = shown.start;
    let mut draw = |range: Range<usize>, style: Style| {
        if !range.is_empty() {
            (x, _) = frame.set_stringn(x, y, &text[range], usize::MAX, style);
        }
    };
    for mark in marks {
        let start = mark.start.clamp(at, shown.end);
        let end = mark.end.clamp(start, shown.end);
        draw(at..start, style);
        draw(start..end, style.add_modifier(Modifier::REVERSED));
        at = end;
    }
    draw(at..shown.end, style);
}
