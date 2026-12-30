//! The keys that do something to runners (TUI-50). They are the same wherever there is a runner.

use fartlek_api::runners::v1::{Runner, RunnerState};

use crate::keys::{Binding, Key};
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
];

/// Does it to these runners, or asks first if that can cancel a job. For several, `s` stops the ones that
/// run, and starts them all only if none does.
pub fn begin(what: Do, names: &[String], cx: Context) -> Next {
    let known = &cx.machine.known.runners;
    let runners: Vec<_> = names.iter().filter_map(|name| known.get(name)).collect();
    let on: Vec<_> = runners.iter().copied().filter(|one| is_on(one)).collect();
    let (act, runners) = match what {
        Do::StartOrStop if on.is_empty() => (Act::Start, runners),
        Do::StartOrStop => (Act::Stop, on),
        Do::Restart => (Act::Restart, runners),
        Do::Remove => (Act::Remove, runners),
    };
    if runners.is_empty() {
        return Next::Stay;
    }
    let rows = runners.into_iter().map(Row::new);
    let rows: Vec<_> = rows.collect();
    if act == Act::Remove {
        let names = rows.into_iter().map(|row| row.name);
        return Next::Open(Box::new(Removing::new(names.collect())));
    }
    if act != Act::Start && rows.iter().any(Row::has_a_job) {
        let names = rows.into_iter().map(|row| row.name);
        return Next::Open(Box::new(Stopping::new(act, names.collect())));
    }
    let deed = match act {
        Act::Start => Deed::Start,
        Act::Stop => Deed::Stop { now: false },
        Act::Restart => Deed::Restart { now: false },
        Act::Remove => Deed::Remove { now: false },
    };
    Next::Do(Order {
        act,
        runners: rows.into_iter().map(|row| (row.name, vec![deed])).collect(),
    })
}

/// Whether there is something to stop. One that has failed is to be started again.
fn is_on(runner: &Runner) -> bool {
    let state = runner.status.as_ref().map(|status| status.state());
    !matches!(state, Some(RunnerState::Stopped | RunnerState::Failed))
}
