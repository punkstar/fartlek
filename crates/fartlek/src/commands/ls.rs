//! `fartlek ls`

use std::path::Path;

use anstyle::Style;
use clap::Args;
use serde::Serialize;

use crate::accounts;
use crate::daemon;
use crate::failure::Failure;
use crate::output::{Output, ResultArgs};
use crate::runners::{self, Entry, NO_RUNNERS, NOTHING};
use crate::table::{Cell, Column, Table, shorten};
use crate::terminal::Stream;
use crate::watch::{WatchArgs, watch};

#[derive(Args)]
pub struct LsArgs {
    #[command(flatten)]
    watch: WatchArgs,

    #[command(flatten)]
    result: ResultArgs,
}

#[derive(Serialize)]
struct Listing {
    runners: Vec<Entry>,
}

impl Listing {
    /// One line that says how they are, and a table with a line for each.
    fn page(&self, stream: Stream) -> String {
        if self.runners.is_empty() {
            return format!("{NO_RUNNERS}\n");
        }
        let counted = runners::counted(&runners::states(&self.runners));
        let counted = match stream.width {
            Some(width) => shorten(&counted, width),
            None => counted,
        };
        format!("{counted}\n\n{}", self.table().render(stream))
    }

    /// The runners of a pool stand together, below a line for the pool.
    fn table(&self) -> Table<6> {
        let mut rows = vec![];
        for group in groups(&self.runners) {
            let pool = group[0].pool.as_deref();
            if let Some(pool) = pool {
                let runners = match group.len() {
                    1 => "1 runner".to_owned(),
                    count => format!("{count} runners"),
                };
                let count = Cell::new(runners).style(Style::new().dimmed());
                let [state, account, job, time] = [""; 4].map(Cell::new);
                rows.push([state, Cell::new(pool), count, account, job, time]);
            }
            let indent = if pool.is_some() { "  " } else { "" };
            rows.extend(group.into_iter().map(|runner| row(runner, indent)));
        }
        Table {
            columns: [
                Column::new("STATE", 6),
                Column::new("NAME", 5),
                Column::new("TARGET", 3),
                Column::new("ACCOUNT", 2),
                Column::new("JOB", 1),
                Column::new("FOR", 4),
            ],
            rows,
        }
    }
}

fn row(runner: &Entry, indent: &str) -> [Cell; 6] {
    let job = runner.job.as_ref().or(runner.reason.as_ref());
    [
        Cell::new(&runner.state).style(runner.state_style()),
        Cell::new(format!("{indent}{}", runner.name)),
        runner.target_cell(),
        Cell::new(&runner.account),
        Cell::new(job.map_or(NOTHING, String::as_str)),
        Cell::new(runner.in_state_for()),
    ]
}

/// The runners by pool, and each that is in none by itself. A pool is where a runner by its name would
/// be, and its ninth runner comes before its tenth.
fn groups(runners: &[Entry]) -> Vec<Vec<&Entry>> {
    let mut sorted: Vec<_> = runners.iter().collect();
    sorted.sort_by_key(|runner| {
        let (name, pool) = (&runner.name, runner.pool.as_ref());
        // A runner may have the name of a pool that it is not in.
        (pool.unwrap_or(name), pool.is_some(), name.len(), name)
    });
    let mut groups: Vec<Vec<&Entry>> = vec![];
    for runner in sorted {
        match groups.last_mut() {
            Some(group) if runner.pool.is_some() && group[0].pool == runner.pool => {
                group.push(runner);
            }
            _ => groups.push(vec![runner]),
        }
    }
    groups
}

pub async fn run(output: &Output, socket: Option<&Path>, args: &LsArgs) -> Result<(), Failure> {
    let client = daemon::connect(output, socket).await?;
    let fetch = async || {
        let mut runners = runners::list(&client).await?;
        let accounts = accounts::of_runners(&client, &mut runners).await?;
        Ok((Listing { runners }, accounts))
    };
    let (listing, accounts) = fetch().await?;
    runners::warn_if_crowded(output, &client, &listing.runners);
    accounts::warn_of_runners(output, &accounts, &listing.runners);
    if args.watch.watch {
        let page = |(listing, _): &(Listing, _), stream| listing.page(stream);
        return watch(output, &client, "runners", fetch, page).await;
    }
    output.page(&args.result, &listing, |stream| listing.page(stream))
}
