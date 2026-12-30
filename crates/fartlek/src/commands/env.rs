//! `fartlek env <name…>`

use std::collections::BTreeMap;
use std::path::Path;

use clap::Args;
use fartlek_api::runners::v1::SetRunnerEnvRequest;
use fartlek_api::runners::v1::runners_service_client::RunnersServiceClient;
use fartlek_core::runner::{EnvName, Run, Settings};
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

/// What is to happen to the variables of each runner.
struct Changes {
    set: BTreeMap<EnvName, String>,
    unset: Vec<EnvName>,
    clear: bool,
}

pub async fn run(output: &Output, socket: Option<&Path>, args: &EnvArgs) -> Result<(), Failure> {
    // No runner's name has a `=` in it.
    let (set, names): (Vec<_>, Vec<_>) = args.names.iter().partition(|arg| arg.contains('='));
    let names: Vec<String> = names.into_iter().cloned().collect();
    // Nobody knows yet whose names these are.
    const WHAT: &str = "set the variables of runners";
    let changes = Changes::new(WHAT, &set, args)?;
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
    if names.is_empty() && (changes.is_empty() || !args.dry_run.dry_run) {
        let nothing = if changes.is_empty() {
            NO_RUNNERS
        } else {
            NOBODY
        };
        return output.outcome(&args.result, &Shown { runners: vec![] }, nothing);
    }
    if changes.is_empty() {
        // In the order in which they were named.
        all.retain(|runner| names.contains(&runner.name));
        all.sort_by_key(|runner| names.iter().position(|name| *name == runner.name));
        return show(output, &args.result, all, None);
    }
    if args.dry_run.dry_run {
        let mut would = vec![];
        for name in &names {
            would.push(changes.of(runners::named(&all, name)?));
        }
        return show_changes(output, &args.result, &would);
    }

    let (mut done, mut failures) = (vec![], vec![]);
    for name in &names {
        let env = changes.applied_to(&runners::named(&all, name)?.env);
        match set_env(&client, name, env).await {
            Ok(runner) => done.push(runner),
            Err(failure) => failures.push(failure),
        }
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
    env: BTreeMap<String, String>,
) -> Result<Entry, Failure> {
    let request = SetRunnerEnvRequest {
        name: name.to_owned(),
        env: env.into_iter().collect(),
    };
    let mut daemon = RunnersServiceClient::new(client.channel.clone());
    let set = answer(&setting(name), daemon.set_runner_env(request)).await?;
    let runner = set.runner.unwrap_or_default();
    Ok(Entry::new(runner))
}

impl Changes {
    /// Checks what was given as the daemon will (RUN-4). `what` completes "Could not …".
    fn new(what: &str, set: &[&String], args: &EnvArgs) -> Result<Self, Failure> {
        let set = set.iter().filter_map(|variable| variable.split_once('='));
        let set = Settings::new([], set, Run::Stopped);
        let set = set.map_err(|invalid| Failure::invalid(what, invalid))?.env;
        let unset = args.unset.iter().map(|name| EnvName::parse(name));
        let unset = unset.collect::<Result<Vec<_>, _>>();
        let unset = unset.map_err(|invalid| Failure::invalid(what, invalid))?;
        if let Some(both) = unset.iter().find(|name| set.contains_key(name)) {
            return Err(Failure {
                exit: Exit::WrongCommandLine,
                what: what.to_owned(),
                why: format!("`{both}` is to be both set and taken away"),
                next: "Leave out one of the two.".to_owned(),
            });
        }
        Ok(Self {
            set,
            unset,
            clear: args.clear,
        })
    }

    fn is_empty(&self) -> bool {
        self.set.is_empty() && self.unset.is_empty() && !self.clear
    }

    fn removes(&self, name: &str) -> bool {
        let is_set = self.set.keys().any(|set| set.as_str() == name);
        !is_set && (self.clear || self.unset.iter().any(|unset| unset.as_str() == name))
    }

    /// The daemon replaces all variables, so the ones that stay are sent too.
    fn applied_to(&self, env: &BTreeMap<String, String>) -> BTreeMap<String, String> {
        let mut env = env.clone();
        env.retain(|name, _| !self.removes(name));
        let set = self.set.iter();
        env.extend(set.map(|(name, value)| (name.to_string(), value.clone())));
        env
    }

    /// What it would do to a runner.
    fn of(&self, runner: &Entry) -> Change {
        let mut steps = vec![];
        if !self.set.is_empty() {
            steps.push(format!(
                "set {}",
                named(self.set.keys().map(EnvName::as_str))
            ));
        }
        let removed = runner.env.keys().filter(|name| self.removes(name));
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
}
