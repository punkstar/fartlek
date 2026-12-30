//! Asks when a runner that runs a job is to be stopped or restarted (TUI-50).

use crossterm::event::KeyCode;
use ratatui::buffer::Buffer;
use ratatui::text::{Line, Span};

use crate::away;
use crate::keys::{Binding, Key, Shown, action, shown};
use crate::orders::{Act, Deed, Order};
use crate::prose::{count, wrapped};
use crate::runner::Row;
use crate::scroll::{self, Scroll};
use crate::theme;
use crate::view::{Context, Next, View, page_in};

pub struct Stopping {
    /// To stop, or to restart.
    act: Act,
    names: Vec<String>,
    /// Whether one of them stops after its job already. Then only `now` is something else.
    is_draining: bool,
    page: Scroll,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum When {
    AfterThisJob,
    Now,
    Never,
}

const AFTER: Binding<When> = Binding {
    on: &[Key::char('a')],
    action: When::AfterThisJob,
    shown: "a",
    hint: "a after this job",
    help: "do it when the job has ended",
};
/// A capital letter, because whoever is asked something takes a small one for a no.
const NOW: Binding<When> = Binding {
    on: &[Key::char('N')],
    action: When::Now,
    shown: "N",
    hint: "N now",
    help: "do it at once, and cancel the job",
};
const NEVER: Binding<When> = Binding {
    on: &[Key::of(KeyCode::Esc), Key::char('n')],
    action: When::Never,
    shown: "Esc n",
    hint: "Esc leave it",
    help: "go back, and change nothing",
};
const KEYS: &[Binding<When>] = &[AFTER, NOW, NEVER];
const KEYS_WHILE_DRAINING: &[Binding<When>] = &[NOW, NEVER];

impl Stopping {
    pub fn new(act: Act, names: Vec<String>) -> Self {
        Self {
            act,
            names,
            is_draining: false,
            page: Scroll::default(),
        }
    }

    fn bindings(&self) -> &'static [Binding<When>] {
        match self.is_draining {
            true => KEYS_WHILE_DRAINING,
            false => KEYS,
        }
    }

    /// The ones that are still there, as they are now.
    fn rows(&self, cx: Context) -> Vec<Row> {
        let known = &cx.machine.known.runners;
        let there = self.names.iter().filter_map(|name| known.get(name));
        there.map(Row::new).collect()
    }

    fn lines(&self, cx: Context) -> Vec<Line<'static>> {
        let width = page_in(cx.body).width.into();
        let rows = self.rows(cx);
        let what = match &rows[..] {
            [] => {
                return vec![
                    Line::raw("There is nothing to stop any more. The runner was removed."),
                    Line::default(),
                    Line::raw("Esc goes back."),
                ];
            }
            [only] => only.name.clone(),
            several => count(several.len(), "runner"),
        };
        let verb = self.act.verb();
        let title = format!("{}{} {what}?", verb[..1].to_uppercase(), &verb[1..]);
        let mut page = vec![Line::styled(title, theme::STRONG), Line::default()];
        for row in &rows {
            let (name, job) = (&row.name, &row.job);
            let text = match (row.has_a_job(), row.is_in_progress()) {
                (true, true) => format!("{name} stops when its job {job} has ended."),
                (true, false) => format!("{name} runs the job {job}."),
                (false, _) => format!("{name} runs no job."),
            };
            page.extend(wrapped(&text, width));
        }
        let names: Vec<_> = rows.iter().map(|row| &*row.name).collect();
        let command = format!("fartlek {verb} {}", names.join(" "));
        let mut offer = |key: &'static str, title: &'static str, text: &str, command: String| {
            page.push(Line::default());
            page.push(Line::from(vec![
                Span::styled(format!("{key}  "), theme::STRONG),
                Span::raw(title),
            ]));
            for line in wrapped(text, width - 3) {
                page.push(indented(line));
            }
            for line in wrapped(&format!("`{command}`"), width - 3) {
                page.push(indented(line));
            }
        };
        if !self.is_draining {
            offer(
                "a",
                "After this job",
                "It waits for the job to end, for 6 hours at most.",
                command.clone(),
            );
        }
        offer(
            "N",
            "Now",
            "The job is cancelled.",
            format!("{command} --now"),
        );
        page
    }

    /// What is to be done to each. Only a runner that is seen to run a job here is stopped in the middle
    /// of one.
    fn order(&self, now: bool, cx: Context) -> Order {
        let deed = |row: &Row| {
            let now = now && row.has_a_job();
            match self.act {
                Act::Start => Deed::Start,
                Act::Stop => Deed::Stop { now },
                Act::Restart => Deed::Restart { now },
            }
        };
        let rows = self.rows(cx).into_iter();
        Order {
            act: self.act,
            runners: rows
                .map(|row| (row.name.clone(), vec![deed(&row)]))
                .collect(),
        }
    }
}

fn indented(mut line: Line<'static>) -> Line<'static> {
    line.spans.insert(0, Span::raw("   "));
    line
}

impl View for Stopping {
    fn title(&self) -> &'static str {
        match self.act {
            Act::Restart => "Restarting a busy runner",
            _ => "Stopping a busy runner",
        }
    }

    fn keys(&self) -> Vec<Shown> {
        [shown(self.bindings()), shown(scroll::KEYS)].concat()
    }

    fn is_question(&self) -> bool {
        true
    }

    fn press(&mut self, key: Key, cx: Context) -> Next {
        if let Some(to) = action(scroll::KEYS, key) {
            let (all, room) = (self.lines(cx).len(), page_in(cx.body).height.into());
            self.page.go(to, all, room);
            return Next::Stay;
        }
        let Some(when) = action(self.bindings(), key) else {
            return Next::NotMine;
        };
        if when == When::Never {
            return Next::Back;
        }
        // Without a daemon nobody knows what runs.
        if !cx.machine.knows() || self.rows(cx).is_empty() {
            return Next::Stay;
        }
        Next::Do(self.order(when == When::Now, cx))
    }

    fn scroll(&mut self, by: isize, cx: Context) {
        let (all, room) = (self.lines(cx).len(), page_in(cx.body).height.into());
        self.page.go_by(by, all, room);
    }

    fn refresh(&mut self, cx: Context) {
        let rows = self.rows(cx);
        let drains = |row: &Row| row.has_a_job() && row.is_in_progress();
        self.is_draining = rows.iter().any(drains);
        self.scroll(0, cx);
    }

    fn status(&self, cx: Context) -> Line<'static> {
        let below = self.lines(cx).len().saturating_sub(self.page.above());
        match cx.machine.knows() && below > page_in(cx.body).height.into() {
            true => Line::raw("more below"),
            false => Line::default(),
        }
    }

    fn draw(&self, cx: Context, frame: &mut Buffer) {
        let page = page_in(cx.body);
        if away::draw(cx, page, frame) {
            return;
        }
        let lines = self.lines(cx).into_iter().skip(self.page.above());
        for (y, line) in (page.top()..page.bottom()).zip(lines) {
            frame.set_line(page.x, y, &line, page.width);
        }
    }
}
