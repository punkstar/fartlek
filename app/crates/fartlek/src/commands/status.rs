//! `fartlek status [name…]`

use std::collections::BTreeMap;
use std::path::Path;

use anstyle::Style;
use clap::Args;
use serde::Serialize;

use crate::accounts;
use crate::daemon::{self, Client};
use crate::failure::Failure;
use crate::findings::{self, Findings};
use crate::machines;
use crate::output::{Output, ResultArgs};
use crate::runners::{self, Entry, NO_RUNNERS};
use crate::table::{Cell, Column, Table, printable};
use crate::terminal::Stream;

#[derive(Args)]
pub struct StatusArgs {
    /// The runners to show. The name of several that were added together stands for all of them.
    /// Without any, shows a summary of the machine.
    #[arg(value_name = "NAME")]
    names: Vec<String>,

    /// Show every runner of this machine.
    #[arg(long, conflicts_with = "names")]
    all: bool,

    #[command(flatten)]
    result: ResultArgs,
}

pub async fn run(output: &Output, socket: Option<&Path>, args: &StatusArgs) -> Result<(), Failure> {
    let client = daemon::connect(output, socket).await?;
    let mut all = runners::list(&client).await?;
    let accounts = accounts::of_runners(&client, &mut all).await?;
    if args.names.is_empty() && !args.all {
        let crowded = runners::warn_if_crowded(output, &client, &all);
        let warned = accounts::warn_of_runners(output, &accounts, &all);
        let findings = findings::list(&client).await?.unwrap_or_default();
        let mut summary = Summary::new(all, client.info.processor_cores, findings);
        summary.warned = crowded || warned;
        return output.page(&args.result, &summary, |_| summary.page());
    }

    let runners = match args.all {
        true => all.iter().collect(),
        false => runners::all_named(&all, &args.names)?,
    };
    accounts::warn_of_runners(output, &accounts, runners.iter().copied());
    let details = Details { runners };
    if details.runners.is_empty() {
        return output.outcome(&args.result, &details, NO_RUNNERS);
    }
    output.page(&args.result, &details, |stream| {
        details.page(&client, stream)
    })
}

/// The runners that were asked for, in that order.
#[derive(Serialize)]
struct Details<'a> {
    runners: Vec<&'a Entry>,
}

impl Details<'_> {
    fn page(&self, client: &Client, stream: Stream) -> String {
        let pages = self.runners.iter().map(|runner| {
            // Not in the table, because a terminal that is too narrow would cut it short.
            let sentences = printable(&runner.sentences());
            format!("{}\n{sentences}\n", table(runner, client).render(stream))
        });
        pages.collect::<Vec<_>>().join("\n")
    }
}

fn table(runner: &Entry, client: &Client) -> Table<2> {
    let state = runner.state_in_words();
    let group = match runner.target_kind {
        "organisation" => Some(runner.group.as_deref().unwrap_or("the default one")),
        _ => None,
    };
    let list = |items: Vec<&str>| (!items.is_empty()).then(|| items.join(", "));
    // Only the names, because a value may be something that is not for everyone to see.
    let env = list(runner.env.keys().map(String::as_str).collect());
    let labels = list(runner.labels.iter().map(String::as_str).collect());
    let account = match runner.account_kind {
        Some(kind) => format!("{} ({kind})", runner.account),
        None => runner.account.clone(),
    };
    let registered = match runner.registrations {
        _ if runner.linux => "each machine anew, for one job".to_owned(),
        0 => "never".to_owned(),
        1 => "once".to_owned(),
        times => format!("{times} times"),
    };
    let rows = [
        (
            "Name",
            Some(Cell::new(&runner.name).style(Style::new().bold())),
        ),
        ("State", Some(Cell::new(state).style(runner.state_style()))),
        ("Job", runner.job.as_ref().map(Cell::new)),
        ("Output", runner.missed_in_words().map(Cell::new)),
        ("Target", Some(runner.target_cell())),
        ("Group", group.map(Cell::new)),
        ("Account", Some(Cell::new(account))),
        (
            "Desktop",
            runner.gui.then(|| Cell::new("that of its account's user")),
        ),
        (
            "Each job",
            runner.machine.map(|machine| {
                let has = machines::in_words(machine.machine(), client);
                let arch = runner.arch.unwrap_or_default();
                Cell::new(format!("in a new Linux machine for {arch} with {has}"))
            }),
        ),
        ("Pool", runner.pool.as_ref().map(Cell::new)),
        ("Labels", labels.map(Cell::new)),
        ("Environment", env.map(Cell::new)),
        ("Should be", Some(Cell::new(&runner.run))),
        ("Registered", Some(Cell::new(registered))),
        ("Mark", Some(Cell::new(&runner.mark))),
    ];
    let rows = rows.into_iter();
    Table {
        columns: [Column::new("", 2), Column::new("", 1)],
        rows: rows
            .filter_map(|(label, value)| Some([Cell::new(label), value?]))
            .collect(),
    }
}

/// The whole machine.
#[derive(Serialize)]
struct Summary {
    /// How many runners there are.
    total: usize,
    /// How many are in each state. A state that none is in is left out.
    states: BTreeMap<String, usize>,
    /// `null` if the daemon did not say.
    processor_cores: Option<u32>,
    /// The runners that wait for a person to do something.
    needs_attention: Vec<Entry>,
    /// What is wrong with the machine itself, and what could not be looked at.
    #[serde(flatten)]
    findings: Findings,
    /// Whether something was said on standard error that is not in here.
    #[serde(skip)]
    warned: bool,
}

impl Summary {
    fn new(runners: Vec<Entry>, processor_cores: u32, findings: Findings) -> Self {
        Self {
            total: runners.len(),
            states: runners::states(&runners),
            processor_cores: (processor_cores > 0).then_some(processor_cores),
            needs_attention: runners.into_iter().filter(Entry::needs_someone).collect(),
            findings,
            warned: false,
        }
    }

    fn page(&self) -> String {
        let mut page = match (self.total, self.is_calm()) {
            (0, _) => NO_RUNNERS.to_owned(),
            (_, true) => format!("All is well. {}", runners::counted(&self.states)),
            (_, false) => runners::counted(&self.states),
        };
        page.push('\n');
        for runner in &self.needs_attention {
            page += &format!("\n{}\n", printable(&runner.sentences()));
        }
        // Only that there is something. What it is, and more, is what `doctor` is for.
        if let Some(count) = self.findings.in_short_without_runners() {
            page += &format!("\n{count}. `fartlek doctor` says what, and what to do about it.\n");
        }
        page
    }

    /// Whether there is nothing that anybody would want to look at.
    fn is_calm(&self) -> bool {
        self.needs_attention.is_empty() && self.findings.are_none() && !self.warned
    }
}
