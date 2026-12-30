//! `fartlek env <name…>`

use std::collections::BTreeMap;
use std::path::Path;

use clap::Args;
use fartlek_api::runners::v1::ChangeRunnerEnvRequest;
use fartlek_api::runners::v1::runners_service_client::RunnersServiceClient;
use fartlek_core::runner::{EnvChange, EnvName};
use serde::Serialize;

use crate::accounts::answer;
use crate::ask::{Change, DryRunArgs, show_changes};
use crate::daemon::{self, Client};
use crate::failure::{Exit, Failure};
use crate::operation::{all_done, tally};
use crate::output::{Output, ResultArgs};
use crate::runners::{self, Entry, NO_RUNNERS, NOBODY, NamesArgs};
use crate::table::printable;

#[derive(Args)]
pub struct EnvArgs {
    /// The runners, and the variables to set for them. The name of several that were added together
    /// stands for all of them. Without a variable, `--unset` or `--clear`, shows the ones they have.
    #[arg(required_unless_present = "all", value_name = "NAME|KEY=VALUE")]
    names: Vec<String>,

    /// Every runner of this machine.
    #[arg(long)]
    all: bool,

    /// Take away this variable. Can be given more than once.
    #[arg(long, value_name = "KEY", conflicts_with = "clear")]
    unset: Vec<String>,

    /// Take away all variables but the ones that are set here.
    #[arg(long)]
    clear: bool,

    #[command(flatten)]
    dry_run: DryRunArgs,

    #[command(flatten)]
    result: ResultArgs,
}

/// The runners that were named, as they are now. What their variables hold is in here, and never in
/// the text for people: it may be something that is not for everyone to see.
#[derive(Serialize)]
struct Shown {
    runners: Vec<Entry>,
}

pub async fn run(output: &Output, socket: Option<&Path>, args: &EnvArgs) -> Result<(), Failure> {
    // No runner's name has a `=` in it.
    let (set, names): (Vec<_>, Vec<_>) = args.names.iter().partition(|arg| arg.contains('='));
    let names: Vec<String> = names.into_iter().cloned().collect();
    // Nobody knows yet whose names these are.
    const WHAT: &str = "set the variables of runners";
    let set = set.iter().filter_map(|variable| variable.split_once('='));
    let unset = args.unset.iter().map(String::as_str);
    // As the daemon will check it (RUN-4).
    let change = EnvChange::new(set, unset, args.clear);
    let change = change.map_err(|invalid| Failure::invalid(WHAT, invalid))?;
    // The other commands leave this to clap, which does not know a name from a variable.
    if let (true, Some(name)) = (args.all, names.first()) {
        return Err(Failure {
            exit: Exit::WrongCommandLine,
            what: WHAT.to_owned(),
            why: format!(
                "`--all` stands for every runner, and `{}` was named as well",
                name.escape_default()
            ),
            next: "Leave out one of the two.".to_owned(),
        });
    }
    if names.is_empty() && !args.all {
        return Err(Failure {
            exit: Exit::WrongCommandLine,
            what: WHAT.to_owned(),
            why: "no runner was named".to_owned(),
            next: "Name one before the variables, as in `fartlek env <name> KEY=VALUE`.".to_owned(),
        });
    }

    let client = daemon::connect(output, socket).await?;
    let mut all = runners::list(&client).await?;
    let names = NamesArgs::new(names, args.all).pick(&all)?;
    if names.is_empty() && (change.is_empty() || !args.dry_run.dry_run) {
        let nothing = if change.is_empty() {
            NO_RUNNERS
        } else {
            NOBODY
        };
        return output.outcome(&args.result, &Shown { runners: vec![] }, nothing);
    }
    if change.is_empty() {
        // In the order in which they were named.
        all.retain(|runner| names.contains(&runner.name));
        all.sort_by_key(|runner| names.iter().position(|name| *name == runner.name));
        return show(output, &args.result, all, None);
    }
    let dry_run = args.dry_run.dry_run;
    let (mut done, mut failures) = (vec![], vec![]);
    for name in &names {
        match change_env(&client, name, &change, dry_run).await {
            Ok(runner) => done.push(runner),
            Err(failure) => failures.push(failure),
        }
    }
    if dry_run {
        if !done.is_empty() || failures.is_empty() || args.result.is_json() {
            let changes: Vec<_> = done.iter().map(|runner| would(&change, runner)).collect();
            show_changes(output, &args.result, &changes)?;
        }
        return all_done(output, "set the variables of", names.len(), failures);
    }
    if !done.is_empty() || args.result.is_json() {
        let sum = tally("changed", done.len(), failures.len());
        let sum = if names.len() > 1 { sum } else { String::new() };
        show(output, &args.result, done, Some(&sum))?;
    }
    all_done(output, "set the variables of", names.len(), failures)
}

