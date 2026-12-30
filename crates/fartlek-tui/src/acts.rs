//! The keys that do something to runners (TUI-50). They are the same wherever there is a runner.

use fartlek_api::runners::v1::{Runner, RunnerState};

use crate::keys::{Binding, Key};
use crate::labelling::Labelling;
use crate::orders::{Act, Deed, Order};
use crate::removing::Removing;
use crate::runner::Row;
use crate::stopping::Stopping;
use crate::view::{Context, Next};

#[derive(Clone, Copy)]
pub enum Do {
    StartOrStop,
    Restart,
    Remove,
    Label,
}

pub const KEYS: &[Binding<Do>] = &[
    Binding {
        on: &[Key::char('s')],
        action: Do::StartOrStop,
        shown: "s",
        hint: "s start/stop",
        help: "stop the runner, or start it if it is stopped",
    },
    Binding {
        on: &[Key::char('r')],
        action: Do::Restart,
        shown: "r",
        hint: "r restart",
        help: "stop the runner, and start it again",
    },
    Binding {
        on: &[Key::char('d')],
        action: Do::Remove,
        shown: "d",
        hint: "d remove",
        help: "remove the runner, here and from GitHub. It asks first",
    },
    Binding {
        on: &[Key::char('L')],
        action: Do::Label,
        shown: "L",
        hint: "L labels",
        help: "edit the runner's labels",
    },
];

/// Does it to these runners, or asks first if that can cancel a job. For several, `s` stops the ones that
/// run, and starts them all only if none does.
pub fn begin(what: Do, names: &[String], cx: Context) -> Next {
    let known = &cx.machine.known.runners;
    let runners: Vec<_> = names.iter().filter_map(|name| known.get(name)).collect();
    if runners.is_empty() {
        return Next::Stay;
    }
    let on: Vec<_> = runners.iter().copied().filter(|one| is_on(one)).collect();
    let rows = |runners: Vec<&Runner>| runners.into_iter().map(Row::new).collect::<Vec<_>>();
    match what {
        Do::StartOrStop if on.is_empty() => order(Act::Start, &Deed::Start, rows(runners)),
        Do::StartOrStop => stop(Act::Stop, &Deed::Stop { now: false }, rows(on)),
        Do::Restart => stop(Act::Restart, &Deed::Restart { now: false }, rows(runners)),
        Do::Remove => Next::Open(Box::new(Removing::new(names_of(rows(runners))))),
        Do::Label => Next::Open(Box::new(Labelling::new(names_of(rows(runners)), cx))),
    }
}

/// Asks first when to do it, if one of them runs a job.
fn stop(act: Act, deed: &Deed, rows: Vec<Row>) -> Next {
    match rows.iter().any(Row::has_a_job) {
        true => Next::Open(Box::new(Stopping::new(act, names_of(rows)))),
        false => order(act, deed, rows),
    }
}

fn order(act: Act, deed: &Deed, rows: Vec<Row>) -> Next {
    let runners = names_of(rows).into_iter();
    let runners = runners.map(|name| (name, vec![deed.clone()])).collect();
    Next::Do(Order { act, runners })
}

fn names_of(rows: Vec<Row>) -> Vec<String> {
    rows.into_iter().map(|row| row.name).collect()
}

/// Whether there is something to stop. One that has failed is to be started again.
fn is_on(runner: &Runner) -> bool {
    let state = runner.status.as_ref().map(|status| status.state());
    !matches!(state, Some(RunnerState::Stopped | RunnerState::Failed))
}
