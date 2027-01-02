//! What a runner is, and what may be said about one (RUN-1 to RUN-6).
//!
//! A [`Runner`] is the record the daemon keeps. Its parts differ in who may change them:
//!
//! - [`Identity`] and [`Mark`] never change (RUN-2, RUN-26). A record gives them out only to be
//!   read.
//! - [`Settings`] are what a person wants, and can change at any time (RUN-3).
//! - The rest is what the daemon found out: the [`State`], and how often the runner has been
//!   registered (RUN-68).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::{Duration, SystemTime};

use crate::account::AccountName;
use crate::name::{plain_name, text};
use crate::{Invalid, Target, duration_in_words};

mod adding;
mod deaths;
mod draining;
mod env_change;
mod environment;
mod gui;
mod heard;
mod linux;
pub mod log;
mod mark;
mod pool;
mod removing;
mod repairing;
mod state;

pub use adding::{default_name, default_pool_name, registration_inputs};
pub use deaths::Deaths;
pub use draining::{DRAIN_LIMIT, drain_limit, drain_timed_out};
pub use env_change::EnvChange;
pub use environment::{LISTED_IN, default_path, environment, service_environment};
pub use gui::{check_desktop, warn_of_one_desktop};
pub use heard::{Hearing, JOBS_KEPT_FOR, Job, JobEnded, JobResult, Lost, News, Output};
pub use linux::{Arch, GIB, Mac, Machine, MachineLimits, own_account, parse_size, size_in_words};
pub use mark::Mark;
pub use pool::{AT_ONCE, check_free, expand};
pub use removing::{Mode, Refused as RemovalRefused};
pub use repairing::Refused as RepairRefused;
pub use state::{Blocked, Failed, Rec, State, WayOut, Work};

/// Far more than a real one has. It keeps a request that makes no sense out of the store.
const LONGEST_GROUP: usize = 256;

/// What is said about the output of a runner of which a part was missed this long ago (RUN-99).
pub fn missed_in_words(ago: Duration) -> String {
    format!("part of it was missed, {} ago", duration_in_words(ago))
}

/// The beginnings of names that belong to GitHub's runner (RUN-4).
const RESERVED: [&str; 3] = ["ACTIONS_", "GITHUB_", "RUNNER_"];

/// A runner's name, here and on GitHub (RUN-1). It is safe as a file's name, in a service's
/// name and as a word in a shell.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RunnerName(String);

/// The name that several runners were made from.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PoolName(String);

/// The name of an organisation's runner group on GitHub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupName(String);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Label(String);

/// The name of an environment variable that a runner's jobs get.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct EnvName(String);

text!(RunnerName, PoolName, GroupName, Label, EnvName);

/// The name of the key keeper's service (LNX-30). It is beside the services of runners, so no runner
/// can have this name.
pub const KEEPER: &str = "linux-key-keeper";

impl RunnerName {
    pub fn parse(text: &str) -> Result<Self, Invalid> {
        if text == KEEPER {
            return Err(Invalid {
                field: "name",
                why: format!("`{KEEPER}` is the name of a service of Fartlek's own"),
                next: "Choose another name.".to_owned(),
            });
        }
        plain_name("name", "a runner's name", text).map(Self)
    }

    /// What to say when this machine already has a runner with this name, whatever its target
    /// (RUN-1).
    pub fn taken(&self) -> Invalid {
        Invalid {
            field: "name",
            why: format!("this machine already has a runner called `{self}`"),
            next: "Choose another name. `fartlek ls` shows the ones in use.".to_owned(),
        }
    }

    /// What to say when there is no runner with this name, and yet there is something where its
    /// directory would be (RUN-48).
    pub fn directory_taken(&self, dir: &Path) -> Invalid {
        Invalid {
            field: "name",
            why: format!("{dir:?} is there already, and belongs to no runner"),
            next: "Move or delete it first, then run the command again. There may be somebody's \
                   work in it, which would be deleted together with the runner."
                .to_owned(),
        }
    }
}

impl PoolName {
    pub fn parse(text: &str) -> Result<Self, Invalid> {
        plain_name("pool", "a pool's name", text).map(Self)
    }
}

