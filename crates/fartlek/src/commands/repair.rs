//! `fartlek repair <name…>`

use std::path::Path;
use std::time::Duration;

use clap::Args;
use fartlek_api::runners::v1::runners_service_client::RunnersServiceClient;
use fartlek_api::runners::v1::{RepairRunnerRequest, Secret};
use fartlek_core::{Repository, Target};

use crate::ask::{AskArgs, Change, DryRunArgs, confirm_changes, show_changes};
use crate::daemon::{self, Client};
use crate::failure::{Exit, Failure};
use crate::github::{self, Connection};
use crate::operation::{self, WaitArgs};
use crate::output::{Output, ResultArgs};
use crate::runners::{self, Entry};

/// How long the daemon gets to say whether a runner can be repaired.
const PATIENCE: Duration = Duration::from_secs(10);

#[derive(Args)]
pub struct RepairArgs {
    /// The runners to repair.
    #[arg(required = true, value_name = "NAME")]
    names: Vec<String>,

    #[command(flatten)]
    dry_run: DryRunArgs,

    #[command(flatten)]
    ask: AskArgs,

    #[command(flatten)]
    wait: WaitArgs,

    #[command(flatten)]
    result: ResultArgs,
}

pub async fn run(output: &Output, socket: Option<&Path>, args: &RepairArgs) -> Result<(), Failure> {
    let client = daemon::connect(output, socket).await?;
    let all = runners::list(&client).await?;
    let names = runners::all_named(&all, &args.names)?;
    let what = match &names[..] {
        [name] => repairing(name),
        names => format!("repair {} runners", names.len()),
    };
    // Nobody is asked about something that cannot be done.
    let mut changes = vec![];
    let mut repairs = vec![];
    for name in &names {
        check(&client, name).await?;
        let runner = runners::named(&all, name)?;
        repairs.push((name, repository_of(runner)?));
        changes.push(change(runner));
    }
    let connection = github::connect(output, Some(&client), &what).await?;
    for (name, repository) in &mut repairs {
        let checked = connection.github.check(repository).await;
        checked.map_err(|error| connection.failure(&repairing(name), &error))?;
    }
    if args.dry_run.dry_run {
        return show_changes(output, &args.result, &changes);
    }
    confirm_changes(output, &args.ask, &what, &changes)?;

    let starts = repairs
        .iter()
        .map(|(name, repository)| start(&client, &connection, name, repository));
    let (wait, result) = (&args.wait, &args.result);
    let ended = operation::run_each(output, &client, wait, result, "repair", starts).await;
    let warned = runners::warn_of_blocked(output, &client, &names).await;
    ended.and(warned)
}

fn repairing(name: &str) -> String {
    format!("repair the runner `{name}`")
}

/// Has the daemon say whether it would repair a runner now.
async fn check(client: &Client, name: &str) -> Result<(), Failure> {
    let what = repairing(name);
    let request = RepairRunnerRequest {
        name: name.to_owned(),
        registration_token: None,
        dry_run: true,
    };
    let mut daemon = RunnersServiceClient::new(client.channel.clone());
    let checked = tokio::time::timeout(PATIENCE, daemon.repair_runner(request)).await;
    let checked = checked.map_err(|_| daemon::no_answer(&what, PATIENCE))?;
    checked.map_err(|status| daemon::failure(&what, &status))?;
    Ok(())
}

/// Gets a token and starts the repair right after (GH-23).
async fn start(
    client: &Client,
    connection: &Connection,
    name: &str,
    repository: &Repository,
) -> Result<u64, Failure> {
    let what = repairing(name);
    let token = connection.github.registration_token(repository).await;
    let token = token.map_err(|error| connection.failure(&what, &error))?;
    let request = RepairRunnerRequest {
        name: name.to_owned(),
        registration_token: Some(Secret {
            value: token.expose().to_owned(),
        }),
        dry_run: false,
    };
    let mut daemon = RunnersServiceClient::new(client.channel.clone());
    let start = async move {
        let answer = daemon.repair_runner(request).await?;
        Ok(answer.into_inner().operation_id)
    };
    operation::started(what, start).await
}

fn repository_of(runner: &Entry) -> Result<Repository, Failure> {
    match Target::parse(&runner.target) {
        Ok(Target::Repository(repository)) => Ok(repository),
        _ => Err(Failure {
            exit: Exit::CommandFailed,
            what: repairing(&runner.name),
            why: format!(
                "`{}` is no repository, and this version of Fartlek registers runners only with \
                 repositories",
                runner.target
            ),
            next: format!(
                "To remove it from this machine, run `fartlek rm {} --local`.",
                runner.name
            ),
        }),
    }
}

/// What there is to agree to.
fn change(runner: &Entry) -> Change {
    let mut steps = vec![
        "delete its directory with all that its jobs left there, and install GitHub's runner anew"
            .to_owned(),
        format!(
            "register it with {} again, in place of any runner that has its name there",
            runner.target
        ),
    ];
    if runner.should_run() {
        steps.push("start it".to_owned());
    }
    Change {
        what: repairing(&runner.name),
        steps,
    }
}
