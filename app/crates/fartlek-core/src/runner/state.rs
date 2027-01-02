//! The states of a runner, and the way out of each (RUN-5).

use super::RunnerName;

/// What a runner is doing. It is in exactly one of these.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// Its package is being fetched or unpacked.
    Installing,
    /// It is being registered with GitHub.
    Registering,
    /// Registered, and meant to be stopped.
    Stopped,
    /// Its service is starting and has not yet reported that it is listening.
    Starting,
    /// Listening for jobs.
    Idle,
    /// Running this job. The name comes from whoever wrote the workflow. `None` if part of what the
    /// runner printed was missed, so that nobody knows whether it runs one (RUN-99).
    Busy { job: Option<String> },
    /// The same, and it will stop when it runs none.
    Draining { job: Option<String> },
    /// Meant to be running, but something outside the runner prevents it. This is never an
    /// error: it starts by itself as soon as the reason clears (RUN-6).
    Blocked(Blocked),
    /// An operation on it failed, or its service keeps dying.
    Failed {
        reason: Failed,
        /// Completes "because …".
        why: String,
    },
    /// Being removed.
    Removing,
}

/// What prevents a runner from running.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blocked {
    StorageUnavailable,
    AccountMissing,
    SessionRequired,
    /// A Linux runner gets no registration for its next machine (LNX-35).
    RegistrationUnavailable,
    /// There is no room for the disk of a Linux runner's next machine (LNX-26).
    NoSpace,
    /// There is no image for a Linux runner's next machine.
    ImageMissing,
    /// The jobs of other Linux runners use the memory that there is for them (LNX-8).
    NoMemory,
    /// macOS has no translator for the programs of a runner for x64 (LNX-64).
    NoTranslator,
}

/// What failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failed {
    /// Its package could not be fetched or unpacked.
    InstallationFailed,
    /// GitHub did not register it (RUN-23).
    RegistrationRefused,
    /// The daemon died while it was being registered, so GitHub may or may not have
    /// registered it (RUN-27).
    RegistrationInterrupted,
    /// Its local registration is gone, or GitHub does not accept it any more (RUN-42).
    RegistrationLost,
    /// It died too often, and the daemon stopped it (RUN-35).
    KeepsDying,
}

/// What the model of the lifecycle calls a runner's record: `rec` in
/// `specs/runners/lifecycle.tla`. The model leaves out jobs and storage, so several states
/// are one there. Its `absent` is a runner without a record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rec {
    Adding,
    Failed,
    Stopped,
    Running,
    Removing,
}

/// What stands in the way of doing something to a runner that is busy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Work {
    /// Completes "because …".
    pub why: String,
    /// When that is over, to complete "Stop it …".
    pub over: &'static str,
    /// What `--now` does with it, to complete "To …".
    pub end: &'static str,
}

/// How a person gets a runner out of its state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WayOut {
    /// Whole sentences for a person. They name the command.
    pub advice: String,
    /// The command alone.
    pub command: String,
}

/// What a person is told first about a runner that nobody knows enough about (RUN-99).
const MISSED: &str = "Part of what it printed was missed, so it may be running a job.";

impl Blocked {
    pub const ALL: [Self; 8] = [
        Self::StorageUnavailable,
        Self::AccountMissing,
        Self::SessionRequired,
        Self::RegistrationUnavailable,
        Self::NoSpace,
        Self::ImageMissing,
        Self::NoMemory,
        Self::NoTranslator,
    ];

    /// Whether its service goes on meanwhile and tries again by itself, as that of a Linux runner
    /// without a machine does.
    pub fn goes_on(self) -> bool {
        match self {
            Self::StorageUnavailable | Self::AccountMissing | Self::SessionRequired => false,
            Self::RegistrationUnavailable
            | Self::NoSpace
            | Self::ImageMissing
            | Self::NoMemory
            | Self::NoTranslator => true,
        }
    }

