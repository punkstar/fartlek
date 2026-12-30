//! What an operation is, and what happens to it next.
//!
//! An operation is a list of steps. They run in order. If one fails, the ones that ran are
//! undone in reverse order. [`Operation`] is the record of how far that has come. The daemon
//! stores it after every change and before it acts on it (DMN-42), so a daemon that starts
//! again reads the record, calls [`Operation::after_restart`] and carries on.
//!
//! ```text
//!   Running ──── every step done ──────────────▶ Succeeded
//!      │
//!      └─ a step failed, or its secret is lost ─▶ Undoing ──▶ Failed
//! ```

use std::fmt;
use std::time::{Duration, SystemTime};

/// How long a finished operation is kept (DMN-44).
pub const KEPT_FOR: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// The one thing an operation changes. Only one operation at a time may change it (DMN-41).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Subject {
    pub kind: SubjectKind,
    pub name: String,
}

/// The kinds of thing an operation can change. Each capability adds its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SubjectKind {
    /// Something that exists only in simulation mode, to try operations on.
    Pretend,
    Account,
    Runner,
}

impl SubjectKind {
    const ALL: [Self; 3] = [Self::Pretend, Self::Account, Self::Runner];

    /// Its name in the store. It never changes.
    pub fn name(self) -> &'static str {
        match self {
            Self::Pretend => "pretend",
            Self::Account => "account",
            Self::Runner => "runner",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }
}

impl fmt::Display for Subject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.kind.name(), self.name)
    }
}

/// Who asked for an operation (DMN-23).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestedBy {
    pub uid: u32,
    pub name: String,
}

/// Why something failed, as a program tells it apart (DMN-33). `proto/` has the same list for
/// clients.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// A step could not do its work.
    StepFailed,
    /// A step ended in a way that does not say whether it did its work. Undoing it is not
    /// always possible.
    OutcomeUnknown,
    /// The operation needed a secret, and the daemon that held it stopped (DMN-43).
    SecretLost,
    /// This daemon does not know the operation, so it can neither finish nor undo it.
    UnknownOperation,
    /// It waited for as long as it was allowed to.
    TimedOut,
    /// While it waited, somebody asked for something that cannot wait.
    Replaced,
    /// The runner began a job, and the operation may not cancel one.
    RunnerBusy,
    /// The storage root was not there, or went while a step needed it.
    StorageUnavailable,
    /// The daemon itself is wrong or broken.
    Internal,
}

impl Reason {
    const ALL: [Self; 9] = [
        Self::StepFailed,
        Self::OutcomeUnknown,
        Self::SecretLost,
        Self::UnknownOperation,
        Self::TimedOut,
        Self::Replaced,
        Self::RunnerBusy,
        Self::StorageUnavailable,
        Self::Internal,
    ];

    /// Its name in the store. It never changes.
    pub fn name(self) -> &'static str {
        match self {
            Self::StepFailed => "step-failed",
            Self::OutcomeUnknown => "outcome-unknown",
            Self::SecretLost => "secret-lost",
            Self::UnknownOperation => "unknown-operation",
            Self::TimedOut => "timed-out",
            Self::Replaced => "replaced",
            Self::RunnerBusy => "runner-busy",
            Self::StorageUnavailable => "storage-unavailable",
            Self::Internal => "internal",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|reason| reason.name() == name)
    }
}

/// Why an operation failed. With the operation's `what` it reads
/// "Could not {what}, because {why}. {next}"
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub reason: Reason,
    /// Completes "because …".
    pub why: String,
    /// One or more whole sentences that say what to do now.
    pub next: String,
}

