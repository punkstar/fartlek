//! What the daemon knows of runners, as commands show it.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use anstyle::{AnsiColor, Style};
use clap::Args;
use fartlek_api::daemon::v1::OperationState;
use fartlek_api::runners::v1::runners_service_client::RunnersServiceClient;
use fartlek_api::runners::v1::target::Kind;
use fartlek_api::runners::v1::{
    self as api, ListRunnersRequest, Run, Runner, RunnerState, StopRunnerRequest,
};
use fartlek_core::runner::{Arch, crowded, missed_in_words};
use fartlek_core::{Organisation, Repository, Target, duration_in_words, short_duration};
use serde::Serialize;

use crate::accounts;
use crate::daemon::{self, Client};
use crate::failure::Failure;
use crate::machines;
use crate::operation;
use crate::output::Output;
use crate::table::Cell;

/// How long the daemon gets to list its runners.
const PATIENCE: Duration = Duration::from_secs(5);

/// How long the daemon gets to begin to stop one. It may first have to end a stop that waits for a
/// job.
const STOPPING: Duration = Duration::from_secs(20);

/// What stands where there is nothing to say.
pub const NOTHING: &str = "—";

/// What people are told when there are no runners.
pub const NO_RUNNERS: &str =
    "This machine has no runners yet. Add one with `fartlek add <owner>/<repository>`.";

/// What people are told when they ask for something to be done to every runner, and there is none.
pub const NOBODY: &str = "This machine has no runners, so there is nothing to do.";

/// A runner. The fields are what `--json` prints, so they are only ever added to (CLI-2).
#[derive(Serialize)]
pub struct Entry {
    pub name: String,
    /// `owner/name` for a repository, or an organisation's name.
    pub target: String,
    /// `repository`, `organisation`, or `unknown` if only a newer Fartlek knows.
    pub target_kind: &'static str,
    /// The target's page on GitHub.
    pub url: Option<String>,
    pub account: String,
    /// `existing` or `managed`. `null` if that is not known.
    pub account_kind: Option<&'static str>,
    /// `null` for the organisation's default group, and for a repository.
    pub group: Option<String>,
    /// `null` if it was made alone.
    pub pool: Option<String>,
    /// Whether it works in the desktop session of its account's user.
    pub gui: bool,
    /// Whether each of its jobs runs in a Linux machine of its own.
    pub linux: bool,
    /// What those jobs are built for: `arm64` or `x64`. `null` for any other runner.
    pub arch: Option<&'static str>,
    /// What was asked for those machines. `null` for any other runner.
    pub machine: Option<machines::Entry>,
    pub labels: Vec<String>,
    pub env: BTreeMap<String, String>,
    /// Whether it should be `running` or `stopped`.
    pub run: String,
    /// What it is doing, by the name the states have in the documentation.
    pub state: String,
    /// When it entered its state.
    pub since: Option<String>,
    /// The job it runs, if it runs one.
    pub job: Option<String>,
    /// Since when nobody has known whether it runs a job, because part of what it printed was missed.
    /// It is `busy` or `draining` then, and has no `job`.
    pub unsure_since: Option<String>,
    /// Why it is blocked or has failed, for programs, such as `registration-lost`.
    pub reason: Option<String>,
    /// The same for people. It completes "because …".
    pub why: Option<String>,
    pub way_out: Option<WayOut>,
    /// How many times it has been registered with GitHub.
    pub registrations: u32,
    /// The label that its registrations on GitHub are known by.
    pub mark: String,
    #[serde(skip)]
    known_state: RunnerState,
    #[serde(skip)]
    entered: Option<SystemTime>,
    #[serde(skip)]
    missed: Option<SystemTime>,
}

/// How to get it out of its state (RUN-5).
#[derive(Serialize)]
pub struct WayOut {
    /// Whole sentences, which name the command.
    pub advice: String,
    pub command: String,
}

/// Asks the daemon for every runner, ordered by name.
pub async fn list(client: &Client) -> Result<Vec<Entry>, Failure> {
    const WHAT: &str = "list the runners";
    // There can be any number of runners, and so an answer of any size.
    let mut daemon =
        RunnersServiceClient::new(client.channel.clone()).max_decoding_message_size(usize::MAX);
    let answer = tokio::time::timeout(PATIENCE, daemon.list_runners(ListRunnersRequest {})).await;
    let answer = answer.map_err(|_| daemon::no_answer(WHAT, PATIENCE))?;
    let answer = answer.map_err(|status| daemon::failure(WHAT, &status))?;
    let runners = answer.into_inner().runners.into_iter();
    Ok(runners.map(Entry::new).collect())
}

/// How many runners are in each state. A state that none is in is left out.
pub fn states(runners: &[Entry]) -> BTreeMap<String, usize> {
    let mut states = BTreeMap::new();
    for runner in runners {
        *states.entry(runner.state.clone()).or_default() += 1;
    }
    states
}

