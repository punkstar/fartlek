//! Asks before runners are repaired, and says what that does (TUI-71). There is no key for it, because it is
//! rarely needed. The palette has it.

use std::time::Duration;

use crossterm::event::KeyCode;
use ratatui::buffer::Buffer;
use ratatui::text::{Line, Span};

use crate::asking::{Page, offer, width};
use crate::keys::{Binding, Key, Shown, action, shown};
use crate::machine::Trouble;
use crate::orders::{Act, Deed, Order};
use crate::prose::{count, marked, waiting, wrapped};
use crate::scroll;
use crate::theme;
use crate::view::{Context, Next, View};
use crate::wishes::{Answer, Wish, Wishes};

pub struct Repairing {
    names: Vec<String>,
    look: Look,
    page: Page,
}

/// What is known of what will be done.
enum Look {
    /// The daemon and GitHub are asked.
    Waiting,
    /// For each runner, what repairing it means. Nothing for one that needs no repair.
    Seen(Vec<Vec<String>>),
    Failed(Trouble),
}

const YES: Binding<bool> = Binding {
    on: &[Key::char('y')],
    action: true,
    shown: "y",
    hint: "y repair",
    help: "repair it",
};
const NO: Binding<bool> = Binding {
    on: &[Key::of(KeyCode::Esc), Key::char('n')],
    action: false,
    shown: "Esc n",
    hint: "Esc leave it",
    help: "go back, and repair nothing",
};

impl Repairing {
    pub fn new(names: Vec<String>) -> Self {
        Self {
            names,
            look: Look::Waiting,
            page: Page::default(),
        }
    }

    fn bindings(&self) -> &'static [Binding<bool>] {
        match self.needed()[..] {
            [] => &[NO],
            _ => &[YES, NO],
        }
    }

    /// The ones that will be repaired after a yes.
    fn needed(&self) -> Vec<&String> {
        let Look::Seen(seen) = &self.look else {
            return vec![];
        };
        let all = self.names.iter().zip(seen);
        let needed = all.filter(|(_, steps)| !steps.is_empty());
        needed.map(|(name, _)| name).collect()
    }

    fn lines(&self, cx: Context) -> Vec<Line<'static>> {
        let width = width(cx);
        let what = match &self.names[..] {
            [only] => only.clone(),
            several => count(several.len(), "runner"),
        };
        let mut page = vec![
            Line::styled(format!("Repair {what}?"), theme::STRONG),
            Line::default(),
        ];
        let seen = match &self.look {
            Look::Waiting => {
                let text = "Looking what there is to repair, here and on GitHub…";
                page.extend(waiting(cx.now, text));
                return page;
            }
            Look::Failed(Trouble { what, why, next }) => {
                let symbol = Span::styled(theme::BROKEN_SYMBOL, theme::BROKEN);
                let what = format!("Could not {what}, because {why}.");
                page.extend(marked(symbol, &what, width));
                page.push(Line::default());
                page.extend(wrapped(next, width));
                return page;
            }
            Look::Seen(seen) => seen,
        };
        for (name, steps) in self.names.iter().zip(seen) {
            let text = match steps[..] {
                [] => format!(
                    "The runner {name} is left alone: it needs no repair, or cannot have one now."
                ),
                _ => format!("This will repair the runner {name}:"),
            };
            page.extend(wrapped(&text, width));
            for step in steps {
                page.extend(marked(Span::raw("-"), step, width));
            }
            page.push(Line::default());
        }
        let needed = self.needed();
        if !needed.is_empty() {
            let names: Vec<_> = needed.iter().map(|name| name.as_str()).collect();
            let command = format!("fartlek repair {}", names.join(" "));
            page.extend(offer("y", "Repair", "", &command, width));
        }
        page
    }
}

impl View for Repairing {
    fn title(&self) -> &'static str {
        "Repairing a runner"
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
        match action(self.bindings(), key) {
            None => Next::NotMine,
            Some(false) => Next::Back,
            // Without a daemon nobody can.
            Some(true) if !cx.machine.knows() => Next::Stay,
            Some(true) => {
                let needed = self.needed().into_iter();
                let runners = needed.map(|name| (name.clone(), vec![Deed::Repair]));
                Next::Do(Order {
                    act: Act::Repair,
                    runners: runners.collect(),
                })
            }
        }
    }

    fn scroll(&mut self, by: isize, cx: Context) {
        self.page.scroll(by, self.lines(cx).len(), cx);
    }

    fn refresh(&mut self, cx: Context) {
        self.scroll(0, cx);
    }

    fn wishes(&self) -> Wishes {
        let runners = self.names.clone();
        let is_wished = matches!(self.look, Look::Waiting);
        [None, None, is_wished.then_some(Wish::Repair { runners })]
    }

    fn hear(&mut self, _wish: &Wish, answer: Answer, _cx: Context) {
        self.look = match answer {
            Answer::Repair(seen) => Look::Seen(seen),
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
