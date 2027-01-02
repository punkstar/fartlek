//! A runner, as a row of the dashboard shows it.

use std::time::{Duration, SystemTime};

use fartlek_api::runners::v1::target::Kind;
use fartlek_api::runners::v1::{BlockedReason, FailedReason, Runner, RunnerState};
use ratatui::style::Style;

use crate::theme;

/// What stands where there is nothing to say.
pub const NOTHING: &str = "—";

pub struct Row {
    pub name: String,
    /// The name that it was made from together with others. Empty if it was made alone.
    pub pool: String,
    pub target: String,
    pub account: String,
    /// Whether it has the account's desktop.
    pub gui: bool,
    pub state: RunnerState,
    /// The job it runs, or why it does not run. Empty if there is nothing to say.
    pub job: String,
    pub since: Option<SystemTime>,
    /// Since when nobody has known whether it runs a job, because part of what it printed was missed
    /// (RUN-99).
    pub missed: Option<SystemTime>,
}

/// How lists show an account, and that a runner has its desktop (GUI-9).
pub fn account_and_desktop(account: &str, gui: bool) -> String {
    match gui {
        true => format!("{account} (gui)"),
        false => account.to_owned(),
    }
}

impl Row {
    pub fn account_shown(&self) -> String {
        account_and_desktop(&self.account, self.gui)
    }

    pub fn new(runner: &Runner) -> Self {
        let identity = runner.identity.clone().unwrap_or_default();
        let status = runner.status.clone().unwrap_or_default();
        let state = status.state();
        let job = match state {
            RunnerState::Blocked => blocked(status.blocked_reason()).to_owned(),
            RunnerState::Failed => failed(status.failed_reason()).to_owned(),
            _ => status.job,
        };
        let (since, missed) = (status.since, status.unsure_since);
        Self {
            name: identity.name,
            pool: identity.pool,
            // As `fartlek ls` has it.
            target: match identity.target.and_then(|target| target.kind) {
                Some(Kind::Repository(repository)) => repository,
                Some(Kind::Organisation(organisation)) => format!("{organisation} (org)"),
                None => "unknown".to_owned(),
            },
            account: identity.account,
            gui: identity.gui,
            state,
            job,
            since: since.and_then(|since| SystemTime::try_from(since).ok()),
            missed: missed.and_then(|missed| SystemTime::try_from(missed).ok()),
        }
    }

    /// The state's name in the specs.
    pub fn word(&self) -> String {
        let name = self.state.as_str_name();
        match name.strip_prefix("RUNNER_STATE_") {
            Some("UNSPECIFIED") | None => "unknown".to_owned(),
            Some(name) => name.to_lowercase(),
        }
    }

    /// The state's symbol and colour (TUI-10).
    pub fn look(&self, now: SystemTime) -> (&'static str, Style) {
        match self.state {
            RunnerState::Idle => (theme::GOOD_SYMBOL, theme::GOOD),
            RunnerState::Busy => ("◆", theme::WORKING),
            RunnerState::Starting
            | RunnerState::Installing
            | RunnerState::Registering
            | RunnerState::Draining
            | RunnerState::Removing => (theme::spinner(now), theme::WORKING),
            RunnerState::Stopped => ("○", theme::QUIET),
            RunnerState::Blocked => (theme::NEEDS_SOMEONE_SYMBOL, theme::NEEDS_SOMEONE),
            RunnerState::Failed => (theme::BROKEN_SYMBOL, theme::BROKEN),
            // Only a newer daemon knows it.
            RunnerState::Unspecified => ("?", Style::new()),
        }
    }

    /// Whether its symbol moves (TUI-12).
    pub fn is_in_progress(&self) -> bool {
        matches!(
            self.state,
            RunnerState::Starting
                | RunnerState::Installing
                | RunnerState::Registering
                | RunnerState::Draining
                | RunnerState::Removing
        )
    }

    /// Whether it runs a job, or may run one (RUN-99).
    pub fn has_a_job(&self) -> bool {
        matches!(self.state, RunnerState::Busy | RunnerState::Draining)
    }

    /// Whether nobody knows if it runs a job (RUN-99).
    pub fn is_unsure(&self) -> bool {
        self.has_a_job() && self.job.is_empty()
    }

    /// Whether it waits for a person to do something.
    pub fn needs_someone(&self) -> bool {
        matches!(self.state, RunnerState::Blocked | RunnerState::Failed)
    }

    /// Whether it runs a job, and which, as a sentence.
    pub fn what_it_runs(&self) -> String {
        let Self { name, job, .. } = self;
        if self.is_unsure() {
            return match self.is_in_progress() {
                true => format!(
                    "{name} stops once it says that it runs no job. Part of what it printed was missed, so it \
                     may be running one."
                ),
                false => format!(
                    "{name} may be running a job, because part of what it printed was missed."
                ),
            };
        }
        match (self.has_a_job(), self.is_in_progress()) {
            (true, true) => format!("{name} stops when its job {job} has ended."),
            (true, false) => format!("{name} runs the job {job}."),
            (false, _) => format!("{name} runs no job."),
        }
    }

    /// How long it has been in its state.
    pub fn in_state_for(&self, now: SystemTime) -> Option<Duration> {
        // A clock that was put back is no reason to say nothing.
        Some(now.duration_since(self.since?).unwrap_or_default())
    }
}

fn blocked(reason: BlockedReason) -> &'static str {
    match reason {
        BlockedReason::StorageUnavailable => "needs its storage back",
        BlockedReason::AccountMissing => "needs its user, who is gone",
        BlockedReason::SessionRequired => "needs a desktop session",
        BlockedReason::RegistrationUnavailable => "cannot register a machine",
        BlockedReason::NoSpace => "needs more free space",
        BlockedReason::ImageMissing => "waits for the Linux image",
        BlockedReason::NoMemory => "waits for other Linux jobs",
        BlockedReason::NoTranslator => "waits for the Intel translator",
        BlockedReason::Unspecified => "",
    }
}

fn failed(reason: FailedReason) -> &'static str {
    match reason {
        FailedReason::InstallationFailed => "could not be installed",
        FailedReason::RegistrationRefused => "GitHub did not register it",
        FailedReason::RegistrationInterrupted => "registering was interrupted",
        FailedReason::RegistrationLost => "lost its registration",
        FailedReason::KeepsDying => "keeps dying",
        FailedReason::Unspecified => "",
    }
}
