//! `fartlek repair <name…>`

use std::path::Path;
use std::time::Duration;

use clap::Args;
use fartlek_api::daemon::v1::Reason;
use fartlek_api::runners::v1::runners_service_client::RunnersServiceClient;
use fartlek_api::runners::v1::{RepairRunnerRequest, Secret};
use fartlek_github::Listed;

use crate::ask::{AskArgs, Change, DryRunArgs, confirm_changes, show_changes};
use crate::daemon::{self, Client};
use crate::failure::{Exit, Failure};
use crate::github::{self, Connection};
use crate::operation::{self, WaitArgs};
use crate::output::{Output, ResultArgs};
use crate::registration::Registration;
use crate::runners::{self, Entry, NOBODY, NamesArgs};

/// How long the daemon gets to say whether a runner can be repaired, or to begin with it. It may first
/// have to end a stop that waits for a job.
const PATIENCE: Duration = Duration::from_secs(20);

#[derive(Args)]
pub struct RepairArgs {
    #[command(flatten)]
    names: NamesArgs,

    /// Take the name over if GitHub has a runner that is called this and that something else
    /// registered. It asks first.
    #[arg(long)]
    replace: bool,

    /// Also repair a runner that is running a job, and cancel it.
    #[arg(long)]
    now: bool,

    #[command(flatten)]
    dry_run: DryRunArgs,

    #[command(flatten)]
    ask: AskArgs,

    #[command(flatten)]
    wait: WaitArgs,

    #[command(flatten)]
    result: ResultArgs,
}

pub async fn run(output: &Output, socket: Option<&Path>, args: &RepairArgs) -> Result<(), Failure> {
    let client = daemon::connect(output, socket).await?;
    let all = runners::list(&client).await?;
    let mut names = args.names.pick(&all)?;
    if names.is_empty() && !args.dry_run.dry_run {
        return operation::nothing_to_do(output, &args.result, NOBODY);
    }
    // Nobody is asked about something that cannot be done. One that was named only together with others
    // need not be repaired.
    let mut needed = vec![];
    for name in names {
        let alone = args.names.names_alone(&name);
        match may_repair(&client, &name, args.now).await? {
            Ok(()) => needed.push(name),
            Err(failure) if alone => return Err(failure),
            Err(failure) => output.detail(&format!("Leaving `{name}`, because {}.", failure.why)),
        }
    }
    names = needed;
    if names.is_empty() {
        if args.dry_run.dry_run {
            return show_changes(output, &args.result, &[]);
        }
        let why =
            "None of these runners can or has to be repaired. `fartlek ls` shows how they are.";
        return operation::nothing_to_do(output, &args.result, why);
    }
    let what = match &names[..] {
        [name] => repairing(name),
        names => format!("repair {} runners", names.len()),
    };
    let mut repairs = vec![];
    for name in &names {
        let runner = runners::named(&all, name)?;
        let registration = Registration::of(runner, &repairing(name))?;
        repairs.push((runner, registration));
    }
    let repairer = Repairer {
        output,
        client: &client,
        connection: github::connect(output, Some(&client), &what).await?,
        replace: args.replace,
        now: args.now,
    };
    let mut changes = vec![];
    for (runner, registration) in &repairs {
        let connection = &repairer.connection;
        let checked = connection.github.check(&registration.target).await;
        checked.map_err(|error| connection.failure(&repairing(&runner.name), &error))?;
        let listed = repairer.look(runner, registration).await?;
        changes.push(change(runner, listed));
    }
    if args.dry_run.dry_run {
        return show_changes(output, &args.result, &changes);
    }
    confirm_changes(output, &args.ask, &what, &changes)?;

    let starts = repairs
        .iter()
        .map(|(runner, registration)| repairer.start(runner, registration));
    let (wait, result) = (&args.wait, &args.result);
    let ended =
        operation::run_each_with_token(output, &client, wait, result, "repair", starts).await;
    let warned = runners::warn_of_blocked(output, &client, &names).await;
    ended.and(warned)
}