/// The same in one line for people.
pub fn counted(states: &BTreeMap<String, usize>) -> String {
    let total: usize = states.values().sum();
    let runners = if total == 1 { "runner" } else { "runners" };
    let states = states.iter();
    let states: Vec<_> = states
        .map(|(state, count)| format!("{count} {state}"))
        .collect();
    format!("{total} {runners}: {}.", states.join(", "))
}

/// Which runners a command is about (CLI-30).
#[derive(Args)]
pub struct NamesArgs {
    /// The runners. The name of several that were added together stands for all of them.
    #[arg(required_unless_present = "all", value_name = "NAME")]
    names: Vec<String>,

    /// Every runner of this machine.
    #[arg(long, conflicts_with = "names")]
    all: bool,
}

impl NamesArgs {
    /// For a command that takes something else among the names too, and so reads them by itself.
    pub fn new(names: Vec<String>, all: bool) -> Self {
        Self { names, all }
    }

    /// Their names, each once.
    pub fn pick(&self, all: &[Entry]) -> Result<Vec<String>, Failure> {
        let picked = if self.all {
            all.iter().collect()
        } else {
            all_named(all, &self.names)?
        };
        Ok(picked.iter().map(|runner| runner.name.clone()).collect())
    }

    /// Whether this runner was named itself, and not only together with others.
    pub fn names_alone(&self, name: &str) -> bool {
        self.names.iter().any(|named| named == name)
    }
}

/// Finds a runner by its name.
pub fn named<'a>(all: &'a [Entry], name: &str) -> Result<&'a Entry, Failure> {
    all.iter()
        .find(|runner| runner.name == name)
        .ok_or_else(|| {
            let known = all.iter().map(|runner| runner.name.as_str());
            Failure::no_such("runner", name, known, "fartlek ls")
        })
}

/// The runners of a pool, in the order of their numbers. None if there is no such pool.
pub fn of_pool<'a>(all: &'a [Entry], pool: &str) -> Vec<&'a Entry> {
    let mut runners: Vec<_> = all
        .iter()
        .filter(|runner| runner.pool.as_deref() == Some(pool))
        .collect();
    runners.sort_by_key(|runner| (runner.name.len(), &runner.name));
    runners
}

/// The runners that these names stand for, each once. Each name has to be a runner's or a pool's before
/// anything happens to one (CLI-15, CLI-30).
pub fn all_named<'a>(all: &'a [Entry], names: &[String]) -> Result<Vec<&'a Entry>, Failure> {
    let mut picked: Vec<&Entry> = vec![];
    for name in names {
        let mut found: Vec<_> = all.iter().filter(|runner| runner.name == *name).collect();
        if found.is_empty() {
            found = of_pool(all, name);
        }
        if found.is_empty() {
            let known = all.iter().map(|runner| runner.name.as_str());
            let known = known.chain(all.iter().filter_map(|runner| runner.pool.as_deref()));
            return Err(Failure::no_such("runner", name, known, "fartlek ls"));
        }
        found.retain(|found| picked.iter().all(|picked| picked.name != found.name));
        picked.extend(found);
    }
    Ok(picked)
}

/// Stops a runner at once, and returns when it has stopped. GitHub does not forget one that runs a
/// job. `what` is what that is needed for.
pub async fn stop_now(
    output: &Output,
    client: &Client,
    what: &str,
    name: &str,
) -> Result<(), Failure> {
    let request = StopRunnerRequest {
        name: name.to_owned(),
        now: true,
        ..Default::default()
    };
    let mut daemon = RunnersServiceClient::new(client.channel.clone());
    let started = tokio::time::timeout(STOPPING, daemon.stop_runner(request)).await;
    let started = started.map_err(|_| daemon::no_answer(what, STOPPING))?;
    let started = started.map_err(|status| daemon::failure(what, &status))?;
    let id = started.into_inner().operation_id;
    let ended = operation::follow(output, client, id).await?;
    match ended.state() {
        OperationState::Succeeded => Ok(()),
        _ => Err(daemon::failure_from(ended.error.unwrap_or_default())),
    }
}

/// Says which of these runners are not running although they were started, and why (RUN-6).
pub async fn warn_of_blocked(
    output: &Output,
    client: &Client,
    names: &[String],
) -> Result<(), Failure> {
    for mut runner in list(client).await? {
        if runner.known_state == RunnerState::Blocked && names.contains(&runner.name) {
            // An account can have another name than its user, and only the user can sign in.
            if runner.reason.as_deref() == Some("session-required") {
                let accounts = accounts::list(client).await?;
                let account = accounts.iter().find(|known| known.name == runner.account);
                runner.why = account.map_or(runner.why, |account| {
                    let user = &account.user;
                    Some(format!(
                        "its user `{user}` is not signed in to this machine"
                    ))
                });
            }
            output.warn(&runner.sentences());
        }
    }
    Ok(())
}

