//! `fartlek rm <name…>`
//!
//! The daemon cannot ask GitHub anything (D-007), so this is where a runner's two sides are looked
//! at, first the daemon's and then GitHub's, and where its registration is removed (D-013). The model
//! of the lifecycle, in `specs/runners/`, has the same as `ClientLook`, `ClientApiDelete` and
//! `ReqRemove`.

use std::path::Path;
use std::time::Duration;

use clap::Args;
use fartlek_api::daemon::v1::Reason;
use fartlek_api::runners::v1::remove_runner_request::Registration;
use fartlek_api::runners::v1::runners_service_client::RunnersServiceClient;
use fartlek_api::runners::v1::{
    CheckRemovalRequest, LeaveOnGithub, NotOnGithub, RemoveRunnerRequest,
};
use fartlek_github::Listed;

use crate::ask::{AskArgs, Change, DryRunArgs, confirm_changes, show_changes};
use crate::daemon::{self, Client};
use crate::failure::{Exit, Failure};
use crate::github::{self, Connection};
use crate::operation::{self, Batch, LeftOnGithub, WaitArgs};
use crate::output::{Output, ResultArgs};
use crate::registration;
use crate::runners::{self, Entry, NOBODY, NamesArgs};

/// How long the daemon gets to look at a runner, or to begin to remove it. It may first have to end
/// a stop that waits for a job.
const PATIENCE: Duration = Duration::from_secs(20);

/// How often a runner is looked at again because it was registered again meanwhile (RUN-68). More
/// often than this, somebody else is at work on it.
const LOOKS: usize = 3;

#[derive(Args)]
pub struct RmArgs {
    #[command(flatten)]
    names: NamesArgs,

    /// Also remove runners that are running a job, and cancel it.
    #[arg(long)]
    now: bool,

    /// Remove them from this machine alone, without asking GitHub anything. Whatever GitHub has of
    /// them stays there, and is named.
    #[arg(long)]
    local: bool,

    /// Leave their files and their logs where they are. This is for a volume that is lost for good, and
    /// works only while the storage root is not there.
    #[arg(long)]
    leave_data: bool,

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
    let names = args.names.pick(&runners::list(&client).await?)?;
    if names.is_empty() && !args.dry_run.dry_run {
        return operation::nothing_to_do(output, &args.result, NOBODY);
    }
    let how = How {
        now: args.now,
        local: args.local,
        leave_data: args.leave_data,
    };
    let remover = Remover::new(output, &client, how);
    // Nobody is asked about something that cannot be done.
    let mut looks = vec![];
    for name in &names {
        looks.push(remover.look(name).await?);
    }
    let changes: Vec<_> = looks.iter().map(|look| look.change(how)).collect();
    if args.dry_run.dry_run {
        return show_changes(output, &args.result, &changes);
    }
    let what = match &names[..] {
        [name] => removing(name),
        names => format!("remove {} runners", names.len()),
    };
    let asked = confirm_changes(output, &args.ask, &what, &changes)?;

    let left: Vec<_> = looks.iter().filter_map(Look::left_on_github).collect();
    let mut data = vec![];
    if args.leave_data {
        data.extend(looks.iter().flat_map(|look| look.data.clone()));
    }
    let removals = looks.into_iter().map(|look| remover.remove(look, asked));
    let batch = Batch::start("remove", removals).await?;
    if args.local && batch.has_started() {
        // Said before anything can keep this from being said (RUN-63).
        for left in &left {
            output.warn(&format!(
                "`{}` may stay registered with {} on GitHub. To remove it there too, open {} and \
                 look for the runner with the label `{}`.",
                left.runner, left.target, left.url, left.mark
            ));
        }
    }
    if args.leave_data && batch.has_started() {
        output.warn(&left_data(&data));
    }
    let left = args.local.then_some(left);
    let (wait, result) = (&args.wait, &args.result);
    batch.see_through(output, &client, wait, result, left).await
}

