//! `fartlek pretend-volume away` and `back`, which are hidden: they unplug the volume with runners'
//! files on a pretend machine, and plug it in again.

use std::path::Path;
use std::time::Duration;

use clap::{Args, ValueEnum};
use fartlek_api::simulation::v1::simulation_service_client::SimulationServiceClient;
use fartlek_api::simulation::v1::{BringPretendVolumeBackRequest, TakePretendVolumeAwayRequest};
use serde::Serialize;

use crate::accounts::answer_within;
use crate::daemon::{self, Client};
use crate::failure::{Exit, Failure};
use crate::output::{Output, ResultArgs};

/// How long the daemon gets. It answers when it has stopped or started every runner.
const PATIENCE: Duration = Duration::from_secs(120);

#[derive(Args)]
pub struct PretendVolumeArgs {
    /// What happens to the volume.
    #[arg(value_enum)]
    to: To,

    #[command(flatten)]
    result: ResultArgs,
}

#[derive(Clone, Copy, ValueEnum)]
enum To {
    /// Unplug it.
    Away,
    /// Plug it in again.
    Back,
}

#[derive(Serialize)]
struct Moved {
    mounted_at: String,
    plugged_in: bool,
}

/// Refuses to do this to a real machine, whose daemon does not have the call either.
pub fn check_pretends(client: &Client, what: &str) -> Result<(), Failure> {
    if client.info.simulated {
        return Ok(());
    }
    Err(Failure {
        exit: Exit::CommandFailed,
        what: what.to_owned(),
        why: "this daemon manages a real machine".to_owned(),
        next: "Start a pretend machine with `fartlek daemon run --simulate`, which says how to \
               reach it."
            .to_owned(),
    })
}

pub async fn run(
    output: &Output,
    socket: Option<&Path>,
    args: &PretendVolumeArgs,
) -> Result<(), Failure> {
    let client = daemon::connect(output, socket).await?;
    let what = match args.to {
        To::Away => "unplug the pretend volume",
        To::Back => "plug the pretend volume in",
    };
    check_pretends(&client, what)?;
    let mut service = SimulationServiceClient::new(client.channel.clone());
    let mounted_at = String::new();
    let (mounted_at, plugged_in) = match args.to {
        To::Away => {
            let call =
                service.take_pretend_volume_away(TakePretendVolumeAwayRequest { mounted_at });
            (answer_within(PATIENCE, what, call).await?.mounted_at, false)
        }
        To::Back => {
            let call =
                service.bring_pretend_volume_back(BringPretendVolumeBackRequest { mounted_at });
            (answer_within(PATIENCE, what, call).await?.mounted_at, true)
        }
    };
    let text = match plugged_in {
        false => format!(
            "The volume at {mounted_at} is unplugged. To plug it in again, run `fartlek \
             pretend-volume back`."
        ),
        true => format!("The volume at {mounted_at} is plugged in."),
    };
    let moved = Moved {
        mounted_at,
        plugged_in,
    };
    output.outcome(&args.result, &moved, &text)
}