impl GroupName {
    pub fn parse(text: &str) -> Result<Self, Invalid> {
        let usable = !text.is_empty()
            && text.len() <= LONGEST_GROUP
            && text.trim() == text
            && !text.contains(char::is_control);
        if usable {
            return Ok(Self(text.to_owned()));
        }
        Err(Invalid {
            field: "group",
            why: format!("{text:?} cannot be the name of a runner group"),
            next: "Write the group's name as GitHub shows it, or leave it out to use the \
                   organisation's default group."
                .to_owned(),
        })
    }

    /// Refuses a group for a target that can have none (RUN-2).
    pub fn check(&self, target: &Target) -> Result<(), Invalid> {
        match target {
            Target::Organisation(_) => Ok(()),
            Target::Repository(_) => Err(Invalid {
                field: "group",
                why: format!("{target} is a repository, and only organisations have runner groups"),
                next: "Leave the group out.".to_owned(),
            }),
        }
    }
}

impl Label {
    pub fn parse(text: &str) -> Result<Self, Invalid> {
        if Self::is_reserved(text) {
            return Err(Invalid {
                field: "labels",
                why: format!(
                    "labels that start with `fartlek-` are the ones Fartlek knows its own runners \
                     by, and {text:?} does"
                ),
                next: "Give it another label.".to_owned(),
            });
        }
        let unusable = |c: char| c == ',' || c.is_whitespace() || c.is_control();
        if !text.is_empty() && !text.contains(unusable) {
            return Ok(Self(text.to_owned()));
        }
        Err(Invalid {
            field: "labels",
            why: format!("{text:?} cannot be a label"),
            next: "Use labels without commas and spaces.".to_owned(),
        })
    }
}

impl EnvName {
    pub fn parse(text: &str) -> Result<Self, Invalid> {
        let invalid = |why, next: &str| Invalid {
            field: "env",
            why,
            next: next.to_owned(),
        };
        let usable = |c: char| c.is_ascii_alphanumeric() || c == '_';
        if text.is_empty() || !text.chars().all(usable) {
            return Err(invalid(
                format!("{text:?} cannot be the name of an environment variable"),
                "Use letters, digits and `_`.",
            ));
        }
        if let Some(reserved) = RESERVED.iter().find(|start| text.starts_with(**start)) {
            return Err(invalid(
                format!("names that start with `{reserved}` belong to GitHub's runner"),
                "Give the variable another name.",
            ));
        }
        Ok(Self(text.to_owned()))
    }
}

/// What makes a runner this one and not another. It never changes (RUN-2): there is no way to
/// change one, or to give a [`Runner`] another.
///
/// ```compile_fail,E0616
/// # use fartlek_core::runner::{Identity, Runner};
/// fn move_it(runner: &mut Runner, elsewhere: Identity) {
///     runner.identity = elsewhere;
/// }
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    name: RunnerName,
    target: Target,
    account: AccountName,
    group: Option<GroupName>,
    pool: Option<PoolName>,
    gui: bool,
    /// What its jobs are built for, if they run in Linux machines.
    linux: Option<Arch>,
}

impl Identity {
    /// Without a group, an organisation's runner is in the organisation's default one.
    pub fn new(
        name: RunnerName,
        target: Target,
        account: AccountName,
        group: Option<GroupName>,
        pool: Option<PoolName>,
    ) -> Result<Self, Invalid> {
        if let Some(group) = &group {
            group.check(&target)?;
        }
        Ok(Self {
            name,
            target,
            account,
            group,
            pool,
            gui: false,
            linux: None,
        })
    }

    /// One whose jobs run in Linux machines (LNX-1). Nobody chooses its account: it has one of its own,
    /// which comes and goes with it (LNX-2).
    pub fn new_linux(
        name: RunnerName,
        target: Target,
        group: Option<GroupName>,
        pool: Option<PoolName>,
    ) -> Result<Self, Invalid> {
        let account = linux::own_account(&name)?;
        Ok(Self {
            linux: Some(Arch::Arm64),
            ..Self::new(name, target, account, group, pool)?
        })
    }

    /// The same Linux runner, for jobs that are built for this (LNX-60).
    pub fn for_arch(self, arch: Arch) -> Result<Self, Invalid> {
        if self.linux.is_none() {
            return Err(Invalid {
                field: "arch",
                why: format!("`{}` is no Linux runner", self.name),
                next: "Leave it out, or make it a Linux runner.".to_owned(),
            });
        }
        Ok(Self {
            linux: Some(arch),
            ..self
        })
    }