/// Begins to remove one runner as `fartlek rm <name>` does, for a command that has asked already. Returns
/// the operation's number.
pub async fn begin(output: &Output, client: &Client, name: &str) -> Result<u64, Failure> {
    let remover = Remover::new(output, client, How::default());
    let look = remover.look(name).await?;
    remover.remove(look, false).await
}

/// The step that leaves these directories as they are (STO-26).
pub fn leave(paths: &[String]) -> String {
    format!(
        "leave whatever is in {} there, for the user ids that it belongs to, which may be somebody \
         else's if that volume ever comes back",
        paths.join(" and in ")
    )
}

/// Says what stays on a volume that is lost, and whose it is if that ever comes back (STO-26).
pub fn left_data(paths: &[String]) -> String {
    format!(
        "Whatever is in {} was left there. It still belongs to the user ids that it belonged to. If \
         that volume ever comes back, those ids may be somebody else's by then.",
        paths.join(", ")
    )
}

fn removing(name: &str) -> String {
    format!("remove the runner `{name}`")
}

/// What was seen of a runner, first here and then on GitHub: the model's `look`.
pub struct Look {
    runner: Entry,
    /// Whether GitHub may have a registration of it, as far as the daemon knows.
    on_github: bool,
    /// What GitHub lists by its name. `None` if that is nothing, and if there was no reason to ask.
    listed: Option<Listed>,
    /// Where its files and its log are.
    data: Vec<String>,
}

/// How runners are removed.
#[derive(Clone, Copy, Default)]
pub struct How {
    /// Whether a job that runs is cancelled.
    pub now: bool,
    /// Whether GitHub is left out of it.
    pub local: bool,
    /// Whether the files stay (STO-26).
    pub leave_data: bool,
}

/// Looks at runners, and removes them. The terminal interface does it with this too.
pub struct Remover<'a> {
    output: &'a Output,
    client: &'a Client,
    how: How,
    /// Asked for once, and only if it is needed.
    github: tokio::sync::OnceCell<Connection>,
}

impl<'a> Remover<'a> {
    pub fn new(output: &'a Output, client: &'a Client, how: How) -> Self {
        Self {
            output,
            client,
            how,
            github: tokio::sync::OnceCell::new(),
        }
    }

    pub async fn look(&self, name: &str) -> Result<Look, Failure> {
        let what = removing(name);
        let request = CheckRemovalRequest {
            name: name.to_owned(),
            now: self.how.now,
            leave_data: self.how.leave_data,
        };
        let mut daemon = RunnersServiceClient::new(self.client.channel.clone());
        let checked = tokio::time::timeout(PATIENCE, daemon.check_removal(request)).await;
        let checked = checked.map_err(|_| daemon::no_answer(&what, PATIENCE))?;
        let checked = checked.map_err(|status| daemon::failure(&what, &status))?;
        let checked = checked.into_inner();
        let mut look = Look {
            runner: Entry::new(checked.runner.unwrap_or_default()),
            on_github: checked.on_github,
            listed: None,
            data: checked.data,
        };
        // A Linux runner's are looked for once it is stopped, because each machine has a new one.
        if !self.how.local && look.on_github && !look.runner.linux {
            let listed = async {
                let registration = look.registration()?;
                registration.find(self.github(&what).await?, &what).await
            };
            look.listed = listed
                .await
                .map_err(|failure| self.or_local(failure, name))?;
        }
        Ok(look)
    }

    async fn github(&self, what: &str) -> Result<&Connection, Failure> {
        let connect = || github::connect(self.output, Some(self.client), what);
        self.github.get_or_try_init(connect).await
    }

