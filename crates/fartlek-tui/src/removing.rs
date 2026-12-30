//! Asks before runners are removed, and says what goes with them (TUI-51).

use std::time::Duration;

use crossterm::event::KeyCode;
use ratatui::buffer::Buffer;
use ratatui::text::{Line, Span};

use crate::asking::{NOW, Page, When, offer, width};
use crate::keys::{Binding, Key, Shown, action, shown};
use crate::machine::Trouble;
use crate::orders::{Act, Deed, Order};
use crate::prose::{count, marked, waiting, wrapped};
use crate::runner::Row;
use crate::scroll;
use crate::theme;
use crate::view::{Context, Next, View};
use crate::wishes::{Answer, Wish, Wishes};

pub struct Removing {
    names: Vec<String>,
    /// How often each was registered when it was looked at. Once more, and there is something else to agree
    /// to.
    registrations: Vec<u32>,
    turn: u64,
    look: Look,
    jobs: Jobs,
    page: Page,
}

/// What is known of what goes.
enum Look {
    /// The daemon and GitHub are asked.
    Waiting,
    /// For each runner, what removing it means.
    Seen(Vec<Vec<String>>),
    Failed(Trouble),
}

/// Whether the runners run jobs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Jobs {
    None,
    Some,
    /// One of the runners stops after its job already.
    Draining,
}

const YES: Binding<When> = Binding {
    on: &[Key::char('y')],
    action: When::AfterThisJob,
    shown: "y",
    hint: "y remove",
    help: "remove it",
};
const AFTER: Binding<When> = Binding {
    on: &[Key::char('a')],
    action: When::AfterThisJob,
    shown: "a",
    hint: "a after this job",
    help: "remove it when the job has ended",
};
const NEVER: Binding<When> = Binding {
    on: &[Key::of(KeyCode::Esc), Key::char('n')],
    action: When::Never,
    shown: "Esc n",
    hint: "Esc keep it",
    help: "go back, and remove nothing",
};
const KEYS: &[Binding<When>] = &[YES, NEVER];
const KEYS_WITH_JOBS: &[Binding<When>] = &[AFTER, NOW, NEVER];
const KEYS_WHILE_DRAINING: &[Binding<When>] = &[NOW, NEVER];
const KEYS_WHILE_WAITING: &[Binding<When>] = &[NEVER];

impl Removing {
    pub fn new(names: Vec<String>) -> Self {
        Self {
            names,
            registrations: vec![],
            turn: 0,
            look: Look::Waiting,
            jobs: Jobs::None,
            page: Page::default(),
        }
    }

    fn bindings(&self) -> &'static [Binding<When>] {
        if self.names.is_empty() {
            return KEYS_WHILE_WAITING;
        }
        match (&self.look, self.jobs) {
            (Look::Waiting | Look::Failed(_), _) => KEYS_WHILE_WAITING,
            (_, Jobs::None) => KEYS,
            (_, Jobs::Some) => KEYS_WITH_JOBS,
            (_, Jobs::Draining) => KEYS_WHILE_DRAINING,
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
        let what = match &self.names[..] {
            [] => {
                return vec![
                    Line::raw("There is nothing to remove any more."),
                    Line::default(),
                    Line::raw("Esc goes back."),
                ];
            }
            [only] => only.clone(),
            several => count(several.len(), "runner"),
        };
        let mut page = vec![
            Line::styled(format!("Remove {what}?"), theme::STRONG),
            Line::default(),
        ];
        let seen = match &self.look {
            Look::Waiting => {
                let text = "Looking what there is to remove, here and on GitHub…";
                page.extend(waiting(cx.now, text));
                return page;
            }
            Look::Failed(Trouble { what, why, next }) => {
                let symbol = Span::styled(theme::BROKEN_SYMBOL, theme::BROKEN);
                page.extend(marked(
                    symbol,
                    &format!("Could not {what}, because {why}."),
                    width,
                ));
                page.push(Line::default());
                page.extend(wrapped(next, width));
                return page;
            }
            Look::Seen(seen) => seen,
        };
        for (name, steps) in self.names.iter().zip(seen) {
            page.extend(wrapped(
                &format!("This will remove the runner {name}:"),
                width,
            ));
            for step in steps {
                page.extend(marked(Span::raw("-"), step, width));
            }
            page.push(Line::default());
        }
        let rows = self.rows(cx);
        let with_a_job: Vec<_> = rows.iter().filter(|row| row.has_a_job()).collect();
        for row in &with_a_job {
            page.extend(wrapped(&row.what_it_runs(), width));
        }
        if !with_a_job.is_empty() {
            page.push(Line::default());
        }
        let names = self.names.join(" ");
        if self.jobs == Jobs::None {
            let command = format!("fartlek rm {names}");
            page.extend(offer("y", "Remove", "", &command, width));
            return page;
        }
        if self.jobs == Jobs::Some {
            let mut text =
                "It waits for the job to end, for 6 hours at most, and then removes the runner. \
                            Keep Fartlek open until then, because GitHub is asked from here."
                    .to_owned();
            if with_a_job.len() < rows.len() {
                text += " A runner without a job is removed at once.";
            }
            let command = format!("fartlek stop {names} && fartlek rm {names}");
            page.extend(offer("a", "After this job", &text, &command, width));
            page.push(Line::default());
        }
        let command = format!("fartlek rm {names} --now");
        page.extend(offer("N", "Now", "The job is cancelled.", &command, width));
        page
    }

