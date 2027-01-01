//! `fartlek set <name…>`: what the machines of Linux runners may use (LNX-3, LNX-4).

use std::path::Path;

use clap::Args;
use fartlek_api::runners::v1::SetRunnerMachineRequest;
use fartlek_api::runners::v1::runners_service_client::RunnersServiceClient;
use fartlek_core::runner::Machine;
use serde::Serialize;

use crate::accounts::answer;
use crate::ask::{Change, DryRunArgs, show_changes};
use crate::daemon::{self, Client};
use crate::failure::{Exit, Failure};
use crate::machines::{self, MachineArgs};
use crate::operation::{all_done, tally};
use crate::output::{Output, ResultArgs};
use crate::runners::{self, Entry, NOBODY, NamesArgs};
use crate::table::printable;

#[derive(Args)]
pub struct SetArgs {
    #[command(flatten)]
    names: NamesArgs,

    #[command(flatten)]
    machine: MachineArgs,

    /// Go back to what follows from the Mac, except for what is given here.
    #[arg(long)]
    clear: bool,

    #[command(flatten)]
    dry_run: DryRunArgs,

    #[command(flatten)]
    result: ResultArgs,
}

/// The runners that were changed, as they are now.
#[derive(Serialize)]
struct Shown {
    runners: Vec<Entry>,
}

pub async fn run(output: &Output, socket: Option<&Path>, args: &SetArgs) -> Result<(), Failure> {
    const WHAT: &str = "set what Linux runners may use";
    if args.machine.is_empty() && !args.clear {
        return Err(Failure {
            exit: Exit::WrongCommandLine,
            what: WHAT.to_owned(),
            why: "nothing was given to set".to_owned(),
            next:
                "Give `--cpus`, `--memory`, `--disk`, `--time-limit` or `--clear`. `fartlek status \
                   <name>` shows what it has."
                    .to_owned(),
        });
    }
    // What is wrong whichever runner it is for is said first.
    let wanted = args.machine.wanted(Machine::default());
    wanted.map_err(|invalid| Failure::invalid(WHAT, invalid))?;

    let client = daemon::connect(output, socket).await?;
    let all = runners::list(&client).await?;
    let names = args.names.pick(&all)?;
    let dry_run = args.dry_run.dry_run;
    if names.is_empty() {
        if dry_run {
            return show_changes(output, &args.result, &[]);
        }
        return output.outcome(&args.result, &Shown { runners: vec![] }, NOBODY);
    }
    // Nothing happens to one if another has no machines (CLI-15).
    let mut wanted = vec![];
    for name in &names {
        let runner = runners::named(&all, name)?;
        let Some(before) = runner.machine else {
            return Err(Failure {
                exit: Exit::CommandFailed,
                what: setting(name),
                why: "it is no Linux runner, so its jobs run on the Mac itself".to_owned(),
                next: "A runner cannot be turned into one. To add one, run `fartlek add <target> \
                       --linux`."
                    .to_owned(),
            });
        };
        let before = match args.clear {
            true => Machine::default(),
            false => before.machine(),
        };
        let machine = args.machine.wanted(before);
        let machine = machine.map_err(|invalid| Failure::invalid(&setting(name), invalid))?;
        wanted.push((name, machine));
    }
    let (mut done, mut failures) = (vec![], vec![]);
    for (name, machine) in &wanted {
        match set(&client, name, *machine, dry_run).await {
            Ok(runner) => done.push(runner),
            Err(failure) => failures.push(failure),
        }
    }
    if dry_run {
        if let Some(failure) = failures.pop() {
            return Err(failure);
        }
        let change = |(name, machine): &(&String, Machine)| Change {
            what: setting(name),
            steps: vec![format!(
                "give each of its machines, from the next one on, {}",
                machines::in_words(*machine, &client)
            )],
        };
        let changes: Vec<_> = wanted.iter().map(change).collect();
        return show_changes(output, &args.result, &changes);
    }
    if !done.is_empty() || args.result.is_json() {
        let shown = Shown { runners: done };
        output.page(&args.result, &shown, |_| {
            let line = |runner: &Entry| {
                let machine = runner.machine.map(machines::Entry::machine);
                let has = machines::in_words(machine.unwrap_or_default(), &client);
                let name = &runner.name;
                printable(&format!(
                    "Each machine of `{name}` gets {has}, from the next one on."
                )) + "\n"
            };
            let mut page: String = shown.runners.iter().map(line).collect();
            if names.len() > 1 {
                page += &tally("changed", shown.runners.len(), failures.len());
                page.push('\n');
            }
            page
        })?;
    }
    all_done(output, WHAT, names.len(), failures)
}

fn setting(name: &str) -> String {
    format!("set what the machines of `{name}` may use")
}

/// Has the daemon set it, or only say whether it would. Returns the runner as it is recorded then.
pub async fn set(
    client: &Client,
    name: &str,
    machine: Machine,
    dry_run: bool,
) -> Result<Entry, Failure> {
    let request = SetRunnerMachineRequest {
        name: name.to_owned(),
        machine: machines::for_daemon(machine),
        dry_run,
    };
    let mut daemon = RunnersServiceClient::new(client.channel.clone());
    let set = answer(&setting(name), daemon.set_runner_machine(request)).await?;
    Ok(Entry::new(set.runner.unwrap_or_default()))
}
