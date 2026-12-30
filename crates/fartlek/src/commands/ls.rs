//! `fartlek ls`

use std::path::Path;

use clap::Args;
use serde::Serialize;

use crate::accounts;
use crate::daemon;
use crate::failure::Failure;
use crate::output::{Output, Report, ResultArgs};
use crate::runners::{self, Entry, NO_RUNNERS, NOTHING};
use crate::table::{Cell, Column, Table};

#[derive(Args)]
pub struct LsArgs {
    #[command(flatten)]
    result: ResultArgs,
}

#[derive(Serialize)]
struct Listing {
    runners: Vec<Entry>,
}

impl Report<6> for Listing {
    fn table(&self) -> Table<6> {
        let row = |runner: &Entry| {
            let job = runner.job.as_ref().or(runner.reason.as_ref());
            [
                Cell::new(&runner.state).style(runner.state_style()),
                Cell::new(&runner.name),
                runner.target_cell(),
                Cell::new(&runner.account),
                Cell::new(job.map_or(NOTHING, String::as_str)),
                Cell::new(runner.in_state_for()),
            ]
        };
        Table {
            columns: [
                Column::new("STATE", 6),
                Column::new("NAME", 5),
                Column::new("TARGET", 3),
                Column::new("ACCOUNT", 2),
                Column::new("JOB", 1),
                Column::new("FOR", 4),
            ],
            rows: self.runners.iter().map(row).collect(),
        }
    }
}

pub async fn run(output: &Output, socket: Option<&Path>, args: &LsArgs) -> Result<(), Failure> {
    let client = daemon::connect(output, socket).await?;
    let mut runners = runners::list(&client).await?;
    runners::warn_if_crowded(output, &client, &runners);
    let accounts = accounts::of_runners(&client, &mut runners).await?;
    accounts::warn_of_runners(output, &accounts, &runners);
    let listing = Listing { runners };
    if listing.runners.is_empty() {
        return output.outcome(&args.result, &listing, NO_RUNNERS);
    }
    output.result(&args.result, &listing)
}
