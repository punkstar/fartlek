//! `fartlek whoami`, which is hidden: the smallest command that asks GitHub something. F-011
//! replaces it with `fartlek auth status`.

use std::path::Path;

use clap::Args;
use serde::Serialize;

use crate::failure::Failure;
use crate::output::{Output, Report, ResultArgs};
use crate::table::{Cell, Column, Table};
use crate::{daemon, github};

#[derive(Args)]
pub struct WhoamiArgs {
    #[command(flatten)]
    result: ResultArgs,
}

#[derive(Serialize)]
struct Me {
    login: String,
}

impl Report<1> for Me {
    fn table(&self) -> Table<1> {
        Table {
            columns: [Column::new("LOGIN", 1)],
            rows: vec![[Cell::new(&self.login)]],
        }
    }
}

pub async fn run(output: &Output, socket: Option<&Path>, args: &WhoamiArgs) -> Result<(), Failure> {
    const WHAT: &str = "ask GitHub who you are";
    let client = daemon::connect(output, socket).await?;
    let github = github::connect(output, &client, WHAT).await?;
    let me = github.who_am_i().await;
    let login = me.map_err(|error| github::failure(WHAT, &error))?.login;
    output.result(&args.result, &Me { login })
}