    /// The same, with or without a desktop (GUI-1).
    pub fn with_gui(self, gui: bool) -> Self {
        Self { gui, ..self }
    }

    pub fn name(&self) -> &RunnerName {
        &self.name
    }

    pub fn target(&self) -> &Target {
        &self.target
    }

    pub fn account(&self) -> &AccountName {
        &self.account
    }

    pub fn group(&self) -> Option<&GroupName> {
        self.group.as_ref()
    }

    pub fn pool(&self) -> Option<&PoolName> {
        self.pool.as_ref()
    }

    /// Whether it works inside the desktop session of its account's user.
    pub fn gui(&self) -> bool {
        self.gui
    }

    /// Whether its jobs run in Linux machines.
    pub fn linux(&self) -> bool {
        self.linux.is_some()
    }

    /// What its jobs are built for. `None` if they do not run in Linux machines.
    pub fn arch(&self) -> Option<Arch> {
        self.linux
    }
}

/// Whether a person wants a runner to be running.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Run {
    Running,
    Stopped,
}

impl Run {
    const ALL: [Self; 2] = [Self::Running, Self::Stopped];

    /// Its name in the store and in `fartlek.toml`. It never changes.
    pub fn name(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Stopped => "stopped",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|run| run.name() == name)
    }
}

/// What a person wants of a runner. All of it can change at any time (RUN-3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// On top of the ones GitHub's runner adds by itself. Their order means nothing.
    pub labels: BTreeSet<Label>,
    /// Extra environment variables for its jobs. A change takes effect the next time the
    /// runner starts.
    pub env: BTreeMap<EnvName, String>,
    pub run: Run,
    /// What the machines of a Linux runner get. A change holds from the next machine on (LNX-3).
    pub machine: Machine,
}

impl Settings {
    /// Checks labels and variables as they were given. A label that is there twice counts
    /// once.
    pub fn new<'a>(
        labels: impl IntoIterator<Item = &'a str>,
        env: impl IntoIterator<Item = (&'a str, &'a str)>,
        run: Run,
    ) -> Result<Self, Invalid> {
        let labels = labels.into_iter().map(Label::parse);
        let env = env.into_iter().map(|(name, value)| {
            let name = EnvName::parse(name)?;
            // The value is not quoted: somebody may have put a password there.
            if value.contains('\0') {
                return Err(Invalid {
                    field: "env",
                    why: format!(
                        "the value of {name} holds a zero byte, which no environment \
                                  variable can"
                    ),
                    next: "Leave that byte out.".to_owned(),
                });
            }
            Ok((name, value.to_owned()))
        });
        Ok(Self {
            labels: labels.collect::<Result<_, _>>()?,
            env: env.collect::<Result<_, _>>()?,
            run,
            machine: Machine::default(),
        })
    }
}

/// The record of a runner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Runner {
    identity: Identity,
    mark: Mark,
    pub settings: Settings,
    state: State,
    since: SystemTime,
    /// How many times it has been registered with GitHub. A request to remove it says which
    /// registration it means by this number (RUN-68). It only grows.
    pub registrations: u32,
    /// Whether GitHub may have a registration that this runner made. That is so from the moment it
    /// begins to register until its removal begins with somebody saying that GitHub has none.
    pub on_github: bool,
    /// The id of the user that its directory was given to, which outlives the user (RUN-98). `None`
    /// if it never had a directory.
    pub uid: Option<u32>,
    /// How often the storage root had gone when its service was last made. If it has gone since, the
    /// process has lost what it had open (STO-24).
    pub storage_losses: u32,
    /// What was made of its output since it was last started.
    pub output: Output,
    /// Since when nobody has known whether it runs a job.
    unsure_since: Option<SystemTime>,
    /// What a Linux runner said about why it has no machine. It is not stored, because it says it
    /// for as long as that is so.
    waits_because: Option<String>,
}

impl Runner {
    /// A runner that has been in this state since then.
    pub fn new(
        identity: Identity,
        mark: Mark,
        settings: Settings,
        state: State,
        since: SystemTime,
        registrations: u32,
    ) -> Self {
        Self {
            identity,
            mark,
            settings,
            state,
            since: whole_milliseconds(since),
            registrations,
            on_github: registrations > 0,
            uid: None,
            storage_losses: 0,
            output: Output::default(),
            unsure_since: None,
            waits_because: None,
        }
    }

