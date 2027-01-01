//! `fartlek apply`
//!
//! Each change is made the way that the command for it does. Nothing here looks at a runner or an account
//! by itself, and what one change finds in its way does not stop another (CFG-32).

use std::collections::{BTreeSet, VecDeque};
use std::path::Path;

use clap::Args;
use fartlek_api::daemon::v1::OperationState;
use fartlek_api::runners::v1::{StartRunnerRequest, StopRunnerRequest};
use fartlek_core::account::AccountName;
use fartlek_core::config::{Change, Plan, Runner, Thing};
use fartlek_core::runner::{AT_ONCE, Run};
use serde::Serialize;

use super::{account, add, env, label, repair, rm, running, storage};
use crate::ask::{self, AskArgs, DryRunArgs, confirm_changes};
use crate::commands::set;
use crate::config::{self, FileArgs, Shown, ShownChange};
use crate::daemon::{self, Client};
use crate::failure::{Exit, Failure};
use crate::github::{self, Connection};
use crate::operation::{self, Interrupt};
use crate::output::{Output, ResultArgs};
use crate::runners::{self, Entry};
use crate::table::printable;

#[derive(Args)]
pub struct ApplyArgs {
    #[command(flatten)]
    file: FileArgs,

    #[command(flatten)]
    dry_run: DryRunArgs,

    #[command(flatten)]
    ask: AskArgs,

    #[command(flatten)]
    result: ResultArgs,
}

/// What `--json` prints.
#[derive(Serialize)]
struct Applied {
    #[serde(flatten)]
    plan: Shown,
    dry_run: bool,
    /// What came of each change, in the order in which they are in `changes`.
    results: Vec<Outcome>,
}

#[derive(Serialize)]
struct Outcome {
    #[serde(flatten)]
    change: ShownChange,
    succeeded: bool,
    errors: Vec<Error>,
}

#[derive(Serialize)]
struct Error {
    what: String,
    why: String,
    next: String,
}

pub async fn run(output: &Output, socket: Option<&Path>, args: &ApplyArgs) -> Result<(), Failure> {
    const WHAT: &str = "apply the file";
    let read = config::read(output, &args.file, WHAT)?;
    let client = daemon::connect(output, socket).await?;
    let planned = config::plan(output, &client, read, args.file.prune, WHAT).await?;
    let (shown, plan) = (Shown::new(&planned), planned.plan);
    let page = |applied: &Applied| applied.plan.page();
    if args.dry_run.dry_run || shown.has_nothing_to_do() {
        let applied = Applied {
            plan: shown,
            dry_run: args.dry_run.dry_run,
            results: vec![],
        };
        return output.page(&args.result, &applied, |_| {
            let nothing = applied.dry_run && !applied.plan.has_nothing_to_do();
            page(&applied)
                + if nothing {
                    "Nothing was changed.\n"
                } else {
                    ""
                }
        });
    }
    if !args.result.is_json() {
        output.page(&args.result, &(), |_| shown.page())?;
    }
    let needs_github = plan.changes.iter().any(needs_github);
    let connection = match needs_github {
        // Without a token, nothing is begun.
        true => Some(github::connect(output, Some(&client), WHAT).await?),
        false => None,
    };
    let losses = plan.changes.iter().filter_map(loss);
    let asks: Vec<_> = planned.storage.into_iter().chain(losses).collect();
    if !asks.is_empty() {
        confirm_changes(output, &args.ask, WHAT, &asks)?;
    }

    let mut interrupt = Interrupt::listen()?;
    let applying = Applying {
        output,
        told: output.without_results(),
        client: &client,
        connection,
        plan: &plan,
        file: &shown.file,
    };
    let failures = tokio::select! {
        biased;
        () = interrupt.pressed() => return Err(interrupted(&shown.file)),
        failures = applying.all() => failures?,
    };
    let at_start = applying.at_start(&failures).await;
    finish(output, args, shown, failures, at_start)
}

