//! `fartlek rm <name…>`
//!
//! The daemon cannot ask GitHub anything (D-007), so this is where a runner's two sides are looked
//! at, first the daemon's and then GitHub's. `specs/runners/lifecycle.tla` has the same as
//! `ClientLook`, `ClientApiDelete` and `ReqRemove`.

use std::path::Path;
use std::time::{Duration, SystemTime};

use clap::Args;
use fartlek_api::daemon::v1::Reason;
use fartlek_api::runners::v1::remove_runner_request::Registration;
use fartlek_api::runners::v1::runners_service_client::RunnersServiceClient;
use fartlek_api::runners::v1::{
    CheckRemovalRequest, HeldRegistration, LeaveOnGithub, NotOnGithub, RemoveRunnerRequest, Secret,
};
use fartlek_core::runner::{Held, Way};
use fartlek_core::{Repository, Target};
use fartlek_github::Error;

use crate::ask::{AskArgs, Change, DryRunArgs, confirm_changes, show_changes};
use crate::daemon::{self, Client};
use crate::failure::{Exit, Failure};
use crate::github::{self, Connection};
use crate::operation::{Batch, LeftOnGithub, WaitArgs};
use crate::output::{Output, ResultArgs};
use crate::runners::{self, Entry};

/// How long the daemon gets to look at a runner, or to begin to remove it. It may first have to end
/// a stop that waits for a job.
const PATIENCE: Duration = Duration::from_secs(20);

/// How often a runner is looked at again because it was registered again meanwhile (RUN-68). More
/// often than this, somebody else is at work on it.
const LOOKS: usize = 3;

#[derive(Args)]
pub struct RmArgs {
    /// The runners to remove.
    #[arg(required = true, value_name = "NAME")]
    names: Vec<String>,

    /// Also remove runners that are running a job, and cancel it.
    #[arg(long)]
    now: bool,

    /// Remove them from this machine alone, without asking GitHub anything. Whatever GitHub has of
    /// them stays there, and is named.
    #[arg(long)]
    local: bool,

    #[command(flatten)]
    dry_run: DryRunArgs,

    #[command(flatten)]
    ask: AskArgs,

    #[command(flatten)]
    wait: WaitArgs,

    #[command(flatten)]
    result: ResultArgs,
}

pub async fn run(output: &Output, socket: Option<&Path>, args: &RmArgs) -> Result<(), Failure> {
    let client = daemon::connect(output, socket).await?;
    let names = runners::all_named(&runners::list(&client).await?, &args.names)?;
    let remover = Remover {
        output,
        client: &client,
        args,
        github: tokio::sync::OnceCell::new(),
    };
    // Nobody is asked about something that cannot be done.
    let mut looks = vec![];
    for name in &names {
        looks.push(remover.look(name).await?);
    }
    let changes: Vec<_> = looks.iter().map(|look| look.change(args.local)).collect();
    if args.dry_run.dry_run {
        return show_changes(output, &args.result, &changes);
    }
    let what = match &names[..] {
        [name] => removing(name),
        names => format!("remove {} runners", names.len()),
    };
    let asked = confirm_changes(output, &args.ask, &what, &changes)?;

    let left: Vec<_> = looks.iter().filter_map(Look::left_on_github).collect();
    let removals = looks.into_iter().map(|look| remover.remove(look, asked));
    let batch = Batch::start("remove", removals).await?;
    if args.local && batch.has_started() {
        // Said before anything can keep this from being said (RUN-63).
        for left in &left {
            output.warn(&format!(
                "`{}` may stay registered with {} on GitHub. To remove it there too, open {}.",
                left.runner, left.target, left.url
            ));
        }
    }
    let left = args.local.then_some(left);
    let (wait, result) = (&args.wait, &args.result);
    batch.see_through(output, &client, wait, result, left).await
}

fn removing(name: &str) -> String {
    format!("remove the runner `{name}`")
}