    /// Its name for programs and in the store. It never changes.
    pub fn name(self) -> &'static str {
        match self {
            Self::StorageUnavailable => "storage-unavailable",
            Self::AccountMissing => "account-missing",
            Self::SessionRequired => "session-required",
            Self::RegistrationUnavailable => "registration-unavailable",
            Self::NoSpace => "no-space",
            Self::ImageMissing => "image-missing",
            Self::NoMemory => "no-memory",
            Self::NoTranslator => "no-translator",
        }
    }

    /// Completes "because …".
    pub fn why(self) -> &'static str {
        match self {
            Self::StorageUnavailable => "the storage its files are on is not available",
            Self::AccountMissing => "the user it runs as does not exist on this machine",
            Self::SessionRequired => "the user it runs as is not signed in to this machine",
            Self::RegistrationUnavailable => "GitHub does not register a machine for it",
            Self::NoSpace => "there is no room for the disk of a Linux machine",
            Self::ImageMissing => "there is no image for its Linux machine to start from",
            Self::NoMemory => {
                "the jobs of other Linux runners use the memory that there is for them"
            }
            Self::NoTranslator => "this Mac has no translator for programs that are for Intel",
        }
    }

    /// How it starts again.
    fn clears(self) -> &'static str {
        match self {
            Self::StorageUnavailable => "It starts by itself when that storage is back.",
            Self::AccountMissing => "It starts by itself when that user exists again.",
            Self::SessionRequired => {
                "It starts by itself when you sign in at the desktop as that user. You can switch to \
                 another user after that."
            }
            Self::RegistrationUnavailable => {
                "It starts by itself when GitHub registers one. It asks again at least every 5 \
                 minutes."
            }
            Self::NoSpace => {
                "It starts by itself when there is. It looks again at least every 5 minutes. Make \
                 room on that volume, or give the runner a smaller disk."
            }
            Self::ImageMissing => {
                "It starts by itself when the daemon has fetched one, which it tries again and again."
            }
            Self::NoMemory => {
                "It starts by itself when enough of those jobs have ended. Its own jobs wait on GitHub \
                 until then."
            }
            Self::NoTranslator => {
                "It starts by itself when there is one. To get it, run `softwareupdate \
                 --install-rosetta`, or update to macOS 27 or later, which always has it."
            }
        }
    }
}

impl Failed {
    pub const ALL: [Self; 5] = [
        Self::InstallationFailed,
        Self::RegistrationRefused,
        Self::RegistrationInterrupted,
        Self::RegistrationLost,
        Self::KeepsDying,
    ];

    /// Its name for programs and in the store. It never changes.
    pub fn name(self) -> &'static str {
        match self {
            Self::InstallationFailed => "installation-failed",
            Self::RegistrationRefused => "registration-refused",
            Self::RegistrationInterrupted => "registration-interrupted",
            Self::RegistrationLost => "registration-lost",
            Self::KeepsDying => "keeps-dying",
        }
    }
}

impl Rec {
    /// Its name in the model.
    pub fn name(self) -> &'static str {
        match self {
            Self::Adding => "adding",
            Self::Failed => "failed",
            Self::Stopped => "stopped",
            Self::Running => "running",
            Self::Removing => "removing",
        }
    }
}

impl State {
    /// What [`name`](Self::name) can say, in the order of a runner's life.
    pub const NAMES: [&'static str; 10] = [
        "installing",
        "registering",
        "stopped",
        "starting",
        "idle",
        "busy",
        "draining",
        "blocked",
        "failed",
        "removing",
    ];

    /// Puts a state together from what [`name`](Self::name), [`reason`](Self::reason),
    /// [`job`](Self::job) and [`why`](Self::why) say about it. `None` if there is no such
    /// state.
    pub fn from_parts(
        name: &str,
        reason: Option<&str>,
        job: Option<String>,
        why: Option<String>,
    ) -> Option<Self> {
        let blocked = |blocked: &Blocked| Some(blocked.name()) == reason;
        let failed = |failed: &Failed| Some(failed.name()) == reason;
        Some(match name {
            "installing" => Self::Installing,
            "registering" => Self::Registering,
            "stopped" => Self::Stopped,
            "starting" => Self::Starting,
            "idle" => Self::Idle,
            "busy" => Self::Busy { job },
            "draining" => Self::Draining { job },
            "blocked" => Self::Blocked(Blocked::ALL.into_iter().find(blocked)?),
            "failed" => Self::Failed {
                reason: Failed::ALL.into_iter().find(failed)?,
                why: why?,
            },
            "removing" => Self::Removing,
            _ => return None,
        })
    }