    pub fn identity(&self) -> &Identity {
        &self.identity
    }

    pub fn name(&self) -> &RunnerName {
        &self.identity.name
    }

    /// What its registrations on GitHub are known by.
    pub fn mark(&self) -> &Mark {
        &self.mark
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    /// When it entered its state.
    pub fn since(&self) -> SystemTime {
        self.since
    }

    /// Since when nobody has known whether it runs a job, because part of what it printed was missed
    /// (RUN-99). `None` if that is known.
    pub fn unsure_since(&self) -> Option<SystemTime> {
        self.unsure_since
    }

    /// The same, as the store kept it.
    pub fn with_unsure_since(self, unsure_since: Option<SystemTime>) -> Self {
        Self {
            unsure_since,
            ..self
        }
    }

    /// Puts it in a state. One that is in it already has been since it was before.
    pub fn enter(&mut self, state: State, now: SystemTime) {
        if self.state != state {
            self.state = state;
            self.since = whole_milliseconds(now);
            self.waits_because = None;
            if !self.state.is_unsure() {
                self.unsure_since = None;
            }
        }
    }

    /// Takes in whether the user of its account exists (ACC-13). Returns whether that changes
    /// its state.
    ///
    /// Without the user, a runner that is meant to be running is blocked. Once the user is
    /// back it starts by itself (RUN-6). One that an operation is working on, that has failed
    /// or that is meant to be stopped is left alone. So is one without its storage: its user is
    /// looked for when it is started, once that is back.
    pub fn notice_user(&mut self, exists: bool, now: SystemTime) -> bool {
        if self.state == State::Blocked(Blocked::StorageUnavailable) {
            return false;
        }
        let missing = State::Blocked(Blocked::AccountMissing);
        let runs = matches!(
            self.state,
            State::Starting | State::Idle | State::Busy { .. } | State::Blocked(_)
        );
        let state = match exists {
            true if self.state == missing => State::Starting,
            false if self.settings.run == Run::Running && runs => missing,
            _ => return false,
        };
        let changes = self.state != state;
        self.enter(state, now);
        changes
    }

    /// Whether it can be started and stopped: it is registered, and nothing else is being done to
    /// it. Otherwise says why not, to complete "because …".
    pub fn check_ready(&self) -> Result<(), String> {
        match &self.state {
            State::Installing | State::Registering => Err("it is still being added".to_owned()),
            State::Removing => Err("it is being removed".to_owned()),
            State::Failed { reason, why } if *reason != Failed::KeepsDying => {
                Err(format!("it has failed: {why}"))
            }
            _ => Ok(()),
        }
    }

    /// Takes in that its service has been started. One that was meant to be running already
    /// keeps its state, unless it was blocked.
    pub fn started(&mut self, now: SystemTime) {
        self.settings.run = Run::Running;
        if self.state.rec() != Rec::Running || matches!(self.state, State::Blocked(_)) {
            self.starts(now);
        }
    }

    fn starts(&mut self, now: SystemTime) {
        self.enter(State::Starting, now);
        self.output = Output::Nothing;
    }

    /// Whether its service is meant to have a process, so that what it prints says what it does
    /// (RUN-81).
    pub fn is_live(&self) -> bool {
        match self.state {
            State::Starting | State::Idle | State::Busy { .. } | State::Draining { .. } => true,
            State::Blocked(by) => by.goes_on(),
            _ => false,
        }
    }

    /// Why it is blocked or has failed, as well as that is known. Completes "because …".
    pub fn why(&self) -> Option<&str> {
        self.waits_because.as_deref().or(self.state.why())
    }

    /// Takes in why a Linux runner has no machine at the moment, or that it will have one again
    /// (LNX-35). Returns whether that is news. One that runs a job has a machine, whatever was said.
    pub fn waits(&mut self, waits: Option<(Blocked, String)>, now: SystemTime) -> bool {
        let was_waiting = matches!(self.state, State::Blocked(by) if by.goes_on());
        match waits {
            Some(_) if !self.is_live() || self.state.is_busy() => false,
            Some((by, why)) => {
                let state = State::Blocked(by);
                if self.state == state && self.waits_because.as_ref() == Some(&why) {
                    return false;
                }
                self.enter(state, now);
                self.waits_because = Some(why);
                true
            }
            None if was_waiting => {
                self.starts(now);
                true
            }
            None => false,
        }
    }

    /// Takes in what it says: that it runs this job, or that it is ready for one, and since when
    /// (RUN-81). Whatever else it is, its output does not change that. `draining` is whether it is
    /// to stop when it runs none, which goes for a job that came just now too (RUN-52).
    pub fn does(&mut self, job: Option<&str>, since: SystemTime, draining: bool) {
        if self.is_live() {
            let job = job.map(str::to_owned);
            self.state = match job {
                Some(_) if draining => State::Draining { job },
                Some(_) => State::Busy { job },
                None => State::Idle,
            };
            self.since = whole_milliseconds(since);
            self.unsure_since = None;
            self.waits_because = None;
            self.output = Output::Recognised;
        }
    }

    /// Takes in that part of what it printed was missed, and that it has said nothing after that. So
    /// nobody knows whether it runs a job, and it is taken to run one until it says something
    /// (RUN-99).
    pub fn missed(&mut self, now: SystemTime, draining: bool) {
        // One without a machine runs no job.
        let waits = matches!(self.state, State::Blocked(_));
        if self.is_live() && !waits && !self.state.is_unsure() {
            self.state = match draining {
                true => State::Draining { job: None },
                false => State::Busy { job: None },
            };
            self.since = whole_milliseconds(now);
            self.unsure_since = Some(self.since);
        }
    }

    /// Takes in that nothing was missed after all, so that it still does what it did `before`, since
    /// then.
    pub fn missed_nothing(&mut self, before: (State, SystemTime), draining: bool, now: SystemTime) {
        if self.state.is_unsure() {
            (self.state, self.since) = before;
            self.unsure_since = None;
            self.drains(draining, now);
        }
    }

    /// Takes in that it is to stop when its job ends, or that it is not any more (RUN-50).
    pub fn drains(&mut self, draining: bool, now: SystemTime) {
        let state = match &self.state {
            State::Busy { job } if draining => State::Draining { job: job.clone() },
            State::Draining { job } if !draining => State::Busy { job: job.clone() },
            _ => return,
        };
        self.enter(state, now);
    }

    /// Takes in that it has printed something, whatever that is (RUN-82).
    pub fn has_printed(&mut self) {
        if self.is_live() && self.output == Output::Nothing {
            self.output = Output::Unrecognised;
        }
    }

    /// Takes in that its process has ended without being asked to. Its service is started again.
    pub fn died(&mut self, now: SystemTime) {
        if self.is_live() && self.state != State::Starting {
            self.starts(now);
        }
    }

    /// Takes in that it is to run, and that something outside it prevents that (RUN-36).
    pub fn blocked(&mut self, by: Blocked, now: SystemTime) {
        self.settings.run = Run::Running;
        self.enter(State::Blocked(by), now);
    }

    /// Takes in that it is meant to be stopped, and has no service any more.
    pub fn stopped(&mut self, now: SystemTime) {
        self.settings.run = Run::Stopped;
        self.enter(State::Stopped, now);
    }

    /// The one command that leads out of its state (RUN-5).
    pub fn way_out(&self) -> WayOut {
        self.state.way_out(self.name())
    }
}

/// The store keeps no more than this, and a runner is the same before and after it is stored.
fn whole_milliseconds(time: SystemTime) -> SystemTime {
    let since = time.duration_since(SystemTime::UNIX_EPOCH);
    let more = since.map_or(0, |since| since.subsec_nanos() % 1_000_000);
    time - Duration::from_nanos(more.into())
}

/// The warning for a machine that has more runners than it can serve at once, if it does
/// (RUN-93). `wanted` is how many should be running. Zero cores means that nobody knows.
pub fn crowded(wanted: usize, cores: u32) -> Option<String> {
    let crowded = cores > 0 && wanted > cores as usize;
    crowded.then(|| {
        let cores = match cores {
            1 => "1 processor core".to_owned(),
            cores => format!("{cores} processor cores"),
        };
        format!(
            "{wanted} runners should be running, but this machine has {cores}. Jobs that run at \
             the same time will slow each other down. Stop some with `fartlek stop <name>`."
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: SystemTime = SystemTime::UNIX_EPOCH;

    fn identity(target: &str, group: Option<&str>) -> Result<Identity, Invalid> {
        Identity::new(
            RunnerName::parse("web")?,
            Target::parse(target)?,
            AccountName::parse("ci")?,
            group.map(GroupName::parse).transpose()?,
            None,
        )
    }

    fn settings(labels: &[&str], env: &[(&str, &str)]) -> Result<Settings, Invalid> {
        Settings::new(labels.iter().copied(), env.iter().copied(), Run::Running)
    }

    #[test]
    fn run_1_a_name_is_plain_enough_for_github_a_file_and_a_service() {
        let longest = "a".repeat(63);
        for name in ["web", "7", "ios-app_2.0", "a..b", longest.as_str()] {
            assert_eq!(RunnerName::parse(name).unwrap().as_str(), name);
        }
        assert_eq!(RunnerName::parse(KEEPER).unwrap_err().field, "name");
        let too_long = "a".repeat(64);
        for name in [
            "", "Web", "-web", ".web", "..", "_web", "a/b", "a b", "a\n", "é", &too_long,
        ] {
            assert_eq!(
                RunnerName::parse(name).unwrap_err().field,
                "name",
                "{name:?}"
            );
            assert_eq!(AccountName::parse(name).unwrap_err().field, "account");
            assert_eq!(PoolName::parse(name).unwrap_err().field, "pool");
        }
    }

    #[test]
    fn run_1_a_name_that_is_taken_is_a_problem_with_the_name() {
        let taken = RunnerName::parse("web").unwrap().taken();
        assert_eq!(taken.field, "name");
        assert!(taken.why.contains("`web`"), "{}", taken.why);
    }

    /// What a runner prints says what it does only while its service is meant to have a process.
    #[test]
    fn run_50_run_52_run_81_what_it_says_moves_it_between_the_states_it_runs_in() {
        let job = || Some("build".to_owned());
        let live = [
            State::Starting,
            State::Idle,
            State::Busy { job: job() },
            State::Draining { job: job() },
        ];
        let others = [
            State::Stopped,
            State::Registering,
            State::Removing,
            State::Blocked(Blocked::AccountMissing),
        ];
        let later = NOW + Duration::from_secs(1);
        let in_state = |state: &State| {
            let identity = identity("acme/web", None).unwrap();
            let settings = settings(&[], &[]).unwrap();
            Runner::new(identity, Mark::new(1), settings, state.clone(), NOW, 1)
        };
        for state in &live {
            for (job, draining, name) in [
                (None, false, "idle"),
                (None, true, "idle"),
                (Some("build"), false, "busy"),
                (Some("build"), true, "draining"),
            ] {
                let mut runner = in_state(state);
                runner.does(job, later, draining);
                assert_eq!((runner.state().name(), runner.since()), (name, later));
                assert_eq!(
                    (runner.state().job(), runner.output),
                    (job, Output::Recognised)
                );
                runner.drains(!draining, later);
                let other = if draining { "busy" } else { "draining" };
                let expected = if job.is_some() { other } else { "idle" };
                assert_eq!(runner.state().name(), expected);
                runner.died(later);
                assert_eq!(runner.state(), &State::Starting);
                assert_eq!(runner.output, Output::Nothing);
            }
        }
        for state in &others {
            let mut runner = in_state(state);
            runner.does(Some("build"), later, true);
            runner.drains(true, later);
            runner.has_printed();
            runner.died(later);
            assert_eq!(runner, in_state(state));
        }
    }

    /// Whatever it ran before the gap, nobody knows what it runs after it.
    #[test]
    fn run_99_a_runner_of_whose_output_a_part_was_missed_is_busy_until_it_says_something() {
        let at = |seconds| NOW + Duration::from_secs(seconds);
        let job = || Some("build".to_owned());
        let in_state = |state| {
            let identity = identity("acme/web", None).unwrap();
            let settings = settings(&[], &[]).unwrap();
            Runner::new(identity, Mark::new(1), settings, state, NOW, 1)
        };
        for before in [
            State::Starting,
            State::Idle,
            State::Busy { job: job() },
            State::Draining { job: job() },
        ] {
            for draining in [false, true] {
                let mut runner = in_state(before.clone());
                assert_eq!(runner.unsure_since(), None);
                runner.missed(at(1), draining);
                let name = if draining { "draining" } else { "busy" };
                assert_eq!((runner.state().name(), runner.state().job()), (name, None));
                assert_eq!(runner.unsure_since(), Some(at(1)));
                // It begins to be drained, or that ends. Another part is missed.
                runner.drains(!draining, at(2));
                runner.missed(at(3), draining);
                assert_eq!(runner.unsure_since(), Some(at(1)));
                assert!(runner.state().is_unsure());
                for (says, state) in [
                    (None, State::Idle),
                    (Some("build"), State::Busy { job: job() }),
                ] {
                    let mut runner = runner.clone();
                    runner.does(says, at(4), false);
                    assert_eq!((runner.state(), runner.unsure_since()), (&state, None));
                }

                let mut runner = in_state(before.clone());
                runner.missed(at(1), draining);
                runner.missed_nothing((before.clone(), NOW), false, at(2));
                let expected = match &before {
                    State::Draining { .. } => &State::Busy { job: job() },
                    before => before,
                };
                assert_eq!((runner.state(), runner.unsure_since()), (expected, None));
            }
        }
        for state in [
            State::Stopped,
            State::Removing,
            State::Blocked(Blocked::StorageUnavailable),
        ] {
            let mut runner = in_state(state.clone());
            runner.missed(at(1), false);
            assert_eq!(runner, in_state(state));
        }
    }

    #[test]
    fn run_2_only_an_organisation_s_runner_has_a_group() {
        assert_eq!(identity("acme/web", None).unwrap().group(), None);
        let shared = identity("acme", Some("Mac minis")).unwrap();
        assert_eq!(shared.group().unwrap().as_str(), "Mac minis");

        let invalid = identity("acme/web", Some("Default")).unwrap_err();
        assert_eq!(invalid.field, "group");
        for group in ["", " a", "a\nb", &"a".repeat(257)] {
            assert_eq!(identity("acme", Some(group)).unwrap_err().field, "group");
        }
    }

    #[test]
    fn run_2_run_3_settings_and_state_change_and_the_identity_stays() {
        let identity = identity("acme/web", None).unwrap();
        let before = settings(&["xcode"], &[("LANG", "C")]).unwrap();
        let mut runner = Runner::new(
            identity.clone(),
            Mark::new(1),
            before,
            State::Stopped,
            NOW,
            1,
        );

        runner.settings = Settings::new(["gpu"], [("CI_FAST", "1")], Run::Stopped).unwrap();
        let later = NOW + Duration::from_secs(60);
        runner.enter(State::Stopped, later);
        assert_eq!(runner.since(), NOW, "it was stopped all along");
        runner.enter(State::Starting, later);
        assert_eq!((runner.state(), runner.since()), (&State::Starting, later));

        assert_eq!(runner.settings.labels.first().unwrap().as_str(), "gpu");
        assert_eq!(runner.identity(), &identity);
    }

    #[test]
    fn acc_13_a_runner_whose_user_is_gone_is_blocked_until_the_user_is_back() {
        let missing = State::Blocked(Blocked::AccountMissing);
        let job = || Some("build".to_owned());
        let runner = |state, run| {
            let settings = Settings::new([], [], run).unwrap();
            Runner::new(
                identity("acme/web", None).unwrap(),
                Mark::new(1),
                settings,
                state,
                NOW,
                1,
            )
        };
        for state in [
            State::Starting,
            State::Idle,
            State::Busy { job: job() },
            State::Blocked(Blocked::SessionRequired),
        ] {
            let mut runner = runner(state.clone(), Run::Running);
            assert!(!runner.notice_user(true, NOW), "nothing is wrong");
            assert_eq!(runner.state(), &state);
            assert!(runner.notice_user(false, NOW));
            assert_eq!(runner.state(), &missing);
            assert!(!runner.notice_user(false, NOW), "it is known already");
            assert!(runner.notice_user(true, NOW));
            assert_eq!(runner.state(), &State::Starting);
        }
        let failed = State::Failed {
            reason: Failed::KeepsDying,
            why: "it died".to_owned(),
        };
        for (state, run) in [
            (State::Stopped, Run::Stopped),
            (State::Draining { job: job() }, Run::Stopped),
            (State::Installing, Run::Running),
            (State::Removing, Run::Running),
            (failed, Run::Running),
        ] {
            let mut runner = runner(state.clone(), run);
            assert!(!runner.notice_user(false, NOW));
            assert_eq!(runner.state(), &state);
        }
    }

    #[test]
    fn run_36_starting_and_stopping_change_what_a_runner_is_meant_to_do() {
        let settings = settings(&[], &[]).unwrap();
        let runner = |state| {
            let identity = identity("acme/web", None).unwrap();
            Runner::new(identity, Mark::new(1), settings.clone(), state, NOW, 1)
        };
        let failed = |reason| State::Failed {
            reason,
            why: "it broke".to_owned(),
        };
        let missing = State::Blocked(Blocked::AccountMissing);
        let keeps_dying = failed(Failed::KeepsDying);
        for state in [State::Stopped, keeps_dying, missing.clone(), State::Idle] {
            let mut runner = runner(state);
            assert_eq!(runner.check_ready(), Ok(()));
            runner.stopped(NOW);
            assert_eq!(runner.settings.run, Run::Stopped);
            assert_eq!(runner.state(), &State::Stopped);
            runner.blocked(Blocked::AccountMissing, NOW);
            assert_eq!(
                (runner.settings.run, runner.state()),
                (Run::Running, &missing)
            );
            runner.started(NOW);
            assert_eq!(runner.state(), &State::Starting);
        }
        let mut idle = runner(State::Idle);
        idle.started(NOW);
        assert_eq!(idle.state(), &State::Idle, "it was running all along");
        let lost = failed(Failed::RegistrationLost);
        for state in [State::Installing, State::Registering, State::Removing, lost] {
            assert!(runner(state).check_ready().is_err());
        }
    }

    #[test]
    fn run_4_a_label_has_no_comma_and_no_whitespace() {
        let labels = settings(&["xcode-26", "gpu:a100", "日本", "gpu:a100"], &[]).unwrap();
        assert_eq!(labels.labels.len(), 3, "one was there twice");
        for label in ["", "a,b", "a b", "a\tb", "a\u{a0}b", "a\n", "a\x1b"] {
            let invalid = settings(&["fine", label], &[]).unwrap_err();
            assert_eq!(invalid.field, "labels", "{label:?}");
        }
    }

    #[test]
    fn run_26_a_person_s_label_never_starts_as_a_mark_does() {
        for label in [
            "fartlek-",
            "fartlek-mini",
            "Fartlek-0000000000000001",
            Mark::new(1).as_str(),
        ] {
            let invalid = settings(&["fine", label], &[]).unwrap_err();
            assert_eq!(invalid.field, "labels", "{label:?}");
            assert!(invalid.why.contains("`fartlek-`"), "{}", invalid.why);
        }
        let fine = ["fartlek", "my-fartlek-mini", "fartleké"];
        assert_eq!(settings(&fine, &[]).unwrap().labels.len(), 3);
    }

    #[test]
    fn run_4_a_variable_s_name_is_plain_and_does_not_belong_to_github_s_runner() {
        let fine = [
            ("A", ""),
            ("a_1", "x\ny"),
            ("MY_GITHUB_X", "1"),
            ("RUNNER", ""),
        ];
        assert_eq!(settings(&[], &fine).unwrap().env.len(), 4);
        for name in [
            "",
            "A-B",
            "A=B",
            "A B",
            "É",
            "A\0",
            "ACTIONS_RUNNER_INPUT_TOKEN",
            "GITHUB_TOKEN",
            "RUNNER_",
        ] {
            let invalid = settings(&[], &[(name, "1")]).unwrap_err();
            assert_eq!(invalid.field, "env", "{name:?}");
        }
        let invalid = settings(&[], &[("A", "hush\0")]).unwrap_err();
        assert!(!invalid.why.contains("hush"), "{}", invalid.why);
    }

    #[test]
    fn run_93_more_runners_than_cores_is_worth_a_warning() {
        assert_eq!(crowded(8, 8), None);
        assert_eq!(crowded(8, 0), None, "nobody knows");
        let warning = crowded(9, 8).unwrap();
        assert!(warning.starts_with("9 runners should be running, but this machine has 8 "));
        assert!(crowded(2, 1).unwrap().contains("1 processor core."));
    }

    #[test]
    fn names_in_the_store_can_be_read_back() {
        for run in Run::ALL {
            assert_eq!(Run::from_name(run.name()), Some(run));
        }
    }
}