/// What was seen of a runner, first here and then on GitHub: the model's `look`.
struct Look {
    runner: Entry,
    held: Held,
    /// The number of the runner that GitHub lists by this name. `None` if it lists none, and if
    /// there was no reason to ask.
    listed: Option<u64>,
}

struct Remover<'a> {
    output: &'a Output,
    client: &'a Client,
    args: &'a RmArgs,
    /// Asked for once, and only if it is needed.
    github: tokio::sync::OnceCell<Connection>,
}

impl Remover<'_> {
    async fn look(&self, name: &str) -> Result<Look, Failure> {
        let what = removing(name);
        let request = CheckRemovalRequest {
            name: name.to_owned(),
            now: self.args.now,
        };
        let mut daemon = RunnersServiceClient::new(self.client.channel.clone());
        let checked = tokio::time::timeout(PATIENCE, daemon.check_removal(request)).await;
        let checked = checked.map_err(|_| daemon::no_answer(&what, PATIENCE))?;
        let checked = checked.map_err(|status| daemon::failure(&what, &status))?;
        let checked = checked.into_inner();
        let held = match checked.registration() {
            HeldRegistration::Here => Held::Here,
            HeldRegistration::Missing => Held::Missing,
            HeldRegistration::Nothing => Held::Nothing,
            HeldRegistration::Unspecified => {
                return Err(Failure {
                    exit: Exit::CommandFailed,
                    what,
                    why: "the daemon says something about its registration that this program does \
                          not know"
                        .to_owned(),
                    next: "Install the version of Fartlek that the daemon has.".to_owned(),
                });
            }
        };
        let runner = Entry::new(checked.runner.unwrap_or_default(), SystemTime::now());
        let mut look = Look {
            runner,
            held,
            listed: None,
        };
        if !self.args.local && held != Held::Nothing {
            let listed = self.find_on_github(&look).await;
            look.listed = listed.map_err(|failure| or_local(failure, name))?;
        }
        Ok(look)
    }

    async fn github(&self, what: &str) -> Result<&Connection, Failure> {
        let connect = || github::connect(self.output, Some(self.client), what);
        self.github.get_or_try_init(connect).await
    }

    async fn find_on_github(&self, look: &Look) -> Result<Option<u64>, Failure> {
        let name = &look.runner.name;
        let what = removing(name);
        let repository = look.repository()?;
        let connection = self.github(&what).await?;
        let known = connection.github.runners(&repository).await;
        let known = known.map_err(|error| connection.failure(&what, &error))?;
        // GitHub does not tell capital letters apart.
        let mut known = known.iter();
        let known = known.find(|known| known.name.eq_ignore_ascii_case(name));
        Ok(known.map(|known| known.id))
    }

    /// Deals with GitHub's side and starts the removal here. Looks again first if a person took time
    /// to answer, and whenever the runner turns out to have been registered again (RUN-68).
    async fn remove(&self, mut look: Look, look_first: bool) -> Result<u64, Failure> {
        let name = look.runner.name.clone();
        let what = removing(&name);
        let mut look_again = look_first;
        for _ in 0..LOOKS {
            if look_again {
                look = self.look(&name).await?;
            }
            look_again = true;
            let registration = match self.args.local {
                true => Registration::LeaveOnGithub(LeaveOnGithub {}),
                false => {
                    let registration = self.settle_on_github(&look).await;
                    registration.map_err(|failure| or_local(failure, &name))?
                }
            };
            let request = RemoveRunnerRequest {
                name: name.clone(),
                registrations: look.runner.registrations,
                now: self.args.now,
                registration: Some(registration),
            };
            let mut daemon = RunnersServiceClient::new(self.client.channel.clone());
            let started = tokio::time::timeout(PATIENCE, daemon.remove_runner(request)).await;
            match started.map_err(|_| daemon::no_answer(&what, PATIENCE))? {
                Ok(started) => return Ok(started.into_inner().operation_id),
                Err(status) if daemon::reason(&status) == Some(Reason::RunnerChanged) => {
                    let again = "The runner was registered again meanwhile. Looking again.";
                    self.output.detail(again);
                }
                Err(status) => return Err(daemon::failure(&what, &status)),
            }
        }
        Err(Failure {
            exit: Exit::CommandFailed,
            what,
            why: "it is being registered with GitHub again and again".to_owned(),
            next: "Find out who does that, then run the command again.".to_owned(),
        })
    }

    /// Does what only the client can about a runner's registration.
    async fn settle_on_github(&self, look: &Look) -> Result<Registration, Failure> {
        let what = removing(&look.runner.name);
        let not_there = Registration::NotOnGithub(NotOnGithub {});
        let way = look.held.way(look.listed.is_some());
        let (Way::GetToken | Way::ForgetFirst, Some(id)) = (way, look.listed) else {
            return Ok(not_there);
        };
        let repository = look.repository()?;
        let connection = self.github(&what).await?;
        let failed = |error| Err(connection.failure(&what, &error));
        if way == Way::GetToken {
            return match connection.github.removal_token(&repository).await {
                Ok(token) => Ok(Registration::RemovalToken(Secret {
                    value: token.expose().to_owned(),
                })),
                Err(error) => failed(error),
            };
        }
        match connection.github.forget_runner(&repository, id).await {
            Ok(()) => Ok(not_there),
            // It may have done so already, when its first answer was lost.
            Err(Error::NotFound { .. }) if self.find_on_github(look).await?.is_none() => {
                Ok(not_there)
            }
            Err(error) => failed(error),
        }
    }
}