fn setting(name: &str) -> String {
    format!("set the variables of the runner `{name}`")
}

/// `changed` sums up what was changed, if anything was. It is empty for one runner alone.
fn show(
    output: &Output,
    result: &ResultArgs,
    runners: Vec<Entry>,
    changed: Option<&str>,
) -> Result<(), Failure> {
    let shown = Shown { runners };
    let now = if changed.is_some() { " now" } else { "" };
    output.page(result, &shown, |_| {
        let line = |runner: &Entry| {
            let variables = named(runner.env.keys().map(String::as_str));
            format!("`{}` has {variables}{now}.", runner.name)
        };
        let mut lines: Vec<_> = shown.runners.iter().map(line).collect();
        if let Some(sum) = changed {
            lines.extend((!sum.is_empty()).then(|| sum.to_owned()));
            lines.push(runners::applies_at_start(&shown.runners));
        }
        lines.iter().map(|line| printable(line) + "\n").collect()
    })
}

/// These variables, in words.
fn named<'a>(names: impl Iterator<Item = &'a str>) -> String {
    match &names.collect::<Vec<_>>()[..] {
        [] => "no variables of its own".to_owned(),
        [name] => format!("the variable `{name}`"),
        names => format!("the variables `{}`", names.join("`, `")),
    }
}

/// Gives a runner these variables, in place of the ones it has.
pub async fn set_env(
    client: &Client,
    name: &str,
    env: &BTreeMap<EnvName, String>,
) -> Result<Entry, Failure> {
    let set = env.iter().map(|(name, value)| (name.as_str(), &**value));
    let change = EnvChange::new(set, [], true);
    let change = change.map_err(|invalid| Failure::invalid(&setting(name), invalid))?;
    change_env(client, name, &change, false).await
}

/// Has the daemon change the variables of a runner, or only say whether it would. Returns the runner
/// as it is recorded then.
async fn change_env(
    client: &Client,
    name: &str,
    change: &EnvChange,
    dry_run: bool,
) -> Result<Entry, Failure> {
    let set = change.set().iter();
    let request = ChangeRunnerEnvRequest {
        name: name.to_owned(),
        set: set
            .map(|(name, value)| (name.to_string(), value.clone()))
            .collect(),
        unset: change.unset().iter().map(ToString::to_string).collect(),
        clear: change.clears(),
        dry_run,
    };
    let mut daemon = RunnersServiceClient::new(client.channel.clone());
    let changed = answer(&setting(name), daemon.change_runner_env(request)).await?;
    let runner = changed.runner.unwrap_or_default();
    Ok(Entry::new(runner))
}

/// What a change would do to a runner.
fn would(change: &EnvChange, runner: &Entry) -> Change {
    let mut steps = vec![];
    if !change.set().is_empty() {
        let names = change.set().keys().map(EnvName::as_str);
        steps.push(format!("set {}", named(names)));
    }
    let removed = runner.env.keys().filter(|name| change.takes_away(name));
    let mut removed = removed.map(String::as_str).peekable();
    if removed.peek().is_some() {
        steps.push(format!("take away {}", named(removed)));
    }
    if steps.is_empty() {
        steps.push("leave them as they are".to_owned());
    }
    Change {
        what: setting(&runner.name),
        steps,
    }
}