/// What it means to repair one runner, step by step, for the terminal interface. One that needs no repair,
/// or cannot be repaired now, is `None` among others, and a failure if it is `alone`.
pub async fn look(
    output: &Output,
    client: &Client,
    name: &str,
    alone: bool,
) -> Result<Option<Vec<String>>, Failure> {
    match may_repair(client, name, false).await? {
        Ok(()) => {}
        Err(failure) if alone => return Err(failure),
        Err(_) => return Ok(None),
    }
    let what = repairing(name);
    let all = runners::list(client).await?;
    let runner = runners::named(&all, name)?;
    let registration = Registration::of(runner, &what)?;
    let repairer = Repairer::new(output, client, &what).await?;
    let connection = &repairer.connection;
    let checked = connection.github.check(&registration.target).await;
    checked.map_err(|error| connection.failure(&what, &error))?;
    let listed = repairer.look(runner, &registration).await?;
    Ok(Some(change(runner, listed).steps))
}

/// Begins to repair one runner as `fartlek repair <name>` does, for a command that has asked already.
/// Returns the operation's number.
pub async fn begin(output: &Output, client: &Client, name: &str) -> Result<u64, Failure> {
    let what = repairing(name);
    let all = runners::list(client).await?;
    let runner = runners::named(&all, name)?;
    let registration = Registration::of(runner, &what)?;
    let repairer = Repairer::new(output, client, &what).await?;
    repairer.start(runner, &registration).await
}

fn repairing(name: &str) -> String {
    format!("repair the runner `{name}`")
}

/// Has the daemon say whether it would repair a runner now.
async fn check(client: &Client, name: &str, now: bool) -> Result<(), Failure> {
    may_repair(client, name, now).await?
}

/// The same. The inner failure is that nothing is wrong with the runner, or that something else is being
/// done to it.
async fn may_repair(
    client: &Client,
    name: &str,
    now: bool,
) -> Result<Result<(), Failure>, Failure> {
    let what = repairing(name);
    let request = RepairRunnerRequest {
        name: name.to_owned(),
        dry_run: true,
        now,
        ..Default::default()
    };
    let mut daemon = RunnersServiceClient::new(client.channel.clone());
    let checked = tokio::time::timeout(PATIENCE, daemon.repair_runner(request)).await;
    let checked = checked.map_err(|_| daemon::no_answer(&what, PATIENCE))?;
    match checked {
        Ok(_) => Ok(Ok(())),
        Err(status) => {
            let failure = daemon::failure(&what, &status);
            match daemon::reason(&status) {
                Some(Reason::RunnerNotReady) => Ok(Err(failure)),
                _ => Err(failure),
            }
        }
    }
}

struct Repairer<'a> {
    output: &'a Output,
    client: &'a Client,
    connection: Connection,
    /// Whether the name may be taken from something else.
    replace: bool,
    /// Whether a job may be cancelled.
    now: bool,
}

impl<'a> Repairer<'a> {
    /// One that takes no name over and cancels no job.
    async fn new(output: &'a Output, client: &'a Client, what: &str) -> Result<Self, Failure> {
        Ok(Self {
            output,
            client,
            connection: github::connect(output, Some(client), what).await?,
            replace: false,
            now: false,
        })
    }
    /// Looks at what GitHub lists under the runner's name. Something else's stands in the way, unless
    /// its name may be taken (RUN-28).
    async fn look(
        &self,
        runner: &Entry,
        registration: &Registration,
    ) -> Result<Option<Listed>, Failure> {
        let Entry {
            name, target, mark, ..
        } = runner;
        let what = repairing(name);
        let listed = registration.find(&self.connection, &what).await?;
        if listed == Some(Listed::Another) && !self.replace {
            return Err(Failure {
                exit: Exit::Refused,
                what,
                why: format!(
                    "GitHub lists a runner called `{name}` for {target} that does not have the \
                     label `{mark}`, and so something else registered it"
                ),
                next: format!(
                    "It was left alone. To take its name over, which stops that runner from \
                     working, run `fartlek repair {name} --replace`. To give this one up, run \
                     `fartlek rm {name}`."
                ),
            });
        }
        Ok(listed)
    }