/// Ctrl-C stops this command, and not what the daemon has begun (CLI-41).
fn interrupted(file: &str) -> Failure {
    Failure {
        exit: Exit::Interrupted,
        what: format!("make all of this machine as {file} says"),
        why: "you interrupted it".to_owned(),
        next:
            "What had started by then goes on, and the rest was not begun. Run the command again \
               to finish. It goes on from how the machine is then."
                .to_owned(),
    }
}

/// Says what succeeded and what failed (CFG-32). `failures` has a list for each change.
fn finish(
    output: &Output,
    args: &ApplyArgs,
    shown: Shown,
    failures: Vec<Vec<Failure>>,
    at_start: Option<String>,
) -> Result<(), Failure> {
    let impossible = shown.not_possible.iter().map(|one| Failure {
        exit: Exit::CommandFailed,
        what: format!("make the {} `{}` as the file says", one.kind, one.name),
        why: one.why.clone(),
        next: one.next.clone(),
    });
    let impossible: Vec<_> = impossible.collect();
    let results = shown
        .changes
        .iter()
        .zip(&failures)
        .map(|(change, failures)| {
            let error = |failure: &Failure| Error {
                what: failure.what.clone(),
                why: failure.why.clone(),
                next: failure.next.clone(),
            };
            Outcome {
                change: change.clone(),
                succeeded: failures.is_empty(),
                errors: failures.iter().map(error).collect(),
            }
        });
    let results: Vec<_> = results.collect();
    let file = shown.file.clone();
    let applied = Applied {
        plan: shown,
        dry_run: false,
        results,
    };
    output.page(&args.result, &applied, |_| applied.summary(at_start))?;

    let mut last = None;
    for failure in impossible.iter().chain(failures.iter().flatten()) {
        // What keeps several changes from being made is said once.
        let said = Some((&failure.what, &failure.why));
        if said != last {
            output.fail(failure);
        }
        last = said;
    }
    if last.is_none() {
        return Ok(());
    }
    Err(Failure {
        exit: Exit::SomeFailed,
        what: format!("make all of this machine as {file} says"),
        why: "of what is said above".to_owned(),
        next:
            "Put that right, then run the command again. It goes on from how the machine is then."
                .to_owned(),
    })
}

impl Applied {
    fn summary(&self, at_start: Option<String>) -> String {
        let line =
            |change: &ShownChange| format!("  {} {} {}", change.change, change.kind, change.name);
        let of = |succeeded| {
            let results = self.results.iter();
            let results = results.filter(move |result| result.succeeded == succeeded);
            results
                .map(|result| line(&result.change))
                .collect::<Vec<_>>()
        };
        let (succeeded, mut failed) = (of(true), of(false));
        let impossible = self.plan.not_possible.iter();
        failed.extend(impossible.map(|one| format!("  {} {}, not possible", one.kind, one.name)));
        let mut lines = vec![];
        for (title, group) in [("Succeeded", &succeeded), ("Failed", &failed)] {
            if !group.is_empty() {
                lines.extend([String::new(), title.to_owned()]);
                lines.extend(group.iter().cloned());
            }
        }
        let sum = match failed.len() {
            0 => format!("{} succeeded.", succeeded.len()),
            count => format!("{} succeeded, {count} failed.", succeeded.len()),
        };
        lines.extend([String::new(), sum]);
        lines.extend(at_start);
        lines.iter().map(|line| printable(line) + "\n").collect()
    }
}

fn needs_github(change: &Change) -> bool {
    let is_linux = registers(change).is_some_and(|new| new.identity.linux());
    match change {
        // The machines of a Linux runner are registered with a key that is here.
        Change::CreateRunner(_) if is_linux => false,
        Change::ChangeRunner(change) => {
            !change.linux && (change.labels.is_some() || change.repair.is_some())
        }
        change => {
            matches!(change.thing(), Thing::Runner(_))
        }
    }
}

