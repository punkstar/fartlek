//! What is wrong with the machine as a whole, and when somebody looks (TUI-60).
//!
//! The checks are the ones of `fartlek doctor`. Nobody asks the daemon again and again whether something
//! has changed (TUI-1): the checks are run once everything is known, and again when the daemon says, or
//! GitHub, that something is different which they are about.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use fartlek_api::accounts::v1::Account;
use fartlek_api::daemon::v1::Acceptable;
use fartlek_api::runners::v1::{BlockedReason, FailedReason, RunnerIdentity};
use fartlek_api::storage::v1::Storage;
use fartlek_core::finding::storage::LEAST_FREE;

use crate::Trouble;
use crate::machine::{Link, Machine, SignIn};

/// Everything that `fartlek doctor` found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Findings {
    pub findings: Vec<Finding>,
    /// What could not be looked at. While there is any, that nothing was found means nothing.
    pub unchecked: Vec<Unchecked>,
    /// What needs nobody, because somebody accepted it (ACC-49).
    pub accepted: Vec<Accepted>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Accepted {
    /// Its `next` says how to take that back.
    pub finding: Finding,
    /// The name of the user who did.
    pub by: String,
    pub at: Option<SystemTime>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Finding {
    /// The rule that it comes from, such as `ACC-44`.
    pub rule: String,
    /// What is wrong, why that matters and what to do. Whole sentences, with commands between backticks.
    pub what: String,
    pub why: String,
    pub next: String,
    /// Whether it says that a runner waits for somebody, which the list of runners says too.
    pub is_state_of_runner: bool,
    /// What the daemon wants to hear from somebody who accepts it. `None` if nobody can (ACC-48).
    pub acceptable: Option<Acceptable>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Unchecked {
    pub rules: Vec<String>,
    /// A whole sentence.
    pub why: String,
}

/// The least time between two checkups. GitHub is asked about each target every time, and a runner that
/// fails again and again is not to keep it busy.
pub const REST: Duration = Duration::from_secs(5);

/// When to look, and what came of it.
#[derive(Default)]
pub struct Checkup {
    /// What was found last. `None` until somebody has looked at this daemon's machine.
    found: Option<Result<Findings, Trouble>>,
    /// How things were when somebody last began to look, and when that was.
    last: Option<(Basis, SystemTime)>,
    /// Counts the checkups. It is never set back, so that a late answer is not taken for another one.
    turn: u64,
    /// Whether nobody has come back from the last one yet.
    is_out: bool,
    /// Whether what the last one finds may be old already, because something was accepted since it began.
    is_late: bool,
}

/// What the checks are about. A job that begins or ends is none of it.
#[derive(PartialEq)]
struct Basis {
    runners: Vec<(Option<RunnerIdentity>, BlockedReason, FailedReason)>,
    accounts: BTreeMap<String, Account>,
    /// How much is free changes all the time. What counts is whether that is too little (STO-34).
    storage: Option<Storage>,
    is_nearly_full: bool,
    sign_in: SignIn,
}

/// Whether there is less room than runners need (STO-34). Not if nobody knows.
pub fn is_nearly_full(storage: &Storage) -> bool {
    storage.free_bytes.is_some_and(|free| free < LEAST_FREE)
}

impl Basis {
    /// `None` until everything is known.
    fn of(machine: &Machine) -> Option<Self> {
        if machine.link != Link::Up {
            return None;
        }
        let sign_in = machine.sign_in.clone()?;
        let known = &machine.known;
        let runners = known.runners.values().map(|runner| {
            let status = runner.status.clone().unwrap_or_default();
            let (blocked, failed) = (status.blocked_reason(), status.failed_reason());
            (runner.identity.clone(), blocked, failed)
        });
        Some(Self {
            runners: runners.collect(),
            accounts: known.accounts.clone(),
            is_nearly_full: known.storage.as_ref().is_some_and(is_nearly_full),
            storage: known.storage.clone().map(|storage| Storage {
                free_bytes: None,
                ..storage
            }),
            sign_in,
        })
    }
}

impl Checkup {
    pub fn found(&self) -> Option<&Result<Findings, Trouble>> {
        self.found.as_ref()
    }

    /// How many things there are that need a person, beside the runners that say so themselves, and how many
    /// could not be looked at. Both are zero until somebody has looked.
    pub fn counts(&self) -> (usize, usize) {
        match &self.found {
            None => (0, 0),
            Some(Err(_)) => (0, 1),
            Some(Ok(found)) => {
                let findings = found.findings.iter();
                let of_machine = findings.filter(|finding| !finding.is_state_of_runner);
                (of_machine.count(), found.unchecked.len())
            }
        }
    }

    /// The number of the checkup that is wanted. Each is run once.
    pub fn wanted(&self) -> Option<u64> {
        self.is_out.then_some(self.turn)
    }

    /// The daemon went away. Nobody knows whether what was found still holds.
    pub fn forget(&mut self) {
        *self = Self {
            turn: self.turn,
            ..Self::default()
        };
    }

    /// Looks at once, and not only when something has changed. Somebody who is looking already is enough.
    pub fn look_again(&mut self) {
        if !self.is_out {
            self.last = None;
        }
    }

    /// Somebody accepted something, or took that back. Whoever is looking may have looked before that.
    pub fn findings_changed(&mut self) {
        self.is_late = self.is_out;
        self.look_again();
    }

    /// Begins a checkup if there is a reason for one, and nobody is out.
    pub fn refresh(&mut self, machine: &Machine, now: SystemTime) {
        if self.is_out || self.rests_for(now) > Duration::ZERO {
            return;
        }
        let Some(basis) = Basis::of(machine) else {
            return;
        };
        if self.last.as_ref().is_some_and(|(last, _)| *last == basis) {
            return;
        }
        self.last = Some((basis, now));
        self.turn += 1;
        self.is_out = true;
    }

    /// After how long it is time to look again, if something has changed since the last time.
    pub fn moves_in(&self, machine: &Machine, now: SystemTime) -> Option<Duration> {
        let rest = self.rests_for(now);
        if self.is_out || rest.is_zero() {
            return None;
        }
        let (last, _) = self.last.as_ref()?;
        (Basis::of(machine)? != *last).then_some(rest)
    }

    pub fn came_back(&mut self, turn: u64, found: Result<Findings, Trouble>) {
        if self.wanted() == Some(turn) {
            self.found = Some(found);
            self.is_out = false;
            if std::mem::take(&mut self.is_late) {
                self.look_again();
            }
        }
    }

    fn rests_for(&self, now: SystemTime) -> Duration {
        let since = self.last.as_ref().map(|(_, began)| {
            // A clock that was set back does not make it wait longer.
            now.duration_since(*began).unwrap_or(REST)
        });
        REST.saturating_sub(since.unwrap_or(REST))
    }
}