    /// Removes the runner's registration from GitHub, and then has the daemon remove the rest
    /// (RUN-95). Looks again first if a person took time to answer, and whenever the runner turns
    /// out to have been registered again (RUN-68).
    pub async fn remove(&self, mut look: Look, look_first: bool) -> Result<u64, Failure> {
        let name = look.runner.name.clone();
        let what = removing(&name);
        let mut look_again = look_first;
        // Whether there is no way back any more (RUN-97).
        let mut passed = false;
        let or_again = |failure, passed| match passed {
            true => self.or_finish(failure, &name),
            false => failure,
        };
        for _ in 0..LOOKS {
            if look_again {
                let looked = self.look(&name).await;
                look = looked.map_err(|failure| or_again(failure, passed))?;
            }
            look_again = true;
            if look.runner.linux && look.on_github && !self.how.local {
                let forgotten = self.forget_machines(&look).await;
                passed |= forgotten.map_err(|failure| or_again(failure, passed))?;
            }
            if let Some(Listed::Own(id)) = look.listed {
                let forgotten = self.forget(&look, id).await;
                forgotten.map_err(|failure| or_again(failure, passed))?;
                passed = true;
            }
            let request = RemoveRunnerRequest {
                name: name.clone(),
                registrations: look.runner.registrations,
                now: self.how.now,
                registration: Some(match self.how.local {
                    true => Registration::LeaveOnGithub(LeaveOnGithub {}),
                    false => Registration::NotOnGithub(NotOnGithub {}),
                }),
                leave_data: self.how.leave_data,
            };
            let mut daemon = RunnersServiceClient::new(self.client.channel.clone());
            let started = tokio::time::timeout(PATIENCE, daemon.remove_runner(request)).await;
            let started =
                started.map_err(|_| or_again(daemon::no_answer(&what, PATIENCE), passed))?;
            match started {
                Ok(started) => {
                    look.warn_of_another(self.output);
                    return Ok(started.into_inner().operation_id);
                }
                Err(status) if daemon::reason(&status) == Some(Reason::RunnerChanged) => {
                    let again = "The runner was registered again meanwhile. Looking again.";
                    self.output.detail(again);
                }
                Err(status) => return Err(or_again(daemon::failure(&what, &status), passed)),
            }
        }
        let failure = Failure {
            exit: Exit::CommandFailed,
            what,
            why: "it is being registered with GitHub again and again".to_owned(),
            next: "Find out who does that, then run the command again.".to_owned(),
        };
        Err(or_again(failure, passed))
    }

    /// Has GitHub forget the runner's registration: the model's `ClientApiDelete`. A runner that runs
    /// a job is stopped first (RUN-94).
    async fn forget(&self, look: &Look, id: u64) -> Result<(), Failure> {
        let name = &look.runner.name;
        let what = removing(name);
        let connection = self.github(&what).await?;
        let registration = look.registration()?;
        let stops = look.runner.is_busy();
        if stops {
            runners::stop_now(self.output, self.client, &what, name).await?;
        }
        self.output.detail("Removing its registration from GitHub.");
        let forgotten = registration.remove(connection, &what, id).await;
        forgotten.map_err(|mut failure| {
            if stops {
                failure.next += &format!(
                    " The runner was stopped, and its job cancelled. To start it again, run \
                     `fartlek start {name}`."
                );
            }
            self.or_local(failure, name)
        })
    }

    /// Has GitHub forget whatever the machines of a Linux runner have left there (LNX-16). The runner is
    /// stopped first, or its next machine would be registered meanwhile. Returns whether there was any.
    async fn forget_machines(&self, look: &Look) -> Result<bool, Failure> {
        let name = &look.runner.name;
        let what = removing(name);
        // Before anything is stopped, because without GitHub nothing is removed.
        let connection = self.github(&what).await;
        let connection = connection.map_err(|failure| self.or_local(failure, name))?;
        let registration = look.registration()?;
        let found = registration.find_marked(connection, &what).await;
        found.map_err(|failure| self.or_local(failure, name))?;
        let stops = look.runner.may_register();
        if stops {
            runners::stop_now(self.output, self.client, &what, name).await?;
        }
        let forget = async {
            let marked = registration.find_marked(connection, &what).await?;
            if !marked.is_empty() {
                let detail = "Removing what its machines left on GitHub.";
                self.output.detail(detail);
            }
            for id in &marked {
                registration.remove(connection, &what, *id).await?;
            }
            Ok(!marked.is_empty())
        };
        forget.await.map_err(|mut failure: Failure| {
            if stops {
                failure.next += &format!(
                    " The runner was stopped. To start it again, run `fartlek start {name}`."
                );
            }
            self.or_local(failure, name)
        })
    }

