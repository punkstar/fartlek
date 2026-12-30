//! `fartlek repair <name…>`

use std::path::Path;
use std::time::Duration;

use clap::Args;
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
use crate::runners::{self, Entry};

/// How long the daemon gets to say whether a runner can be repaired.
const PATIENCE: Duration = Duration::from_secs(10);

#[derive(Args)]
pub struct RepairArgs {
    /// The runners to repair.
    #[arg(required = true, value_name = "NAME")]
    names: Vec<String>,

    /// Take the name over if GitHub has a runner that is called this and that something else
    /// registered. It asks first.
    #[arg(long)]
    replace: bool,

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
    let names = runners::all_named(&all, &args.names)?;
    let what = match &names[..] {
        [name] => repairing(name),
        names => format!("repair {} runners", names.len()),
    };
    // Nobody is asked about something that cannot be done.
    let mut repairs = vec![];
    for name in &names {
        check(&client, name).await?;
        let runner = runners::named(&all, name)?;
        let next = format!("To remove it from this machine, run `fartlek rm {name} --local`.");
        let registration = Registration::of(runner, &repairing(name), &next)?;
        repairs.push((runner, registration));
    }
    let repairer = Repairer {
        client: &client,
        connection: github::connect(output, Some(&client), &what).await?,
        replace: args.replace,
    };
    let mut changes = vec![];
    for (runner, registration) in &repairs {
        let connection = &repairer.connection;
        let checked = connection.github.check(&registration.repository).await;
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
    let ended = operation::run_each(output, &client, wait, result, "repair", starts).await;
    let warned = runners::warn_of_blocked(output, &client, &names).await;
    ended.and(warned)
}

fn repairing(name: &str) -> String {
    format!("repair the runner `{name}`")
}

/// Has the daemon say whether it would repair a runner now.
async fn check(client: &Client, name: &str) -> Result<(), Failure> {
    let what = repairing(name);
    let request = RepairRunnerRequest {
        name: name.to_owned(),
        dry_run: true,
        ..Default::default()
    };
    let mut daemon = RunnersServiceClient::new(client.channel.clone());
    let checked = tokio::time::timeout(PATIENCE, daemon.repair_runner(request)).await;
    let checked = checked.map_err(|_| daemon::no_answer(&what, PATIENCE))?;
    checked.map_err(|status| daemon::failure(&what, &status))?;
    Ok(())
}

struct Repairer<'a> {
    client: &'a Client,
    connection: Connection,
    /// Whether the name may be taken from something else.
    replace: bool,
}

impl Repairer<'_> {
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
        check(self.client, name).await?;
        let listed = self.look(runner, registration).await?;
        let Some(Listed::Own(id)) = listed else {
            return self.start_anew(name, registration).await;
        };
        registration.remove(&self.connection, &what, id).await?;
        let started = self.start_anew(name, registration).await;
        started.map_err(|mut failure| {
            // Somebody else may have removed it meanwhile.
            if failure.exit == Exit::NoSuchThing {
                return failure;
            }
            failure.next += &format!(
                " Its earlier registration is removed from GitHub already. To go on, run `fartlek \
                 repair {name}` again."
            );
            failure
        })
    }

    async fn start_anew(&self, name: &str, registration: &Registration) -> Result<u64, Failure> {
        let what = repairing(name);
        let github = &self.connection.github;
        let token = github.registration_token(&registration.repository).await;
        let token = token.map_err(|error| self.connection.failure(&what, &error))?;
        let request = RepairRunnerRequest {
            name: name.to_owned(),
            registration_token: Some(Secret {
                value: token.expose().to_owned(),
            }),
            dry_run: false,
            replace: self.replace,
        };
        let mut daemon = RunnersServiceClient::new(self.client.channel.clone());
        let start = async move {
            let answer = daemon.repair_runner(request).await?;
            Ok(answer.into_inner().operation_id)
        };
        operation::started(what, start).await
    }
}

/// What there is to agree to.
fn change(runner: &Entry, listed: Option<Listed>) -> Change {
    let Entry { name, target, .. } = runner;
    let mut steps = vec![];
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
