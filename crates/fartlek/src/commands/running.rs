//! `fartlek start <name…>`, `fartlek stop <name…>` and `fartlek restart <name…>`

use std::path::Path;
use std::time::Duration;

use clap::Args;
use fartlek_api::runners::v1::runners_service_client::RunnersServiceClient;
use fartlek_api::runners::v1::{RestartRunnerRequest, StartRunnerRequest, StopRunnerRequest};
use fartlek_core::parse_duration;
use tonic::Status;
use tonic::transport::Channel;

use crate::daemon;
use crate::failure::Failure;
use crate::operation::{self, WaitArgs};
use crate::output::{Output, ResultArgs};
use crate::runners;

#[derive(Args)]
pub struct StartArgs {
    /// The runners to start.
    #[arg(required = true, value_name = "NAME")]
    names: Vec<String>,

    #[command(flatten)]
    wait: WaitArgs,

    #[command(flatten)]
    result: ResultArgs,
}

#[derive(Args)]
pub struct StopArgs {
    /// The runners to stop.
    #[arg(required = true, value_name = "NAME")]
    names: Vec<String>,

    #[command(flatten)]
    when: WhenArgs,

    #[command(flatten)]
    wait: WaitArgs,

    #[command(flatten)]
    result: ResultArgs,
}

#[derive(Args)]
pub struct RestartArgs {
    /// The runners to stop and start again.
    #[arg(required = true, value_name = "NAME")]
    names: Vec<String>,

    #[command(flatten)]
    when: WhenArgs,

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
    let names = known(&runners::list(&client).await?, &args.names)?;
    let starts = names.iter().map(|name| {
        let start = start_one(client.channel.clone(), name.clone());
        (format!("start the runner `{name}`"), start)
    });
    let ended =
        operation::run_each(output, &client, &args.wait, &args.result, "start", starts).await;
    let warned = runners::warn_of_blocked(output, &client, &names).await;
    ended.and(warned)
}

pub async fn stop(output: &Output, socket: Option<&Path>, args: &StopArgs) -> Result<(), Failure> {
    let client = daemon::connect(output, socket).await?;
    let names = known(&runners::list(&client).await?, &args.names)?;
    let stops = names.iter().map(|name| {
        let request = StopRunnerRequest {
            name: name.clone(),
            now: args.when.now,
            timeout: args.when.timeout(),
        };
        let stop = stop_one(client.channel.clone(), request);
        (format!("stop the runner `{name}`"), stop)
    });
    operation::run_each(output, &client, &args.wait, &args.result, "stop", stops).await
}

pub async fn restart(
    output: &Output,
    socket: Option<&Path>,
    args: &RestartArgs,
) -> Result<(), Failure> {
    let client = daemon::connect(output, socket).await?;
    let names = known(&runners::list(&client).await?, &args.names)?;
    let restarts = names.iter().map(|name| {
        let request = RestartRunnerRequest {
            name: name.clone(),
            now: args.when.now,
            timeout: args.when.timeout(),
        };
        let restart = restart_one(client.channel.clone(), request);
        (format!("restart the runner `{name}`"), restart)
    });
    let (wait, result) = (&args.wait, &args.result);
    let ended = operation::run_each(output, &client, wait, result, "restart", restarts).await;
    let warned = runners::warn_of_blocked(output, &client, &names).await;
    ended.and(warned)
}

async fn start_one(channel: Channel, name: String) -> Result<u64, Status> {
    let request = StartRunnerRequest { name };
    let mut daemon = RunnersServiceClient::new(channel);
    let answer = daemon.start_runner(request).await?;
    Ok(answer.into_inner().operation_id)
}

async fn stop_one(channel: Channel, request: StopRunnerRequest) -> Result<u64, Status> {
    let mut daemon = RunnersServiceClient::new(channel);
    let answer = daemon.stop_runner(request).await?;
    Ok(answer.into_inner().operation_id)
}

async fn restart_one(channel: Channel, request: RestartRunnerRequest) -> Result<u64, Status> {
    let mut daemon = RunnersServiceClient::new(channel);
    let answer = daemon.restart_runner(request).await?;
    Ok(answer.into_inner().operation_id)
}

/// The names that were given, each once. All of them have to exist before anything happens to one.
fn known(all: &[runners::Entry], names: &[String]) -> Result<Vec<String>, Failure> {
    let mut known = vec![];
    for name in names {
        let name = &runners::named(all, name)?.name;
        if !known.contains(name) {
            known.push(name.clone());
        }
    }
    Ok(known)
}