/// A step as it is planned, before anything has happened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepPlan {
    /// What the code calls it. It is stored, so it never changes.
    pub name: &'static str,
    /// What a person reads, such as "Unpack the runner".
    pub title: String,
    pub needs_secret: bool,
    /// Whether there is something to undo when the operation fails.
    pub can_undo: bool,
    /// Whether there is no way back once it is done. If a later step fails, this one and the
    /// ones before it stay done.
    pub settles: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub name: String,
    pub title: String,
    pub needs_secret: bool,
    pub can_undo: bool,
    pub settles: bool,
    pub state: StepState,
    pub started_at: Option<SystemTime>,
    /// When it was done, failed or was undone, whichever was last.
    pub ended_at: Option<SystemTime>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepState {
    Pending,
    /// In progress. After a crash it may or may not have taken effect.
    Running,
    Done,
    Failed,
    Undoing,
    Undone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperationState {
    Running,
    Undoing,
    Succeeded,
    Failed,
}

impl OperationState {
    pub fn is_finished(self) -> bool {
        matches!(self, Self::Succeeded | Self::Failed)
    }
}

/// What a new operation is. It has not started.
#[derive(Clone, Debug)]
pub struct Plan {
    /// Which code carries it out. It is stored, so it never changes.
    pub kind: &'static str,
    /// What that code needs to know to carry it out after a restart. Never a secret.
    pub request: String,
    /// Completes "Could not …".
    pub what: String,
    pub subject: Subject,
    pub steps: Vec<StepPlan>,
}

/// The record of an operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Operation {
    pub id: u64,
    pub kind: String,
    pub request: String,
    pub what: String,
    pub subject: Subject,
    pub requested_by: RequestedBy,
    pub state: OperationState,
    pub steps: Vec<Step>,
    /// Set as soon as the operation cannot succeed any more.
    pub failure: Option<Failure>,
    /// The name of the step that failed.
    pub failed_step: Option<String>,
    pub started_at: SystemTime,
    pub finished_at: Option<SystemTime>,
}

/// What to do now. The record already says that it has started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// Run the step at this position.
    Run(usize),
    /// Undo the step at this position.
    Undo(usize),
    Finished,
}

impl Operation {
    /// Starts an operation: its first step is in progress.
    pub fn start(id: u64, plan: Plan, requested_by: RequestedBy, now: SystemTime) -> Self {
        let steps = plan.steps.into_iter().map(|step| Step {
            name: step.name.to_owned(),
            title: step.title,
            needs_secret: step.needs_secret,
            can_undo: step.can_undo,
            settles: step.settles,
            state: StepState::Pending,
            started_at: None,
            ended_at: None,
        });
        let mut operation = Self {
            id,
            kind: plan.kind.to_owned(),
            request: plan.request,
            what: plan.what,
            subject: plan.subject,
            requested_by,
            state: OperationState::Running,
            steps: steps.collect(),
            failure: None,
            failed_step: None,
            started_at: now,
            finished_at: None,
        };
        operation.run_from(0, now);
        operation
    }

    /// What to do now, read from the record alone.
    pub fn next(&self) -> Next {
        let at = |state| self.steps.iter().position(|step| step.state == state);
        let next = match self.state {
            OperationState::Running => at(StepState::Running).map(Next::Run),
            OperationState::Undoing => at(StepState::Undoing).map(Next::Undo),
            OperationState::Succeeded | OperationState::Failed => None,
        };
        next.unwrap_or(Next::Finished)
    }

    /// Whether the step in progress or one after it needs the operation's secret.
    pub fn still_needs_secret(&self) -> bool {
        match self.next() {
            Next::Run(index) => self.steps[index..].iter().any(|step| step.needs_secret),
            Next::Undo(_) | Next::Finished => false,
        }
    }

    /// The step in progress did its work. The next one starts, or the operation succeeded.
    pub fn step_done(&mut self, now: SystemTime) {
        if let Next::Run(index) = self.next() {
            self.end_step(index, StepState::Done, now);
            self.run_from(index + 1, now);
        }
    }

    /// The step in progress failed. What ran is undone, the failed step first, because it may
    /// have done part of its work.
    pub fn step_failed(&mut self, failure: Failure, now: SystemTime) {
        if let Next::Run(index) = self.next() {
            self.failed_step = Some(self.steps[index].name.clone());
            self.give_up(index, failure, now);
        }
    }

    /// The step being undone is undone. The one before it is next, or the operation is over.
    pub fn step_undone(&mut self, now: SystemTime) {
        if let Next::Undo(index) = self.next() {
            self.end_step(index, StepState::Undone, now);
            self.undo_before(index, now);
        }
    }

    /// The step being undone could not be. The operation ends here: the steps before it may
    /// hold up what is still there, so they stay.
    pub fn undo_failed(&mut self, why: &str, now: SystemTime) {
        if let Next::Undo(index) = self.next() {
            self.end_step(index, StepState::Failed, now);
            if let Some(failure) = &mut self.failure {
                let title = &self.steps[index].title;
                failure.why = format!("{}; undoing \"{title}\" failed too: {why}", failure.why);
            }
            self.finish(OperationState::Failed, now);
        }
    }

