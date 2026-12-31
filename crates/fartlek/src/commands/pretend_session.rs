//! `fartlek pretend-session in` and `out`, which are hidden: they sign a user in at the desktop of a
//! pretend machine, and out again.

use std::path::Path;
use std::time::Duration;

use clap::{Args, ValueEnum};
use fartlek_api::simulation::v1::SetPretendSessionRequest;
use fartlek_api::simulation::v1::simulation_service_client::SimulationServiceClient;
use serde::Serialize;

use super::pretend_volume::check_pretends;
use crate::accounts::answer_within;
use crate::daemon;
use crate::failure::Failure;
use crate::output::{Output, ResultArgs};

/// How long the daemon gets. It answers when it has stopped or started every runner.
const PATIENCE: Duration = Duration::from_secs(120);

#[derive(Args)]
pub struct PretendSessionArgs {
    /// Whether the user signs in or out.
    #[arg(value_enum)]
    to: To,

    /// The user's name.
    user: String,

    #[command(flatten)]
    result: ResultArgs,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum To {
    /// Sign the user in.
    In,
    /// Sign the user out.
    Out,
}

#[derive(Serialize)]
struct Session<'a> {
    user: &'a str,
    signed_in: bool,
}

pub async fn run(
    output: &Output,
    socket: Option<&Path>,
    args: &PretendSessionArgs,
) -> Result<(), Failure> {
    let client = daemon::connect(output, socket).await?;
    let (user, signed_in) = (args.user.as_str(), args.to == To::In);
    let what = match args.to {
        To::In => "sign the pretend user in",
        To::Out => "sign the pretend user out",
    };
    check_pretends(&client, what)?;
    let mut service = SimulationServiceClient::new(client.channel.clone());
    let request = SetPretendSessionRequest {
        name: user.to_owned(),
        signed_in,
    };
    answer_within(PATIENCE, what, service.set_pretend_session(request)).await?;
    let text = match args.to {
        To::In => format!(
            "The user {user} is signed in. To sign them out, run `fartlek pretend-session out \
             {user}`."
        ),
        To::Out => format!("The user {user} is signed out."),
    };
    output.outcome(&args.result, &Session { user, signed_in }, &text)
}
