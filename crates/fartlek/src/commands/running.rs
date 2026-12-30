//! `fartlek start <name…>` and `fartlek stop <name…>`

use std::path::Path;

use clap::Args;
use fartlek_api::runners::v1::runners_service_client::RunnersServiceClient;
use fartlek_api::runners::v1::{StartRunnerRequest, StopRunnerRequest};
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

    /// Cancel the jobs that they are running. For now, that is always so.
    #[arg(long)]
    now: bool,

    #[command(flatten)]
    wait: WaitArgs,

    #[command(flatten)]
    result: ResultArgs,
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
    if !args.now {
        // Until F-018.
        output.warn(
            "Stopping at once, because this version of Fartlek cannot wait for a job to end yet. \
             A job that is running is cancelled.",
        );
    }
    let stops = names.iter().map(|name| {
        let stop = stop_one(client.channel.clone(), name.clone());
        (format!("stop the runner `{name}`"), stop)
    });
    operation::run_each(output, &client, &args.wait, &args.result, "stop", stops).await
}

async fn start_one(channel: Channel, name: String) -> Result<u64, Status> {
    let request = StartRunnerRequest { name };
    let mut daemon = RunnersServiceClient::new(channel);
    let answer = daemon.start_runner(request).await?;
    Ok(answer.into_inner().operation_id)
}

async fn stop_one(channel: Channel, name: String) -> Result<u64, Status> {
    let request = StopRunnerRequest { name, now: true };
    let mut daemon = RunnersServiceClient::new(channel);
    let answer = daemon.stop_runner(request).await?;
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