    /// The daemon that was carrying this out is gone, and its memory with it. An operation
    /// that still needed its secret cannot go on (DMN-43). Any other carries on with the step
    /// that was in progress, which is why every step looks before it acts (RUN-44).
    pub fn after_restart(&mut self, now: SystemTime) {
        if let Next::Run(index) = self.next()
            && self.still_needs_secret()
        {
            let failure = Failure {
                reason: Reason::SecretLost,
                why: "Fartlek's daemon stopped before it was done, and the token it needed \
                      was held only in the daemon's memory"
                    .to_owned(),
                next: "Run the command again.".to_owned(),
            };
            self.give_up(index, failure, now);
        }
    }

    /// Ends an operation that this daemon does not know, wherever it is.
    pub fn abandon(&mut self, now: SystemTime) {
        match self.next() {
            Next::Run(index) | Next::Undo(index) => {
                self.end_step(index, StepState::Failed, now);
            }
            Next::Finished => return,
        }
        self.failure = Some(Failure {
            reason: Reason::UnknownOperation,
            why: format!(
                "it was started by a daemon that knew how to carry it out, and this one does \
                 not know \"{}\"",
                self.kind
            ),
            next: "What it had done so far was left as it is. Install the newest version of \
                   Fartlek, then run the command again."
                .to_owned(),
        });
        self.finish(OperationState::Failed, now);
    }

    fn give_up(&mut self, index: usize, failure: Failure, now: SystemTime) {
        self.end_step(index, StepState::Failed, now);
        self.failure = Some(failure);
        self.state = OperationState::Undoing;
        self.undo_before(index + 1, now);
    }

    fn run_from(&mut self, index: usize, now: SystemTime) {
        match self.steps.get_mut(index) {
            Some(step) => {
                step.state = StepState::Running;
                step.started_at = Some(now);
            }
            None => self.finish(OperationState::Succeeded, now),
        }
    }

    fn undo_before(&mut self, end: usize, now: SystemTime) {
        let settled = |step: &Step| step.settles && step.state == StepState::Done;
        let steps = &mut self.steps[..end];
        let start = steps.iter().rposition(settled).map_or(0, |last| last + 1);
        match steps[start..].iter_mut().rfind(|step| step.can_undo) {
            Some(step) => step.state = StepState::Undoing,
            None => self.finish(OperationState::Failed, now),
        }
    }

    fn end_step(&mut self, index: usize, state: StepState, now: SystemTime) {
        self.steps[index].state = state;
        self.steps[index].ended_at = Some(now);
    }

