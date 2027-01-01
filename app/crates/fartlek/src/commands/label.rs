//! `fartlek label <name…>`
//!
//! A runner's labels are in two places: on GitHub, which goes by them, and in the daemon's record,
//! which a repair registers the runner with. The daemon cannot ask GitHub anything (D-007), so GitHub
//! gets them from here, and the daemon after that. So the record never claims labels that GitHub
//! refused, and whoever compares it with what is wanted sees that something is left to do.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use clap::{ArgGroup, Args};
use fartlek_api::runners::v1::SetRunnerLabelsRequest;
use fartlek_api::runners::v1::runners_service_client::RunnersServiceClient;
use fartlek_core::runner::{Label, Run, Settings};
use fartlek_github::Listed;
use serde::Serialize;

use crate::accounts::answer;
use crate::ask::{Change, DryRunArgs, show_changes};
use crate::daemon::{self, Client};
use crate::failure::{Exit, Failure};
use crate::github::{self, Connection};
use crate::operation::{all_done, tally};
use crate::output::{Output, ResultArgs};
use crate::registration::Registration;
use crate::runners::{self, Entry, NOBODY, NamesArgs};
use crate::table::printable;

#[derive(Args)]
#[command(group = ArgGroup::new("change").args(["labels", "clear"]).required(true))]
pub struct LabelArgs {
    #[command(flatten)]
    names: NamesArgs,

    /// The labels, in place of the ones that were chosen before. The ones that GitHub's runner adds
    /// by itself stay.
    #[arg(long, value_delimiter = ',', value_name = "LABEL,…")]
    labels: Vec<String>,

    /// Take away all labels that were chosen.
    #[arg(long)]
    clear: bool,

    #[command(flatten)]
    dry_run: DryRunArgs,

    #[command(flatten)]
    result: ResultArgs,
}

/// The runners whose labels were set, as they are now.
#[derive(Serialize)]
struct Labelled {
    runners: Vec<Entry>,
}

/// What it does, as long as nobody knows whose names were given.
const WHAT: &str = "set the labels of runners";

pub async fn run(output: &Output, socket: Option<&Path>, args: &LabelArgs) -> Result<(), Failure> {
    let wanted = Settings::new(args.labels.iter().map(String::as_str), [], Run::Stopped);
    let wanted = wanted.map_err(|invalid| Failure::invalid(WHAT, invalid))?;

    let client = daemon::connect(output, socket).await?;
    let all = runners::list(&client).await?;
    let names = args.names.pick(&all)?;
    if names.is_empty() {
        if args.dry_run.dry_run {
            return show_changes(output, &args.result, &[]);
        }
        let nobody = Labelled { runners: vec![] };
        return output.outcome(&args.result, &nobody, NOBODY);
    }
    let what = match &names[..] {
        [name] => labelling(name),
        names => format!("set the labels of {} runners", names.len()),
    };
    // Nothing happens to one if another cannot be done (CLI-15).
    for name in &names {
        record(&client, runners::named(&all, name)?, &wanted, true).await?;
    }
    let all_linux = all
        .iter()
        .all(|runner| runner.linux || !names.contains(&runner.name));
    let labeller = Labeller {
        connection: match all_linux {
            true => None,
            false => Some(github::connect(output, Some(&client), &what).await?),
        },
        output,
        client: &client,
        wanted,
    };
    let mut looks = vec![];
    for name in &names {
        looks.push(labeller.look(runners::named(&all, name)?).await?);
    }
    if args.dry_run.dry_run {
        let changes: Vec<_> = looks.iter().map(|look| labeller.change(look)).collect();
        return show_changes(output, &args.result, &changes);
    }

    let (mut done, mut failures) = (vec![], vec![]);
    for look in &looks {
        match labeller.set(look).await {
            Ok(runner) => done.push(runner),
            Err(failure) => failures.push(failure),
        }
    }
    if !done.is_empty() || args.result.is_json() {
        let done = Labelled { runners: done };
        output.page(&args.result, &done, |_| {
            let line = |runner: &Entry| {
                let labels = labels(&runner.labels);
                printable(&format!("`{}` has {labels} now.", runner.name)) + "\n"
            };
            let mut page: String = done.runners.iter().map(line).collect();
            if looks.len() > 1 {
                page += &tally("changed", done.runners.len(), failures.len());
                page.push('\n');
            }
            page
        })?;
    }
    all_done(output, "set the labels of", looks.len(), failures)
}

/// Sets the labels of one runner as `fartlek label <name>` does.
pub async fn set(
    output: &Output,
    client: &Client,
    name: &str,
    labels: &BTreeSet<Label>,
) -> Result<(), Failure> {
    let wanted = Settings {
        labels: labels.clone(),
        env: BTreeMap::new(),
        run: Run::Stopped,
        machine: Default::default(),
    };
    set_wanted(output, client, name, wanted).await.map(drop)
}

/// Sets the labels of one runner, for the terminal interface. That GitHub does not have them now is a
/// failure here, because nobody would see a warning.
pub async fn set_one(
    output: &Output,
    client: &Client,
    name: &str,
    labels: &[String],
) -> Result<(), Failure> {
    let wanted = Settings::new(labels.iter().map(String::as_str), [], Run::Stopped);
    let wanted = wanted.map_err(|invalid| Failure::invalid(&labelling(name), invalid))?;
    let (runner, listed) = set_wanted(output, client, name, wanted).await?;
    let target = &runner.target;
    let why = match listed {
        _ if runner.linux => return Ok(()),
        Some(Listed::Own(_)) => return Ok(()),
        Some(Listed::Another) => format!(
            "the runner that GitHub lists as `{name}` for {target} was registered by something else"
        ),
        None => format!("GitHub does not list it for {target}"),
    };
    Err(Failure {
        exit: Exit::CommandFailed,
        what: format!("give the runner `{name}` its labels on GitHub"),
        why,
        next: recorded_only(name),
    })
}

