//! `fartlek follow <operation>`

use std::path::Path;

use clap::Args;

use crate::daemon;
use crate::failure::Failure;
use crate::operation::{self, Interrupt};
use crate::output::{Output, ResultArgs};

#[derive(Args)]
pub struct FollowArgs {
    /// The operation's number.
    operation: u64,

    #[command(flatten)]
    result: ResultArgs,
}

pub async fn run(output: &Output, socket: Option<&Path>, args: &FollowArgs) -> Result<(), Failure> {
    let client = daemon::connect(output, socket).await?;
    let interrupt = Interrupt::listen()?;
    operation::see_through(output, &client, &args.result, args.operation, interrupt).await
}
