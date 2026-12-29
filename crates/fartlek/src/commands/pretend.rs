//! `fartlek pretend <name>`, which is hidden: an operation that does nothing, to try
//! following one on a simulated daemon.

use std::path::Path;

use clap::Args;
use fartlek_api::simulation::v1::StartPretendOperationRequest;
use fartlek_api::simulation::v1::simulation_service_client::SimulationServiceClient;

use crate::daemon;
use crate::failure::{Exit, Failure};
use crate::operation::{self, WaitArgs};
use crate::output::{Output, ResultArgs};

#[derive(Args)]
pub struct PretendArgs {
    /// The pretend thing to change.
    name: String,

    /// How long each step takes, in milliseconds.
    #[arg(long, default_value_t = 500, value_name = "MILLISECONDS")]
    step_time: u32,

    /// The step that fails.
    #[arg(
        long,
        default_value = "",
        hide_default_value = true,
        value_name = "STEP"
    )]
    fail_at: String,

    #[command(flatten)]
    wait: WaitArgs,

    #[command(flatten)]
    result: ResultArgs,
}

pub async fn run(
    output: &Output,
    socket: Option<&Path>,
    args: &PretendArgs,
) -> Result<(), Failure> {
    const WHAT: &str = "start a pretend operation";
    let client = daemon::connect(output, socket).await?;
    if !client.info.simulated {
        return Err(Failure {
            exit: Exit::CommandFailed,
            what: WHAT.to_owned(),
            why: "this daemon manages a real machine".to_owned(),
            next: "Start a pretend machine with \
                   `fartlek daemon run --simulate --dir <directory>`, and name its socket with \
                   `--socket <directory>/daemon.sock`."
                .to_owned(),
        });
    }
    let mut simulation = SimulationServiceClient::new(client.channel.clone());
    let request = StartPretendOperationRequest {
        name: args.name.clone(),
        step_milliseconds: args.step_time,
        fail_at: args.fail_at.clone(),
        ..Default::default()
    };
    let start = async {
        let answer = simulation.start_pretend_operation(request).await?;
        Ok(answer.into_inner().operation_id)
    };
    operation::run(output, &client, &args.wait, &args.result, WHAT, start).await
}
