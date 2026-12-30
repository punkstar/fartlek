//! `fartlek start <name…>`, `fartlek stop <name…>` and `fartlek restart <name…>`

use std::path::Path;
use std::time::Duration;

use clap::Args;
use fartlek_api::runners::v1::runners_service_client::RunnersServiceClient;
use fartlek_api::runners::v1::{RestartRunnerRequest, StartRunnerRequest, StopRunnerRequest};
use fartlek_core::parse_duration;
use tonic::Status;
use tonic::transport::Channel;

use crate::ask::{Change, DryRunArgs, show_changes};
use crate::daemon;
use crate::failure::Failure;
use crate::operation::{self, WaitArgs};
use crate::output::{Output, ResultArgs};
use crate::runners::{self, Entry, NOBODY, NamesArgs};

#[derive(Args)]
pub struct StartArgs {
    #[command(flatten)]
    names: NamesArgs,

    #[command(flatten)]
    dry_run: DryRunArgs,

    #[command(flatten)]
    wait: WaitArgs,

    #[command(flatten)]
    result: ResultArgs,
}

#[derive(Args)]
pub struct StopArgs {
    #[command(flatten)]
    names: NamesArgs,

    #[command(flatten)]
    when: WhenArgs,

    #[command(flatten)]
    dry_run: DryRunArgs,

    #[command(flatten)]
    wait: WaitArgs,

    #[command(flatten)]
    result: ResultArgs,
}

#[derive(Args)]
pub struct RestartArgs {
    #[command(flatten)]
    names: NamesArgs,

    #[command(flatten)]
    when: WhenArgs,

    #[command(flatten)]
    dry_run: DryRunArgs,

    #[command(flatten)]
    wait: WaitArgs,

    #[command(flatten)]
    result: ResultArgs,
}

/// When a runner that runs a job is stopped.
#[derive(Args)]
struct WhenArgs {
    /// Stop at once, and cancel the jobs that are running.
    #[arg(long)]
    now: bool,

    /// How long to wait for a job to end, such as `90s` or `1h30m`. A runner whose job takes longer
    /// is not stopped. Without this, it is 6 hours.
    #[arg(long, value_name = "DURATION", value_parser = duration, conflicts_with = "now")]
    timeout: Option<Duration>,
}

impl WhenArgs {
    /// As the daemon wants it.
    fn timeout(&self) -> Option<prost_types::Duration> {
        let seconds = |timeout: Duration| i64::try_from(timeout.as_secs()).unwrap_or(i64::MAX);
        self.timeout.map(|timeout| prost_types::Duration {
            seconds: seconds(timeout),
            nanos: 0,
        })
    }
}

impl WhenArgs {
    /// What stopping a runner means for the job that it runs now.
    fn steps(&self, runner: &Entry) -> Vec<String> {
        let waits = || match &runner.job {
            Some(job) => format!("wait for its job `{job}` to end first"),
            None => "wait until it says that it runs no job: part of what it printed was missed"
                .to_owned(),
        };
        let step = match self.now {
            true => runner.cancels(),
            false => runner.is_busy().then(waits),
        };
        step.into_iter().collect()
    }
}

fn duration(text: &str) -> Result<Duration, String> {
    let duration = parse_duration(text);
    duration.ok_or_else(|| "write a duration such as `90s` or `1h30m`".to_owned())
}

pub async fn start(
    output: &Output,
    socket: Option<&Path>,
    args: &StartArgs,
) -> Result<(), Failure> {
    let client = daemon::connect(output, socket).await?;
    let all = runners::list(&client).await?;
    let names = args.names.pick(&all)?;
    if names.is_empty() && !args.dry_run.dry_run {
        return operation::nothing_to_do(output, &args.result, NOBODY);
    }
    let request = |name: &String, dry_run| StartRunnerRequest {
        name: name.clone(),
        dry_run,
    };
    if args.dry_run.dry_run {
        let steps = |_: &Entry| vec![];
        let check = |name: &String| start_one(client.channel.clone(), request(name, true));
        return would(output, &args.result, &all, &names, "start", steps, check).await;
    }
    let starts = names.iter().map(|name| {
        let start = start_one(client.channel.clone(), request(name, false));
        operation::started(format!("start the runner `{name}`"), start)
    });
    let ended =
        operation::run_each(output, &client, &args.wait, &args.result, "start", starts).await;
    let warned = runners::warn_of_blocked(output, &client, &names).await;
    ended.and(warned)
}