    fn finish(&mut self, state: OperationState, now: SystemTime) {
        self.state = state;
        self.finished_at = Some(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: SystemTime = SystemTime::UNIX_EPOCH;

    fn operation(steps: Vec<StepPlan>) -> Operation {
        let plan = Plan {
            kind: "test",
            request: "{}".to_owned(),
            what: "change the thing".to_owned(),
            subject: Subject {
                kind: SubjectKind::Pretend,
                name: "thing".to_owned(),
            },
            steps,
        };
        let nick = RequestedBy {
            uid: 501,
            name: "nick".to_owned(),
        };
        Operation::start(1, plan, nick, NOW)
    }

    fn step(needs_secret: bool, can_undo: bool) -> StepPlan {
        StepPlan {
            name: "step",
            title: "Step".to_owned(),
            needs_secret,
            can_undo,
            settles: false,
        }
    }

    fn broken() -> Failure {
        Failure {
            reason: Reason::StepFailed,
            why: "it broke".to_owned(),
            next: "Fix it.".to_owned(),
        }
    }

    fn states(operation: &Operation) -> Vec<StepState> {
        operation.steps.iter().map(|step| step.state).collect()
    }

    /// Follows every way an operation can go from here, with a crash possible at each point,
    /// and counts the ways it can end.
    fn explore(operation: &Operation, crashes: u32, left: u32) -> u32 {
        assert!(left > 0, "it does not end: {operation:?}");
        let active = operation
            .steps
            .iter()
            .filter(|step| matches!(step.state, StepState::Running | StepState::Undoing))
            .count();
        assert_eq!(
            operation.finished_at.is_some(),
            operation.state.is_finished()
        );
        let after = |change: &dyn Fn(&mut Operation), crashes| {
            let mut changed = operation.clone();
            change(&mut changed);
            explore(&changed, crashes, left - 1)
        };
        let mut ends = 0;
        match operation.next() {
            Next::Finished => {
                // Nothing is left that only this operation could have ended.
                assert!(operation.state.is_finished(), "stuck: {operation:?}");
                assert_eq!(active, 0);
                let succeeded = operation.state == OperationState::Succeeded;
                let all_done = operation.steps.iter().all(|s| s.state == StepState::Done);
                assert_eq!(succeeded, all_done);
                assert_eq!(succeeded, operation.failure.is_none());
                return 1;
            }
            Next::Run(_) => {
                ends += after(&|o| o.step_done(NOW), crashes);
                ends += after(&|o| o.step_failed(broken(), NOW), crashes);
            }
            Next::Undo(_) => {
                ends += after(&|o| o.step_undone(NOW), crashes);
                ends += after(&|o| o.undo_failed("still broken", NOW), crashes);
            }
        }
        assert_eq!(active, 1, "one step at a time: {operation:?}");
        if crashes > 0 {
            ends += after(&|o| o.after_restart(NOW), crashes - 1);
        }
        ends += after(&|o| o.abandon(NOW), crashes);
        ends
    }

    #[test]
    fn dmn_42_an_operation_always_ends_wherever_the_daemon_dies() {
        let kinds = [(false, false), (false, true), (true, false), (true, true)];
        let kinds = kinds.map(|(needs_secret, can_undo)| step(needs_secret, can_undo));
        let mut ends = 0;
        for first in &kinds {
            for second in &kinds {
                for third in &kinds {
                    let steps = vec![first.clone(), second.clone(), third.clone()];
                    ends += explore(&operation(steps), 2, 12);
                }
            }
        }
        assert!(ends > 1_000, "only {ends} ways were tried");
        assert_eq!(explore(&operation(vec![]), 1, 1), 1, "no steps is done");
    }

    #[test]
    fn dmn_42_what_ran_is_undone_in_reverse() {
        use StepState::{Done, Failed, Pending, Undoing, Undone};
        let mut operation = operation(vec![
            step(false, true),
            step(false, false),
            step(false, true),
            step(false, true),
        ]);
        operation.step_done(NOW);
        operation.step_done(NOW);
        operation.step_failed(broken(), NOW);
        assert_eq!(states(&operation), [Done, Done, Undoing, Pending]);
        // A crash in the middle of undoing goes on undoing.
        operation.after_restart(NOW);
        assert_eq!(operation.next(), Next::Undo(2));
        operation.step_undone(NOW);
        assert_eq!(states(&operation), [Undoing, Done, Undone, Pending]);
        operation.undo_failed("the disk is full", NOW);
        assert_eq!(states(&operation), [Failed, Done, Undone, Pending]);
        assert_eq!(
            operation.failure.unwrap().why,
            "it broke; undoing \"Step\" failed too: the disk is full"
        );
    }

    #[test]
    fn dmn_42_nothing_before_a_step_that_settled_it_is_undone() {
        use StepState::{Done, Failed, Pending, Undoing, Undone};
        let settling = StepPlan {
            settles: true,
            ..step(false, true)
        };
        let steps = vec![step(false, true), settling, step(false, true)];
        let mut after = operation(steps.clone());
        after.step_done(NOW);
        after.step_done(NOW);
        after.step_failed(broken(), NOW);
        assert_eq!(states(&after), [Done, Done, Undoing]);
        after.step_undone(NOW);
        assert_eq!(states(&after), [Done, Done, Undone]);
        assert_eq!(after.state, OperationState::Failed);

        // One that failed has settled nothing.
        let mut during = operation(steps);
        during.step_done(NOW);
        during.step_failed(broken(), NOW);
        assert_eq!(states(&during), [Done, Undoing, Pending]);
        during.step_undone(NOW);
        during.undo_failed("it is stuck", NOW);
        assert_eq!(states(&during), [Failed, Undone, Pending]);
    }

    #[test]
    fn dmn_43_a_lost_secret_ends_the_operation_only_while_it_is_needed() {
        let steps = || vec![step(false, true), step(true, true), step(false, true)];

        let mut before = operation(steps());
        before.after_restart(NOW);
        assert_eq!(before.next(), Next::Undo(0));
        assert_eq!(before.failure.unwrap().reason, Reason::SecretLost);
        assert_eq!(before.failed_step, None);

        let mut during = operation(steps());
        during.step_done(NOW);
        during.after_restart(NOW);
        assert_eq!(during.next(), Next::Undo(1));

        let mut after = operation(steps());
        after.step_done(NOW);
        after.step_done(NOW);
        after.after_restart(NOW);
        assert_eq!(after.next(), Next::Run(2));
        assert_eq!(after.failure, None);
    }

    #[test]
    fn names_in_the_store_can_be_read_back() {
        for reason in Reason::ALL {
            assert_eq!(Reason::from_name(reason.name()), Some(reason));
        }
        for kind in SubjectKind::ALL {
            assert_eq!(SubjectKind::from_name(kind.name()), Some(kind));
        }
    }
}
