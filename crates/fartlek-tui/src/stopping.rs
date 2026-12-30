//! Asks when a runner that runs a job is to be stopped or restarted (TUI-50).

use crossterm::event::KeyCode;
use ratatui::buffer::Buffer;
use ratatui::text::Line;

use crate::asking::{NOW, Page, When, offer, width};
use crate::keys::{Binding, Key, Shown, action, shown};
use crate::orders::{Act, Deed, Order};
use crate::prose::{count, wrapped};
use crate::runner::Row;
use crate::scroll;
use crate::theme;
use crate::view::{Context, Next, View};

pub struct Stopping {
    /// To stop, or to restart.
    act: Act,
    names: Vec<String>,
    /// Whether one of them stops after its job already. Then only `now` is something else.
    is_draining: bool,
    page: Page,
}

const AFTER: Binding<When> = Binding {
    on: &[Key::char('a')],
    action: When::AfterThisJob,
    shown: "a",
    hint: "a after this job",
    help: "do it when the job has ended",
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
            page: Page::default(),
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
        let width = width(cx);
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
            page.extend(wrapped(&row.what_it_runs(), width));
        }
        let names: Vec<_> = rows.iter().map(|row| &*row.name).collect();
        let command = format!("fartlek {verb} {}", names.join(" "));
        if !self.is_draining {
            let text = "It waits for the job to end, for 6 hours at most.";
            page.push(Line::default());
            page.extend(offer("a", "After this job", text, &command, width));
        }
        let command = format!("{command} --now");
        page.push(Line::default());
        page.extend(offer("N", "Now", "The job is cancelled.", &command, width));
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
                Act::Remove => Deed::Remove { now },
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
        let lines = self.lines(cx).len();
        if self.page.press(key, lines, cx) {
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
        self.page.scroll(by, self.lines(cx).len(), cx);
    }

    fn refresh(&mut self, cx: Context) {
        let rows = self.rows(cx);
        let drains = |row: &Row| row.has_a_job() && row.is_in_progress();
        self.is_draining = rows.iter().any(drains);
        self.scroll(0, cx);
    }

    fn status(&self, cx: Context) -> Line<'static> {
        self.page.status(self.lines(cx).len(), cx)
    }

    fn draw(&self, cx: Context, frame: &mut Buffer) {
        self.page.draw(self.lines(cx), cx, frame);
    }
}