pub async fn stop(output: &Output, socket: Option<&Path>, args: &StopArgs) -> Result<(), Failure> {
    let client = daemon::connect(output, socket).await?;
    let all = runners::list(&client).await?;
    let mut names = args.names.pick(&all)?;
    if names.is_empty() && !args.dry_run.dry_run {
        return operation::nothing_to_do(output, &args.result, NOBODY);
    }
    // One that was named only together with others need not be one that can be stopped (CLI-30).
    names.retain(|name| {
        let failed = all.iter().any(|one| one.name == *name && one.has_failed());
        let leave = failed && !args.names.names_alone(name);
        if leave {
            output.detail(&format!(
                "Leaving `{name}` alone, because it has failed, and nothing of it runs."
            ));
        }
        !leave
    });
    if names.is_empty() && !args.dry_run.dry_run {
        let why = "None of these runners has to be stopped, because all of them have failed. \
                   `fartlek ls` shows how they are.";
        return operation::nothing_to_do(output, &args.result, why);
    }
    let request = |name: &String, dry_run| StopRunnerRequest {
        name: name.clone(),
        now: args.when.now,
        timeout: args.when.timeout(),
        dry_run,
    };
    if args.dry_run.dry_run {
        let steps = |runner: &Entry| args.when.steps(runner);
        let check = |name: &String| stop_one(client.channel.clone(), request(name, true));
        return would(output, &args.result, &all, &names, "stop", steps, check).await;
    }
    let stops = names.iter().map(|name| {
        let stop = stop_one(client.channel.clone(), request(name, false));
        operation::started(format!("stop the runner `{name}`"), stop)
    });
    operation::run_each(output, &client, &args.wait, &args.result, "stop", stops).await
}

pub async fn restart(
    output: &Output,
    socket: Option<&Path>,
    args: &RestartArgs,
) -> Result<(), Failure> {
    let client = daemon::connect(output, socket).await?;
    let all = runners::list(&client).await?;
    let names = args.names.pick(&all)?;
    if names.is_empty() && !args.dry_run.dry_run {
        return operation::nothing_to_do(output, &args.result, NOBODY);
    }
    let request = |name: &String, dry_run| RestartRunnerRequest {
        name: name.clone(),
        now: args.when.now,
        timeout: args.when.timeout(),
        dry_run,
    };
    if args.dry_run.dry_run {
        let steps = |runner: &Entry| args.when.steps(runner);
        let check = |name: &String| restart_one(client.channel.clone(), request(name, true));
        return would(output, &args.result, &all, &names, "restart", steps, check).await;
    }
    let restarts = names.iter().map(|name| {
        let restart = restart_one(client.channel.clone(), request(name, false));
        operation::started(format!("restart the runner `{name}`"), restart)
    });
    let (wait, result) = (&args.wait, &args.result);
    let ended = operation::run_each(output, &client, wait, result, "restart", restarts).await;
    let warned = runners::warn_of_blocked(output, &client, &names).await;
    ended.and(warned)
}

pub async fn start_one(channel: Channel, request: StartRunnerRequest) -> Result<u64, Status> {
    let mut daemon = RunnersServiceClient::new(channel);
    let answer = daemon.start_runner(request).await?;
    Ok(answer.into_inner().operation_id)
}

pub async fn stop_one(channel: Channel, request: StopRunnerRequest) -> Result<u64, Status> {
    let mut daemon = RunnersServiceClient::new(channel);
    let answer = daemon.stop_runner(request).await?;
    Ok(answer.into_inner().operation_id)
}

pub async fn restart_one(channel: Channel, request: RestartRunnerRequest) -> Result<u64, Status> {
    let mut daemon = RunnersServiceClient::new(channel);
    let answer = daemon.restart_runner(request).await?;
    Ok(answer.into_inner().operation_id)
}

/// Shows what a command would do to each of these runners, if the daemon says that it could (CLI-22).
async fn would<C>(
    output: &Output,
    result: &ResultArgs,
    all: &[Entry],
    names: &[String],
    verb: &str,
    steps: impl Fn(&Entry) -> Vec<String>,
    check: impl Fn(&String) -> C,
) -> Result<(), Failure>
where
    C: Future<Output = Result<u64, Status>>,
{
    let mut changes = vec![];
    for name in names {
        let what = format!("{verb} the runner `{name}`");
        operation::started(what.clone(), check(name)).await?;
        let steps = steps(runners::named(all, name)?);
        changes.push(Change { what, steps });
    }
    show_changes(output, result, &changes)
}
