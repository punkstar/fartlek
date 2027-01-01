//! Step three: what the daemon does, step by step, as the command line shows it (TUI-42).

use std::time::SystemTime;

use crossterm::event::KeyCode;
use fartlek_api::daemon::v1::{Operation, OperationState, Step, StepState};
use ratatui::buffer::Buffer;
use ratatui::text::{Line, Span};

use crate::asking::Page;
use crate::keys::{Binding, Key, Shown, action, shown};
use crate::orders::About;
use crate::prose::count;
use crate::scroll;
use crate::theme;
use crate::view::{Context, Next};

pub struct Progress {
    target: String,
    names: Vec<String>,
    /// The operation that adds each, once there is one.
    operations: Vec<Option<u64>>,
    page: Page,
    /// Whether there is nothing more to see, or the person has seen enough.
    is_over: bool,
}

#[derive(Clone, Copy)]
struct Leave;

const KEYS: &[Binding<Leave>] = &[Binding {
    on: &[Key::of(KeyCode::Esc), Key::of(KeyCode::Enter)],
    action: Leave,
    shown: "Esc",
    hint: "Esc to the dashboard",
    help: "go to the dashboard. Adding goes on",
}];

impl Progress {
    pub fn new(target: String, names: Vec<String>) -> Self {
        Self {
            target,
            operations: vec![None; names.len()],
            names,
            page: Page::default(),
            is_over: false,
        }
    }

    pub fn about(&self) -> About<'_> {
        About::Runners(&self.names)
    }

    pub fn keys(&self) -> Vec<Shown> {
        [shown(KEYS), shown(scroll::KEYS)].concat()
    }

    pub fn press(&mut self, key: Key, cx: Context) -> Next {
        let lines = self.lines(cx).len();
        if action(KEYS, key).is_some() {
            self.is_over = true;
        } else if !self.page.press(key, lines, cx) {
            return Next::NotMine;
        }
        Next::Stay
    }

    pub fn scroll(&mut self, by: isize, cx: Context) {
        self.page.scroll(by, self.lines(cx).len(), cx);
    }

    pub fn refresh(&mut self, cx: Context) {
        for (name, operation) in self.names.iter().zip(&mut self.operations) {
            *operation = cx.orders.operation(name).or(*operation);
        }
        // What failed stays until the person has dismissed it (TUI-52).
        self.is_over |= cx.orders.is_settled(&self.names);
        self.scroll(0, cx);
    }

    /// The first of the new runners, once there is nothing more to see.
    pub fn is_over(&self) -> Option<&str> {
        let first = self.names.first().filter(|_| self.is_over);
        first.map(String::as_str)
    }

    pub fn status(&self, cx: Context) -> Line<'static> {
        self.page.status(self.lines(cx).len(), cx)
    }

    fn lines(&self, cx: Context) -> Vec<Line<'static>> {
        let what = match &self.names[..] {
            [only] => only.clone(),
            several => count(several.len(), "runner"),
        };
        let title = format!("Adding {what} for {}", self.target);
        let mut lines = vec![Line::styled(title, theme::STRONG), Line::default()];
        let known = &cx.machine.known.operations;
        for (name, operation) in self.names.iter().zip(&self.operations) {
            let operation = operation.and_then(|id| known.get(&id));
            let steps = operation.map(|operation| steps(operation, cx.now));
            let Some(steps) = steps else {
                let waits = Span::styled(format!("· {name} has not begun yet"), theme::QUIET);
                lines.push(Line::from(waits));
                continue;
            };
            if self.names.len() == 1 {
                lines.extend(steps);
                continue;
            }
            // The ones that are at work have their steps, and the others are one line.
            let state = operation.map(Operation::state);
            let (symbol, style) = match state {
                Some(OperationState::Succeeded) => ("✓", theme::GOOD),
                Some(OperationState::Failed) => (theme::BROKEN_SYMBOL, theme::BROKEN),
                _ => (theme::spinner(cx.now), theme::WORKING),
            };
            let is_over = matches!(
                state,
                Some(OperationState::Succeeded | OperationState::Failed)
            );
            lines.push(Line::from(vec![
                Span::styled(symbol, style),
                Span::raw(format!(" {name}")),
            ]));
            if !is_over {
                for mut step in steps {
                    step.spans.insert(0, Span::raw("  "));
                    lines.push(step);
                }
            }
        }
        lines
    }

    pub fn draw(&self, cx: Context, frame: &mut Buffer) {
        self.page.draw(self.lines(cx), cx, frame);
    }
}

fn steps(operation: &Operation, now: SystemTime) -> Vec<Line<'static>> {
    let steps = operation.steps.iter();
    steps.map(|step| line(operation, step, now)).collect()
}

/// The symbols and the words are the ones of the command line's checklist.
fn line(operation: &Operation, step: &Step, now: SystemTime) -> Line<'static> {
    let failed = !step.name.is_empty() && step.name == operation.failed_step;
    let at_work = (theme::spinner(now), theme::WORKING);
    let ((symbol, style), word) = match step.state() {
        StepState::Unspecified | StepState::Pending => (("·", theme::QUIET), ""),
        StepState::Running => (at_work, ""),
        StepState::Done => (("✓", theme::GOOD), ""),
        StepState::Failed => ((theme::BROKEN_SYMBOL, theme::BROKEN), " (failed)"),
        StepState::Undoing if failed => (at_work, " (failed, undoing)"),
        StepState::Undoing => (at_work, " (undoing)"),
        StepState::Undone if failed => ((theme::BROKEN_SYMBOL, theme::BROKEN), " (failed, undone)"),
        StepState::Undone => (("↺", theme::QUIET), " (undone)"),
    };
    Line::from(vec![
        Span::styled(symbol, style),
        Span::raw(format!(" {}{word}", step.title)),
    ])
}