    /// Its name in the spec, for programs and in the store. It never changes.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Installing => "installing",
            Self::Registering => "registering",
            Self::Stopped => "stopped",
            Self::Starting => "starting",
            Self::Idle => "idle",
            Self::Busy { .. } => "busy",
            Self::Draining { .. } => "draining",
            Self::Blocked(_) => "blocked",
            Self::Failed { .. } => "failed",
            Self::Removing => "removing",
        }
    }

    /// The name of the reason why it is blocked or failed.
    pub fn reason(&self) -> Option<&'static str> {
        match self {
            Self::Blocked(blocked) => Some(blocked.name()),
            Self::Failed { reason, .. } => Some(reason.name()),
            _ => None,
        }
    }

    /// Why it is blocked or failed. Completes "because …".
    pub fn why(&self) -> Option<&str> {
        match self {
            Self::Blocked(blocked) => Some(blocked.why()),
            Self::Failed { why, .. } => Some(why),
            _ => None,
        }
    }

    /// The job that it runs. `None` also if nobody knows whether it runs one: see
    /// [`work`](Self::work).
    pub fn job(&self) -> Option<&str> {
        match self {
            Self::Busy { job } | Self::Draining { job } => job.as_deref(),
            _ => None,
        }
    }

    /// Whether it is taken to run a job, because it does or because it may (RUN-99).
    pub fn is_busy(&self) -> bool {
        matches!(self, Self::Busy { .. } | Self::Draining { .. })
    }

    /// Whether nobody knows if it runs a job (RUN-99).
    pub fn is_unsure(&self) -> bool {
        self.is_busy() && self.job().is_none()
    }

    /// What it is taken to be in the middle of, if anything.
    pub fn work(&self) -> Option<Work> {
        self.is_busy().then(|| match self.job() {
            Some(job) => Work {
                why: format!("it is running the job `{job}`"),
                over: "after this job",
                end: "cancel the job",
            },
            None => Work {
                why: "part of what it printed was missed, so it may be running a job".to_owned(),
                over: "once it says that it runs no job",
                end: "end whatever it is doing",
            },
        })
    }

    /// Where the model has it. A runner whose service is starting or that is blocked is meant
    /// to be running, which is what `running` means there.
    pub fn rec(&self) -> Rec {
        match self {
            Self::Installing | Self::Registering => Rec::Adding,
            Self::Stopped => Rec::Stopped,
            Self::Starting
            | Self::Idle
            | Self::Busy { .. }
            | Self::Draining { .. }
            | Self::Blocked(_) => Rec::Running,
            Self::Failed { .. } => Rec::Failed,
            Self::Removing => Rec::Removing,
        }
    }

    /// The one command that leads out of this state (RUN-5). This is the only place that says
    /// which.
    pub fn way_out(&self, name: &RunnerName) -> WayOut {
        let (before, to, command, flags) = match self {
            Self::Installing | Self::Registering => (
                "It is being added, which ends by itself.".to_owned(),
                "remove it after that",
                "rm",
                "",
            ),
            Self::Stopped => (String::new(), "start it", "start", ""),
            Self::Starting | Self::Idle => (String::new(), "stop it", "stop", ""),
            Self::Busy { job: Some(_) } => (String::new(), "stop it after this job", "stop", ""),
            Self::Busy { job: None } => (
                format!(
                    "{MISSED} `fartlek stop {name} --now` stops it at once, and ends whatever it \
                     is doing."
                ),
                "stop it once it says that it runs no job",
                "stop",
                "",
            ),
            Self::Draining { job: None } => (
                format!("{MISSED} It stops once it says that it runs none."),
                "end whatever it is doing and stop it at once",
                "stop",
                " --now",
            ),
            Self::Draining { .. } => (
                "It stops when its job ends.".to_owned(),
                "cancel the job and stop it at once",
                "stop",
                " --now",
            ),
            Self::Blocked(blocked) => (
                blocked.clears().to_owned(),
                "stop it from waiting",
                "stop",
                "",
            ),
            Self::Failed { reason, .. } => match reason {
                Failed::InstallationFailed => (String::new(), "install it again", "repair", ""),
                Failed::RegistrationRefused
                | Failed::RegistrationInterrupted
                | Failed::RegistrationLost => (String::new(), "register it again", "repair", ""),
                Failed::KeepsDying => (
                    format!("Its log, `fartlek logs {name}`, may say what is wrong."),
                    "start it again",
                    "start",
                    "",
                ),
            },
            Self::Removing => (
                "It is being removed, which ends by itself.".to_owned(),
                "finish that if it was interrupted",
                "rm",
                "",
            ),
        };
        let command = format!("fartlek {command} {name}{flags}");
        let advice = format!("{before} To {to}, run `{command}`.");
        WayOut {
            advice: advice.trim_start().to_owned(),
            command,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every state, with every reason it can have.
    fn all() -> Vec<State> {
        let job = || Some("build / test".to_owned());
        let mut all = vec![
            State::Installing,
            State::Registering,
            State::Stopped,
            State::Starting,
            State::Idle,
            State::Busy { job: job() },
            State::Draining { job: job() },
            State::Busy { job: None },
            State::Draining { job: None },
            State::Removing,
        ];
        all.extend(Blocked::ALL.map(State::Blocked));
        all.extend(Failed::ALL.map(|reason| State::Failed {
            reason,
            why: "it broke".to_owned(),
        }));
        all
    }

    /// What `specs/` has in a list of quoted names, such as `{"a", "b"}`.
    fn quoted(text: &str) -> Vec<&str> {
        text.split('"').skip(1).step_by(2).collect()
    }

    #[test]
    fn run_5_every_state_has_one_command_that_leads_out_of_it() {
        let name = RunnerName::parse("web").unwrap();
        for state in all() {
            let expected = match (state.name(), state.reason()) {
                ("installing" | "registering" | "removing", _) => "fartlek rm web",
                ("stopped", _) => "fartlek start web",
                ("starting" | "idle" | "busy" | "blocked", _) => "fartlek stop web",
                ("draining", _) => "fartlek stop web --now",
                ("failed", Some("keeps-dying")) => "fartlek start web",
                ("failed", _) => "fartlek repair web",
                other => panic!("no way out of {other:?}"),
            };
            let WayOut { advice, command } = state.way_out(&name);
            assert_eq!(command, expected, "{state:?}");
            assert!(advice.contains(&format!("run `{command}`.")), "{advice}");
        }
    }

    #[test]
    fn run_5_each_command_is_in_the_cli_spec() {
        let spec = include_str!("../../../../../specs/cli/spec.md");
        let name = RunnerName::parse("web").unwrap();
        for state in all() {
            let command = state.way_out(&name).command;
            let command = command.split(" web").next().unwrap();
            assert!(spec.contains(&format!("| `{command} <name")), "{command}");
        }
    }

    #[test]
    fn run_5_the_states_are_the_ones_in_the_spec() {
        let spec = include_str!("../../../../../specs/runners/spec.md");
        let table = spec.split("\n## ").find(|part| part.starts_with("States"));
        let rows = table.unwrap().lines().filter_map(|line| {
            let (name, _) = line.strip_prefix("| `")?.split_once('`')?;
            Some(name)
        });
        let mut in_spec: Vec<_> = rows.collect();
        let mut here: Vec<_> = all().iter().map(State::name).collect();
        in_spec.sort_unstable();
        here.sort_unstable();
        here.dedup();
        assert_eq!(here, in_spec);
        let mut names = State::NAMES;
        names.sort_unstable();
        assert_eq!(here, names);
    }

    #[test]
    fn run_5_the_reasons_of_a_failure_are_the_ones_in_the_spec() {
        let spec = include_str!("../../../../../specs/runners/spec.md");
        let (_, list) = spec
            .split_once("A failed runner's reason is one of ")
            .unwrap();
        let (list, _) = list.split_once('.').unwrap();
        let in_spec: Vec<_> = list.split('`').skip(1).step_by(2).collect();
        assert_eq!(in_spec, Failed::ALL.map(Failed::name));
    }

    #[test]
    fn run_5_every_state_has_its_place_in_the_model() {
        let model = include_str!("../../../../../specs/runners/lifecycle.tla");
        let states = model.lines().find(|line| line.starts_with("RecStates =="));
        let mut in_model = quoted(states.unwrap());
        in_model.retain(|name| *name != "absent");
        in_model.sort_unstable();
        let mut here: Vec<_> = all().iter().map(|state| state.rec().name()).collect();
        here.sort_unstable();
        here.dedup();
        assert_eq!(here, in_model);
    }

    #[test]
    fn run_6_a_blocked_runner_waits_and_is_not_an_error() {
        let name = RunnerName::parse("web").unwrap();
        for blocked in Blocked::ALL {
            let state = State::Blocked(blocked);
            assert_eq!(state.rec(), Rec::Running, "it is meant to be running");
            let advice = state.way_out(&name).advice;
            assert!(advice.starts_with("It starts by itself when "), "{advice}");
        }
    }

    #[test]
    fn names_in_the_store_can_be_read_back() {
        for state in all() {
            let text = |text: Option<&str>| text.map(str::to_owned);
            let (job, why) = (text(state.job()), text(state.why()));
            let again = State::from_parts(state.name(), state.reason(), job, why);
            assert_eq!(again, Some(state));
        }
        for wrong in ["blocked", "failed", "asleep"] {
            assert_eq!(State::from_parts(wrong, None, None, None), None);
        }
    }
}