    /// Removes the runner's earlier registration, gets a token, and starts the repair right after
    /// (GH-23).
    async fn start(&self, runner: &Entry, registration: &Registration) -> Result<u64, Failure> {
        let name = &runner.name;
        let what = repairing(name);
        // It is all looked at again, because a person may have taken a while to answer. Somebody else
        // may have repaired it, and then its registration is not an earlier one.
        check(self.client, name, self.now).await?;
        let listed = self.look(runner, registration).await?;
        let Some(Listed::Own(id)) = listed else {
            return self.start_anew(name, registration, false).await;
        };
        let stopped = self.stop_job(name).await?;
        // Its record says by now that it is meant to be stopped.
        let run_again = stopped && runner.should_run();
        let forgotten = registration.remove(&self.connection, &what, id).await;
        forgotten.map_err(|failure| after_stop(failure, name, run_again))?;
        let started = self.start_anew(name, registration, run_again).await;
        started.map_err(|mut failure| {
            // Somebody else may have removed it meanwhile.
            if failure.exit == Exit::NoSuchThing {
                return failure;
            }
            failure.next += &format!(
                " Its earlier registration is removed from GitHub already. To go on, run `fartlek \
                 repair {name}` again."
            );
            after_stop(failure, name, run_again)
        })
    }

    /// Stops the runner if it runs a job, because GitHub forgets no runner that does. Returns whether
    /// it did.
    async fn stop_job(&self, name: &str) -> Result<bool, Failure> {
        // The daemon refuses to repair one that runs a job.
        if !self.now {
            return Ok(false);
        }
        let all = runners::list(self.client).await?;
        if !runners::named(&all, name)?.is_busy() {
            return Ok(false);
        }
        runners::stop_now(self.output, self.client, &repairing(name), name).await?;
        Ok(true)
    }

    /// `run_again` is whether it is to run afterwards, although it was stopped.
    async fn start_anew(
        &self,
        name: &str,
        registration: &Registration,
        run_again: bool,
    ) -> Result<u64, Failure> {
        let what = repairing(name);
        let github = &self.connection.github;
        let token = github.registration_token(&registration.target).await;
        let token = token.map_err(|error| self.connection.failure(&what, &error))?;
        let request = RepairRunnerRequest {
            name: name.to_owned(),
            registration_token: Some(Secret {
                value: token.expose().to_owned(),
            }),
            dry_run: false,
            replace: self.replace,
            now: self.now,
            start: run_again,
        };
        let mut daemon = RunnersServiceClient::new(self.client.channel.clone());
        let start = async move {
            let answer = daemon.repair_runner(request).await?;
            Ok(answer.into_inner().operation_id)
        };
        operation::started(what, start).await
    }
}

/// Says what became of a runner that was stopped to be repaired, and then was not repaired.
fn after_stop(mut failure: Failure, name: &str, run_again: bool) -> Failure {
    if run_again {
        failure.next += &format!(
            " The runner was stopped, and its job cancelled. Once it is repaired, start it with \
             `fartlek start {name}`."
        );
    }
    failure
}

/// What there is to agree to.
fn change(runner: &Entry, listed: Option<Listed>) -> Change {
    let Entry { name, target, .. } = runner;
    let mut steps: Vec<_> = runner.cancels().into_iter().collect();
    match listed {
        None => {}
        Some(Listed::Own(_)) => steps.push(format!(
            "remove its earlier registration with {target} from GitHub"
        )),
        Some(Listed::Another) => steps.push(format!(
            "take the name `{name}` from the runner that GitHub lists by it for {target}, which \
             something else registered, and which stops working"
        )),
    }
    steps.push(
        "delete its directory with all that its jobs left there, and install GitHub's runner anew"
            .to_owned(),
    );
    steps.push(format!("register it with {target} again"));
    if runner.should_run() {
        steps.push("start it".to_owned());
    }
    Change {
        what: repairing(name),
        steps,
    }
}