    /// What is to be done to each. Only a runner that is seen to run a job here loses one.
    fn order(&self, now: bool, cx: Context) -> Order {
        let deeds = |row: &Row| match (row.has_a_job(), now) {
            (true, true) => vec![Deed::Remove { now: true }],
            (true, false) => vec![Deed::Stop { now: false }, Deed::Remove { now: false }],
            (false, _) => vec![Deed::Remove { now: false }],
        };
        let rows = self.rows(cx).into_iter();
        Order {
            act: Act::Remove,
            runners: rows.map(|row| (row.name.clone(), deeds(&row))).collect(),
        }
    }
}

impl View for Removing {
    fn title(&self) -> &'static str {
        "Removing a runner"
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
        if !cx.machine.knows() {
            return Next::Stay;
        }
        Next::Do(self.order(when == When::Now, cx))
    }

    fn scroll(&mut self, by: isize, cx: Context) {
        self.page.scroll(by, self.lines(cx).len(), cx);
    }

    fn refresh(&mut self, cx: Context) {
        if cx.machine.knows() {
            let known = &cx.machine.known.runners;
            // Once one is gone, the others are asked about anew.
            self.names.retain(|name| known.contains_key(name));
            let runners = self.names.iter().filter_map(|name| known.get(name));
            let registrations: Vec<_> = runners.map(|runner| runner.registrations).collect();
            if registrations != self.registrations {
                self.registrations = registrations;
                self.look = Look::Waiting;
                self.turn += 1;
            }
            let rows = self.rows(cx);
            self.jobs = if rows
                .iter()
                .any(|row| row.has_a_job() && row.is_in_progress())
            {
                Jobs::Draining
            } else if rows.iter().any(Row::has_a_job) {
                Jobs::Some
            } else {
                Jobs::None
            };
        }
        self.scroll(0, cx);
    }

    fn wishes(&self) -> Wishes {
        let wish = Wish::Removal {
            runners: self.names.clone(),
            turn: self.turn,
        };
        let is_wished = matches!(self.look, Look::Waiting) && !self.names.is_empty();
        [None, None, is_wished.then_some(wish)]
    }

    fn hear(&mut self, _wish: &Wish, answer: Answer, _cx: Context) {
        self.look = match answer {
            Answer::Removal(seen) => Look::Seen(seen),
            Answer::Trouble(trouble) => Look::Failed(trouble),
            _ => return,
        };
    }

    fn moves_in(&self, _cx: Context) -> Option<Duration> {
        matches!(self.look, Look::Waiting).then_some(theme::SPINNER_TURN)
    }

    fn status(&self, cx: Context) -> Line<'static> {
        self.page.status(self.lines(cx).len(), cx)
    }

    fn draw(&self, cx: Context, frame: &mut Buffer) {
        self.page.draw(self.lines(cx), cx, frame);
    }
}