    /// Says how to finish a removal that got as far as GitHub (RUN-97).
    fn or_finish(&self, mut failure: Failure, name: &str) -> Failure {
        // Somebody else has finished it.
        if failure.exit == Exit::NoSuchThing {
            return failure;
        }
        failure.next += &format!(
            " Its registration is removed from GitHub already, so it gets no more jobs. To remove \
             the rest, run `fartlek rm {name}{}` again.",
            self.leaving()
        );
        failure
    }

    /// Adds the way out that needs nothing of GitHub.
    fn or_local(&self, mut failure: Failure, name: &str) -> Failure {
        failure.next += &format!(
            " Nothing was removed. To remove it from this machine alone, run `fartlek rm {name} \
             --local{}`.",
            self.leaving()
        );
        failure
    }

    /// The option that a command needs again.
    fn leaving(&self) -> &'static str {
        if self.how.leave_data {
            " --leave-data"
        } else {
            ""
        }
    }
}

impl Look {
    fn registration(&self) -> Result<registration::Registration, Failure> {
        registration::Registration::of(&self.runner, &removing(&self.runner.name))
    }

    /// What there is to agree to.
    fn change(&self, how: How) -> Change {
        let mut steps: Vec<_> = self.runner.cancels().into_iter().collect();
        steps.extend(self.steps(how));
        Change {
            what: removing(&self.runner.name),
            steps,
        }
    }

    /// The same without the job that it may be running.
    pub fn steps(&self, how: How) -> Vec<String> {
        let Entry { name, target, .. } = &self.runner;
        let mut steps = vec![match self.listed {
            _ if !self.on_github => {
                "leave GitHub alone, which has no registration of it".to_owned()
            }
            _ if how.local => {
                format!("leave it registered with {target} on GitHub, if it still is")
            }
            None if self.runner.linux => {
                format!("remove whatever its machines left registered with {target} from GitHub")
            }
            None => format!("leave GitHub alone, which does not list it for {target} any more"),
            Some(Listed::Own(_)) => format!("remove its registration with {target} from GitHub"),
            Some(Listed::Another) => format!(
                "leave alone the runner that GitHub lists as `{name}` for {target}, which \
                 something else registered"
            ),
        }];
        if how.leave_data {
            steps.push("delete its service".to_owned());
            steps.push(leave(&self.data));
        } else {
            steps.push(
                "delete its service, its log, and its directory with all that its jobs left there"
                    .to_owned(),
            );
        }
        if self.runner.linux {
            steps.push("delete the user that Fartlek made for it".to_owned());
        }
        steps
    }

    /// Says that somebody else's runner is on GitHub and stays there (RUN-96).
    fn warn_of_another(&self, output: &Output) {
        let Entry {
            name, target, mark, ..
        } = &self.runner;
        if self.listed == Some(Listed::Another) {
            output.warn(&format!(
                "GitHub still lists a runner called `{name}` for {target}. It was left alone, \
                 because it does not have the label `{mark}`, and so something else registered it. \
                 If it is to go too, remove it at {}.",
                registration::page(&self.runner)
            ));
        }
    }

    /// What `--local` leaves behind.
    fn left_on_github(&self) -> Option<LeftOnGithub> {
        self.on_github.then(|| LeftOnGithub {
            runner: self.runner.name.clone(),
            target: self.runner.target.clone(),
            url: registration::page(&self.runner),
            mark: self.runner.mark.clone(),
        })
    }
}
