//! `fartlek export`

use std::path::Path;

use clap::Args;

use crate::config;
use crate::daemon;
use crate::failure::Failure;
use crate::output::Output;

/// It prints a file, so there is no `--json`.
#[derive(Args)]
pub struct ExportArgs {}

pub async fn run(output: &Output, socket: Option<&Path>, _: &ExportArgs) -> Result<(), Failure> {
    let client = daemon::connect(output, socket).await?;
    let machine = config::machine(&client, "describe this machine").await?;
    for warning in machine.not_for_a_file() {
        output.warn(&warning);
    }
    output.document(&machine.to_file())
}