impl Look {
    fn repository(&self) -> Result<Repository, Failure> {
        match Target::parse(&self.runner.target) {
            Ok(Target::Repository(repository)) => Ok(repository),
            _ => Err(Failure {
                exit: Exit::CommandFailed,
                what: removing(&self.runner.name),
                why: format!(
                    "`{}` is no repository, and this version of Fartlek takes runners off GitHub \
                     only for repositories",
                    self.runner.target
                ),
                next: "Remove it on GitHub's website first.".to_owned(),
            }),
        }
    }

    /// What there is to agree to.
    fn change(&self, local: bool) -> Change {
        let target = &self.runner.target;
        let mut steps = vec![];
        if let Some(job) = &self.runner.job {
            steps.push(format!("cancel the job `{job}`, which it is running"));
        }
        steps.push(match self.held {
            Held::Nothing => "leave GitHub alone, which has no registration of it".to_owned(),
            _ if local => format!("leave it registered with {target} on GitHub, if it still is"),
            _ if self.listed.is_none() => {
                format!("leave GitHub alone, which does not list it for {target} any more")
            }
            _ => format!("remove its registration with {target} from GitHub"),
        });
        steps.push(
            "delete its service, its log, and its directory with all that its jobs left there"
                .to_owned(),
        );
        Change {
            what: removing(&self.runner.name),
            steps,
        }
    }

    /// What `--local` leaves behind.
    fn left_on_github(&self) -> Option<LeftOnGithub> {
        let target = &self.runner.target;
        let page = match self.runner.target_kind {
            "organisation" => {
                format!("https://github.com/organizations/{target}/settings/actions/runners")
            }
            _ => format!("https://github.com/{target}/settings/actions/runners"),
        };
        (self.held != Held::Nothing).then(|| LeftOnGithub {
            runner: self.runner.name.clone(),
            target: target.clone(),
            url: page,
        })
    }
}

/// Adds the way out that needs nothing of GitHub.
fn or_local(mut failure: Failure, name: &str) -> Failure {
    failure.next += &format!(
        " Nothing was removed. To remove it from this machine alone, run `fartlek rm {name} \
         --local`."
    );
    failure
}
