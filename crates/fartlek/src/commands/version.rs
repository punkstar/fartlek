//! `fartlek version`

use std::path::Path;

use clap::Args;
use serde::Serialize;

use crate::daemon;
use crate::failure::Failure;
use crate::output::{Output, Report, ResultArgs};
use crate::table::{Cell, Column, Table};

#[derive(Args)]
pub struct VersionArgs {
    #[command(flatten)]
    result: ResultArgs,
}

#[derive(Serialize)]
struct Versions {
    client: Client,
    /// `null` when the daemon could not be reached.
    daemon: Option<Daemon>,
}

#[derive(Serialize)]
struct Client {
    version: &'static str,
    api_version: &'static str,
}

#[derive(Serialize)]
struct Daemon {
    version: String,
    api_version: String,
    simulated: bool,
}

impl Report<2> for Versions {
    fn table(&self) -> Table<2> {
        let daemon = match &self.daemon {
            Some(daemon) if daemon.simulated => format!("{} (simulated)", daemon.version),
            Some(daemon) => daemon.version.clone(),
            None => "not reached".to_owned(),
        };
        Table {
            columns: [Column::new("PART", 2), Column::new("VERSION", 1)],
            rows: vec![
                [Cell::new("Client"), Cell::new(self.client.version)],
                [Cell::new("Daemon"), Cell::new(daemon)],
            ],
        }
    }
}

/// Prints the client's version even when the daemon cannot be reached, and then fails.
pub async fn run(
    output: &Output,
    socket: Option<&Path>,
    args: &VersionArgs,
) -> Result<(), Failure> {
    let (daemon, reached) = match daemon::connect(output, socket).await {
        Ok(client) => (
            Some(Daemon {
                version: client.info.version,
                api_version: client.info.api_version,
                simulated: client.info.simulated,
            }),
            Ok(()),
        ),
        Err(failure) => (None, Err(failure)),
    };
    let versions = Versions {
        client: Client {
            version: env!("CARGO_PKG_VERSION"),
            api_version: fartlek_api::API_VERSION,
        },
        daemon,
    };
    output.result(&args.result, &versions)?;
    reached
}