/// Sets the labels of one runner. Returns the runner as it is then, and what GitHub lists by its name.
async fn set_wanted(
    output: &Output,
    client: &Client,
    name: &str,
    wanted: Settings,
) -> Result<(Entry, Option<Listed>), Failure> {
    let all = runners::list(client).await?;
    let runner = runners::named(&all, name)?;
    record(client, runner, &wanted, true).await?;
    let labeller = Labeller {
        connection: match runner.linux {
            true => None,
            false => Some(github::connect(output, Some(client), &labelling(name)).await?),
        },
        output,
        client,
        wanted,
    };
    let look = labeller.look(runner).await?;
    let runner = labeller.set(&look).await?;
    Ok((runner, look.listed))
}

fn labelling(name: &str) -> String {
    format!("set the labels of the runner `{name}`")
}

/// What becomes of labels that GitHub does not have now.
fn recorded_only(name: &str) -> String {
    format!(
        "The labels are recorded, and GitHub gets them when the runner is registered again, which \
         `fartlek repair {name}` does."
    )
}

/// These labels, in words.
fn labels(labels: &[String]) -> String {
    match labels {
        [] => "no labels of its own".to_owned(),
        [label] => format!("the label `{label}`"),
        labels => format!("the labels `{}`", labels.join("`, `")),
    }
}

/// Has the daemon record the labels, or only say whether it would. Returns the runner as it is
/// recorded then.
async fn record(
    client: &Client,
    runner: &Entry,
    wanted: &Settings,
    dry_run: bool,
) -> Result<Entry, Failure> {
    let request = SetRunnerLabelsRequest {
        name: runner.name.clone(),
        labels: wanted.labels.iter().map(ToString::to_string).collect(),
        registrations: runner.registrations,
        dry_run,
    };
    let mut daemon = RunnersServiceClient::new(client.channel.clone());
    let set = answer(&labelling(&runner.name), daemon.set_runner_labels(request)).await?;
    let runner = set.runner.unwrap_or_default();
    Ok(Entry::new(runner))
}

/// What was seen of a runner, first here and then on GitHub.
struct Look<'a> {
    runner: &'a Entry,
    registration: Registration,
    listed: Option<Listed>,
}

struct Labeller<'a> {
    output: &'a Output,
    client: &'a Client,
    /// `None` if they are all Linux runners, whose next machines are registered with the labels that are
    /// recorded (LNX-5).
    connection: Option<Connection>,
    wanted: Settings,
}

impl Labeller<'_> {
    async fn look<'a>(&self, runner: &'a Entry) -> Result<Look<'a>, Failure> {
        let what = labelling(&runner.name);
        let registration = Registration::of(runner, &what)?;
        let listed = match &self.connection {
            Some(connection) if !runner.linux => registration.find(connection, &what).await?,
            _ => None,
        };
        Ok(Look {
            runner,
            registration,
            listed,
        })
    }

    /// Has GitHub change the labels, and then the daemon record them. Doing it again puts right
    /// whatever kept it from being done to the end.
    async fn set(&self, look: &Look<'_>) -> Result<Entry, Failure> {
        let Look {
            runner,
            registration,
            listed,
        } = look;
        let what = labelling(&runner.name);
        if let (Some(Listed::Own(id)), Some(connection)) = (listed, &self.connection) {
            self.output
                .detail(&format!("Giving `{}` its labels on GitHub.", runner.name));
            let labels = &self.wanted.labels;
            let set = registration.set_labels(connection, &what, *id, labels);
            set.await?;
        }
        let recorded = record(self.client, runner, &self.wanted, false).await;
        let recorded = recorded.map_err(|mut failure| {
            if let Some(Listed::Own(_)) = listed {
                failure.next += " GitHub has the new labels already, and Fartlek has not recorded \
                                 them. Running the command again puts that right.";
            }
            failure
        })?;
        self.warn_if_not_on_github(look);
        Ok(recorded)
    }

    /// What it would do.
    fn change(&self, look: &Look<'_>) -> Change {
        let wanted: Vec<_> = self.wanted.labels.iter().map(ToString::to_string).collect();
        let wanted = labels(&wanted);
        let step = match look.listed {
            Some(Listed::Own(_)) => {
                format!("give it {wanted} on GitHub, in place of the ones chosen before")
            }
            _ if look.runner.linux => {
                format!("give {wanted} to each of its machines, from the next one on")
            }
            _ => format!("record {wanted}, which GitHub gets when the runner is registered again"),
        };
        Change {
            what: labelling(&look.runner.name),
            steps: vec![step],
        }
    }

    /// Says that GitHub heard nothing of the labels, if it has no registration of this runner.
    fn warn_if_not_on_github(&self, look: &Look<'_>) {
        let Entry { name, target, .. } = look.runner;
        if look.runner.linux {
            return;
        }
        let why = match look.listed {
            Some(Listed::Own(_)) => return,
            Some(Listed::Another) => format!(
                "The runner that GitHub lists as `{name}` for {target} was left alone, because \
                 something else registered it."
            ),
            None => format!("GitHub does not list `{name}` for {target}."),
        };
        self.output.warn(&format!("{why} {}", recorded_only(name)));
    }
}