/// What to say when something was changed that a runner has from its next start on (RUN-3, ACC-30),
/// with the commands that start these with it.
pub fn applies_at_start<'a>(runners: impl IntoIterator<Item = &'a Entry>) -> String {
    let (mut live, mut commands) = (vec![], vec![]);
    for runner in runners {
        match runner.known_state {
            RunnerState::Stopped | RunnerState::Failed => {
                let way_out = runner.way_out.as_ref();
                commands.extend(way_out.map(|way_out| way_out.command.clone()));
            }
            // It starts by itself, or not at all.
            RunnerState::Blocked | RunnerState::Removing | RunnerState::Unspecified => {}
            _ => live.push(runner.name.as_str()),
        }
    }
    if !live.is_empty() {
        commands.insert(0, format!("fartlek restart {}", live.join(" ")));
    }
    let mut text = "This applies the next time Fartlek starts a runner.".to_owned();
    if !commands.is_empty() {
        text += &format!(" To do that now, run `{}`.", commands.join("` and `"));
    }
    text
}

/// Warns if more runners should be running than the machine has processor cores (RUN-93). Returns
/// whether it did.
pub fn warn_if_crowded(output: &Output, client: &Client, runners: &[Entry]) -> bool {
    let wanted = runners.iter().filter(|runner| runner.should_run()).count();
    let warning = crowded(wanted, client.info.processor_cores);
    if let Some(warning) = &warning {
        output.warn(warning);
    }
    warning.is_some()
}

impl Entry {
    pub fn new(runner: Runner) -> Self {
        let identity = runner.identity.unwrap_or_default();
        let settings = runner.settings.unwrap_or_default();
        let status = runner.status.unwrap_or_default();
        let some = |text: String| (!text.is_empty()).then_some(text);

        let arch = match identity.arch() {
            api::Arch::X64 => Arch::X64,
            api::Arch::Arm64 | api::Arch::Unspecified => Arch::Arm64,
        };
        let (target_kind, page, target) = match identity.target.and_then(|target| target.kind) {
            Some(Kind::Repository(text)) => {
                let target = Repository::parse(&text).map(Target::Repository);
                ("repository", target.ok(), text)
            }
            Some(Kind::Organisation(text)) => {
                let target = Organisation::parse(&text).map(Target::Organisation);
                ("organisation", target.ok(), text)
            }
            // From a newer daemon that knows a third kind.
            None => ("unknown", None, "unknown".to_owned()),
        };
        let known_state = status.state();
        let reason = match known_state {
            RunnerState::Blocked => word(status.blocked_reason().as_str_name(), "BLOCKED_REASON_"),
            RunnerState::Failed => word(status.failed_reason().as_str_name(), "FAILED_REASON_"),
            _ => String::new(),
        };
        let since = status
            .since
            .and_then(|since| SystemTime::try_from(since).ok());
        Self {
            arch: identity.linux.then(|| arch.name()),
            name: identity.name,
            url: page.map(|target| target.page()),
            target,
            target_kind,
            account: identity.account,
            account_kind: None,
            group: some(identity.group),
            pool: some(identity.pool),
            gui: identity.gui,
            linux: identity.linux,
            machine: identity
                .linux
                .then(|| machines::Entry::new(settings.machine.unwrap_or_default())),
            run: word(settings.run().as_str_name(), "RUN_"),
            labels: settings.labels,
            env: settings.env.into_iter().collect(),
            state: word(known_state.as_str_name(), "RUNNER_STATE_"),
            since: status.since.map(|since| since.to_string()),
            reason: some(reason),
            job: some(status.job),
            unsure_since: status.unsure_since.map(|since| since.to_string()),
            why: some(status.why),
            way_out: status.way_out.map(|way_out| WayOut {
                advice: way_out.advice,
                command: way_out.command,
            }),
            registrations: runner.registrations,
            mark: runner.mark,
            known_state,
            entered: since,
            missed: status
                .unsure_since
                .and_then(|since| SystemTime::try_from(since).ok()),
        }
    }

    /// Whether it counts towards what the machine has to do. One that is on its way out does
    /// not.
    pub fn should_run(&self) -> bool {
        self.run == word(Run::Running.as_str_name(), "RUN_")
            && self.known_state != RunnerState::Removing
    }

    /// Whether it runs a job, or may run one (RUN-99).
    pub fn is_busy(&self) -> bool {
        matches!(self.known_state, RunnerState::Busy | RunnerState::Draining)
    }

    /// What stopping it at once does to its job, as a step that is done. `None` if it runs none.
    pub fn cancels(&self) -> Option<String> {
        self.is_busy().then(|| match &self.job {
            Some(job) => format!("cancel the job `{job}`, which it is running"),
            None => "end whatever it is doing, which may be a job: part of what it printed was \
                     missed"
                .to_owned(),
        })
    }