/// What there is to agree to, if something is lost by a change. The daemon says it for the storage root.
fn loss(change: &Change) -> Option<ask::Change> {
    const FILES: &str = "delete its directory with all that its jobs left there";
    let steps = match change {
        Change::ChooseStorage { .. } => return None,
        _ if !change.asks() => return None,
        Change::ReplaceRunner { .. } => vec![
            format!("remove its registration from GitHub, and {FILES}"),
            format!("create it again, {}", change.details().join("; ")),
        ],
        Change::RemoveRunner(_) => {
            vec![format!("remove its registration from GitHub, and {FILES}")]
        }
        Change::ChangeRunner(_) => vec![format!(
            "{FILES}, install GitHub's runner anew and register it again"
        )],
        Change::RemoveAccount { managed: true, .. } => vec![
            "end whatever still runs as its user, and delete the user and its home with all that \
             is in it"
                .to_owned(),
        ],
        _ => vec!["forget it, and leave its user as it is".to_owned()],
    };
    let verb = match change {
        Change::ChangeRunner(_) => "repair",
        _ => change.kind().word(),
    };
    let thing = change.thing();
    Some(ask::Change {
        what: format!("{verb} the {} `{}`", thing.word(), thing.name()),
        steps,
    })
}

struct Applying<'a> {
    output: &'a Output,
    /// For what does a part of this, and would print a result of its own.
    told: Output,
    client: &'a Client,
    connection: Option<Connection>,
    plan: &'a Plan,
    file: &'a str,
}

impl Applying<'_> {
    /// Makes every change, in an order that always works (CFG-31). Returns what went wrong with each. The
    /// only failure of this itself is an interruption.
    async fn all(&self) -> Result<Vec<Vec<Failure>>, Failure> {
        let mut failures: Vec<Vec<Failure>> = vec![];
        failures.resize_with(self.plan.changes.len(), Vec::new);

        for (index, change) in self.changes() {
            if let Change::ChooseStorage { root, .. } = change
                && let Err(failure) = storage::choose(self.client, root).await
            {
                // Everything else would go into the wrong place.
                failures.iter_mut().for_each(|all| all.push(not_begun()));
                failures[index] = vec![failure];
                return Ok(failures);
            }
        }

        let mut not_made = BTreeSet::new();
        for (index, change) in self.changes() {
            if let Err(failure) = self.account(change).await {
                if let Change::CreateAccount { account, .. } = change {
                    not_made.insert(account.name.clone());
                }
                failures[index].push(failure);
            }
        }
        for (index, change) in self.changes() {
            if let Some(failure) = registers(change).and_then(|new| without(new, &not_made)) {
                failures[index].push(failure);
            }
        }

        // Whatever is in the way of a new name goes first.
        let removals = self.changes().filter(|(index, change)| {
            let removes = matches!(
                change,
                Change::RemoveRunner(_) | Change::ReplaceRunner { .. }
            );
            removes && failures[*index].is_empty()
        });
        let removals: Vec<_> = removals
            .map(|(index, change)| {
                let name = change.thing().name().into_owned();
                (index, async move {
                    rm::begin(&self.told, self.client, &name).await
                })
            })
            .collect();
        self.together(removals, &mut failures).await?;

        self.machines(&mut failures).await;
        for (index, change) in self.changes() {
            if let Change::ChangeRunner(change) = change {
                let name = change.name.as_str();
                if let Some(labels) = &change.labels {
                    let set = label::set(&self.told, self.client, name, labels).await;
                    failures[index].extend(set.err());
                }
                if let Some(env) = &change.env {
                    let set = env::set_env(self.client, name, env).await;
                    failures[index].extend(set.err());
                }
            }
        }
        let repairs = self.changes().filter_map(|(index, change)| match change {
            Change::ChangeRunner(change) if change.repair.is_some() => {
                let name = change.name.as_str();
                Some((index, repair::begin(&self.told, self.client, name)))
            }
            _ => None,
        });
        let repaired: Vec<_> = repairs.collect();
        let not_repaired = self.together(repaired, &mut failures).await?;

        let new = self
            .changes()
            .filter(|(index, _)| failures[*index].is_empty());
        let new: Vec<_> = new
            .filter_map(|(index, change)| Some((index, self.create(registers(change)?))))
            .collect();
        let not_created = self.together(new, &mut failures).await?;
        for index in not_created {
            if let Change::ReplaceRunner { runner, .. } = &self.plan.changes[index] {
                let name = runner.identity.name();
                for failure in &mut failures[index] {
                    failure.next +=
                        &format!(" The runner `{name}` that was here before is removed already.");
                }
            }
        }

        // Last, because a stop waits for the runner's job.
        let runs = self.changes().filter_map(|(index, change)| match change {
            Change::ChangeRunner(change) if !not_repaired.contains(&index) => {
                Some((index, self.set_run(change.name.as_str(), change.run?)))
            }
            _ => None,
        });
        let runs: Vec<_> = runs.collect();
        self.together(runs, &mut failures).await?;

        for (index, change) in self.changes() {
            if let Change::RemoveAccount { account, .. } = change {
                let removed = account::remove(&self.told, self.client, account).await;
                failures[index].extend(removed.err());
            }
        }
        // These were followed by the commands that made them, which saw it first.
        let mut all = failures.iter().flatten();
        match all.any(|failure| failure.exit == Exit::Interrupted) {
            true => Err(interrupted(self.file)),
            false => Ok(failures),
        }
    }

    /// Sets what the machines of Linux runners may use. All of them share the Mac's memory (LNX-4), so one
    /// that gets more may have to wait until another has less.
    async fn machines(&self, failures: &mut [Vec<Failure>]) {
        let wanted = self.changes().filter_map(|(index, change)| match change {
            Change::ChangeRunner(change) => Some((index, change.name.as_str(), change.machine?)),
            _ => None,
        });
        let mut wanted: Vec<_> = wanted.collect();
        loop {
            let before = wanted.len();
            let mut refused = vec![];
            for (index, name, machine) in wanted {
                if let Err(failure) = set::set(self.client, name, machine, false).await {
                    refused.push(((index, name, machine), failure));
                }
            }
            if refused.is_empty() || refused.len() == before {
                for ((index, ..), failure) in refused {
                    failures[index].push(failure);
                }
                return;
            }
            wanted = refused.into_iter().map(|(wanted, _)| wanted).collect();
        }
    }

    fn changes(&self) -> impl Iterator<Item = (usize, &Change)> {
        self.plan.changes.iter().enumerate()
    }

    /// Makes a change to an account, unless that comes later or it is none.
    async fn account(&self, change: &Change) -> Result<(), Failure> {
        let (output, client) = (&self.told, self.client);
        match change {
            Change::CreateAccount {
                account,
                resets_path,
                ..
            } => {
                account::make(output, client, account).await?;
                match resets_path {
                    true => account::set_path(output, client, &account.name, None).await,
                    false => Ok(()),
                }
            }
            Change::SetPath { account, path } => {
                account::set_path(output, client, account, path.as_ref()).await
            }
            _ => Ok(()),
        }
    }

    /// Begins to create a runner. The token is asked for in here, once it is this one's turn (CFG-35).
    async fn create(&self, runner: &Runner) -> Result<u64, Failure> {
        let what = "register a runner";
        let settings = runner.settings.clone();
        if runner.identity.linux() {
            return add::begin(self.client, None, &runner.identity, settings).await;
        }
        let connection = match &self.connection {
            Some(connection) => connection,
            None => &github::connect(self.output, Some(self.client), what).await?,
        };
        add::begin(self.client, Some(connection), &runner.identity, settings).await
    }

    async fn set_run(&self, name: &str, run: Run) -> Result<u64, Failure> {
        let (name, channel) = (name.to_owned(), self.client.channel.clone());
        match run {
            Run::Running => {
                let what = format!("start the runner `{name}`");
                let request = StartRunnerRequest {
                    name,
                    dry_run: false,
                };
                operation::started(what, running::start_one(channel, request)).await
            }
            Run::Stopped => {
                let what = format!("stop the runner `{name}`");
                let request = StopRunnerRequest {
                    name,
                    ..Default::default()
                };
                operation::started(what, running::stop_one(channel, request)).await
            }
        }
    }

    /// Starts each of these operations and follows them to their ends. No more are begun than the daemon
    /// works on at once (RUN-92), so that nothing that one needs, such as its token, waits for its turn.
    /// Returns which of them failed, and adds why.
    async fn together<S>(
        &self,
        starts: Vec<(usize, S)>,
        failures: &mut [Vec<Failure>],
    ) -> Result<BTreeSet<usize>, Failure>
    where
        S: Future<Output = Result<u64, Failure>>,
    {
        let mut failed = BTreeSet::new();
        let mut at_work = VecDeque::new();
        let mut starts = starts.into_iter();
        loop {
            let next = match at_work.len() < AT_ONCE {
                true => starts.next(),
                false => None,
            };
            let (index, done) = match next {
                Some((index, start)) => match start.await {
                    Ok(id) => {
                        at_work.push_back((index, id));
                        continue;
                    }
                    Err(failure) => (index, Err(failure)),
                },
                None => match at_work.pop_front() {
                    Some((index, id)) => (index, self.follow(id).await),
                    None => return Ok(failed),
                },
            };
            if let Err(failure) = done {
                failures[index].push(failure);
                failed.insert(index);
            }
        }
    }

    async fn follow(&self, id: u64) -> Result<(), Failure> {
        let ended = operation::follow(self.output, self.client, id).await?;
        match ended.state() {
            OperationState::Succeeded => Ok(()),
            _ => Err(daemon::failure_from(ended.error.unwrap_or_default())),
        }
    }

    /// What to say of runners that have to be started again to have what was changed (RUN-3, ACC-30), if
    /// there are any. Also warns of the ones that were started and are blocked (RUN-6).
    async fn at_start(&self, failures: &[Vec<Failure>]) -> Option<String> {
        let (mut started, mut paths, mut envs) = (vec![], vec![], vec![]);
        // What failed says so itself, and may not have changed anything.
        for (_, change) in self
            .changes()
            .filter(|(index, _)| failures[*index].is_empty())
        {
            let name = change.thing().name().into_owned();
            match change {
                Change::CreateRunner(_) | Change::ReplaceRunner { .. } => started.push(name),
                Change::ChangeRunner(change) if change.repair.is_some() || change.run.is_some() => {
                    started.push(name);
                }
                Change::ChangeRunner(change) if change.env.is_some() => envs.push(name),
                Change::SetPath { .. } => paths.push(name),
                _ => {}
            }
        }
        // Without an answer, there is still all to say that succeeded and that failed.
        let warned = runners::warn_of_blocked(self.output, self.client, &started).await;
        let all = warned.and(runners::list(self.client).await).ok()?;
        let old = |runner: &&Entry| {
            let changed = envs.contains(&runner.name) || paths.contains(&runner.account);
            changed
                && !started.contains(&runner.name)
                && runner.should_run()
                && !runner.needs_someone()
        };
        let old: Vec<_> = all.iter().filter(old).map(|old| &*old.name).collect();
        (!old.is_empty()).then(|| {
            format!(
                "A changed `PATH` and changed variables apply the next time Fartlek starts a runner. \
                 To do that now, run `fartlek restart {}`.",
                old.join(" ")
            )
        })
    }
}

/// Why nothing else is done if the storage root was not chosen.
fn not_begun() -> Failure {
    Failure {
        exit: Exit::CommandFailed,
        what: "make the other changes".to_owned(),
        why: "the storage root has to be the one in the file first".to_owned(),
        next: "None of them was begun.".to_owned(),
    }
}

/// The runner that a change creates.
fn registers(change: &Change) -> Option<&Runner> {
    match change {
        Change::CreateRunner(runner) | Change::ReplaceRunner { runner, .. } => Some(runner),
        _ => None,
    }
}

/// Why a runner is not created or replaced, if its account was not made.
fn without(runner: &Runner, not_made: &BTreeSet<AccountName>) -> Option<Failure> {
    let (name, account) = (runner.identity.name(), runner.identity.account());
    not_made.contains(account).then(|| Failure {
        exit: Exit::CommandFailed,
        what: format!("create the runner `{name}`"),
        why: format!("its account `{account}` was not made"),
        next: "Nothing was done to the runner. Put the account right first.".to_owned(),
    })
}