    /// What was missed of what it printed, and when, if that matters still.
    pub fn missed_in_words(&self) -> Option<String> {
        let ago = SystemTime::now().duration_since(self.missed?);
        Some(missed_in_words(ago.unwrap_or_default()))
    }

    /// Whether it waits for a person to do something.
    pub fn needs_someone(&self) -> bool {
        matches!(self.known_state, RunnerState::Blocked | RunnerState::Failed)
    }

    /// Whether its service may be there, which for a Linux runner means that the next machine may be
    /// registered at any moment.
    pub fn may_register(&self) -> bool {
        self.linux
            && !matches!(
                self.known_state,
                RunnerState::Stopped | RunnerState::Failed | RunnerState::Removing
            )
    }

    /// Whether it has failed, so that nothing of it runs.
    pub fn has_failed(&self) -> bool {
        self.known_state == RunnerState::Failed
    }

    /// Whether it has failed so that `fartlek repair` is the way out.
    pub fn needs_repair(&self) -> bool {
        let command = self.way_out.as_ref().map(|way_out| &way_out.command);
        self.known_state == RunnerState::Failed
            && command.is_some_and(|command| command.starts_with("fartlek repair "))
    }

    /// How long it has been in its state, as short as a table needs it.
    pub fn in_state_for(&self) -> String {
        let time = self.time_in_state();
        time.map_or_else(|| NOTHING.to_owned(), short_duration)
    }

    /// Its state and since when, in words.
    pub fn state_in_words(&self) -> String {
        match self.time_in_state() {
            Some(time) => format!("{} for {}", self.state, duration_in_words(time)),
            None => self.state.clone(),
        }
    }

    fn time_in_state(&self) -> Option<Duration> {
        // A clock that was put back is no reason to fail.
        let time = |since| SystemTime::now().duration_since(since).unwrap_or_default();
        self.entered.map(time)
    }

    /// The colours are the ones of the terminal interface (TUI-10). The word says the same
    /// (CLI-4).
    pub fn state_style(&self) -> Style {
        match self.known_state {
            RunnerState::Idle => AnsiColor::Green.on_default(),
            RunnerState::Busy
            | RunnerState::Starting
            | RunnerState::Installing
            | RunnerState::Registering
            | RunnerState::Draining
            | RunnerState::Removing => AnsiColor::Blue.on_default(),
            RunnerState::Stopped => Style::new().dimmed(),
            RunnerState::Blocked => AnsiColor::Yellow.on_default(),
            RunnerState::Failed => AnsiColor::Red.on_default(),
            RunnerState::Unspecified => Style::new(),
        }
    }

    /// The target, linked to its page on GitHub (CLI-6).
    /// The account, and whether the runner has its desktop (GUI-9) or is for x64 (LNX-60).
    pub fn account_cell(&self) -> Cell {
        let account = fartlek_tui::account_and_desktop(&self.account, self.gui);
        // What is not said is that it is like the Mac.
        match self.arch.filter(|arch| *arch != Arch::default().name()) {
            Some(arch) => Cell::new(format!("{account} ({arch})")),
            None => Cell::new(account),
        }
    }

    pub fn target_cell(&self) -> Cell {
        let cell = Cell::new(target_and_kind(&self.target, self.target_kind));
        match &self.url {
            Some(url) => cell.link(url),
            None => cell,
        }
    }

    /// Why it is as it is, if there is something to say about that, and the way out of it.
    pub fn sentences(&self) -> String {
        let why = self
            .why
            .as_ref()
            .map(|why| format!("{}, because {why}.", self.what_happened()));
        let advice = self.way_out.as_ref().map(|way_out| way_out.advice.clone());
        let sentences: Vec<_> = why.into_iter().chain(advice).collect();
        sentences.join(" ")
    }

    fn what_happened(&self) -> String {
        match self.known_state {
            RunnerState::Failed => format!("{} has failed", self.name),
            _ => format!("{} is {}", self.name, self.state),
        }
    }
}

/// A target as listings show it. An organisation is marked as one, shortly because a table has little
/// room, and a repository is known by the `/` in its name.
pub fn target_and_kind(target: &str, kind: &str) -> String {
    match kind {
        "organisation" => format!("{target} (org)"),
        _ => target.to_owned(),
    }
}

/// `registration-lost` for `FAILED_REASON_REGISTRATION_LOST`, and `unknown` for what only a
/// newer daemon knows.
pub fn word(name: &str, prefix: &str) -> String {
    match name.strip_prefix(prefix) {
        Some("UNSPECIFIED") | None => "unknown".to_owned(),
        Some(name) => name.to_lowercase().replace('_', "-"),
    }
}
