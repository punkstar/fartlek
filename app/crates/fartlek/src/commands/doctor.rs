//! `fartlek doctor`
//!
//! The daemon looks at what only it can see: storage, accounts and runners. What is left is found out
//! here, by whoever runs the command: whether the daemon is there and up to date, and whether the
//! person is signed in to GitHub, which the daemon never knows (D-007). So this also has something to
//! say when no daemon runs, and after Fartlek was removed.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use clap::{Args, Subcommand};
use fartlek_core::finding;
use fartlek_core::runner::KEEPER;
use fartlek_platform::{DaemonServiceStatus, Error, OperatingSystem};
use serde::Serialize;

use super::accepting::{self, AcceptArgs};
use super::auth;
use super::service::{MachineArgs, Target};
use crate::daemon::{self, CLIENT_VERSION, Client, Installed, Machine};
use crate::failure::{Exit, Failure};
use crate::findings::{self, Finding, Findings, Unchecked};
use crate::github;
use crate::output::{Output, ResultArgs};
use crate::runners;
use crate::table::printable;

const WHAT: &str = "look at this machine";

#[derive(Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct DoctorArgs {
    #[command(subcommand)]
    command: Option<DoctorCommand>,

    #[command(flatten)]
    machine: MachineArgs,

    #[command(flatten)]
    result: ResultArgs,
}

#[derive(Subcommand)]
enum DoctorCommand {
    /// Accept a warning about an account, so that it needs nobody any more.
    Accept(AcceptArgs),
}

/// What it prints.
#[derive(Serialize)]
struct Health {
    /// Whether there is nothing to do, and nothing that could not be checked.
    healthy: bool,
    client_version: &'static str,
    /// `null` if no daemon answers.
    daemon_version: Option<String>,
    /// Who the person is on GitHub. `null` if GitHub did not say.
    login: Option<String>,
    /// How many runners there are. `null` if nobody could say.
    runners: Option<usize>,
    /// What is still on this machine without a daemon. `null` if one is installed, or if that is not
    /// known.
    left: Option<Left>,
    #[serde(flatten)]
    findings: Findings,
}

/// What Fartlek left on a machine that has no daemon any more, or never had one (CLI-55).
#[derive(Serialize)]
struct Left {
    /// The runners that have a service. `null` if the system did not say.
    services: Option<Vec<String>>,
    /// The users that Fartlek made. `null` if the system did not say.
    users: Option<Vec<String>>,
    /// The copy of the program that the daemon was. `null` if there is none.
    program: Option<PathBuf>,
    /// `null` if there is none.
    state_directory: Option<PathBuf>,
}

/// How far the daemon was reached.
enum Daemon {
    Answers(Client),
    /// Nobody is meant to answer.
    NotInstalled,
    Silent,
}

pub async fn run(output: &Output, socket: Option<&Path>, args: &DoctorArgs) -> Result<(), Failure> {
    if let Some(DoctorCommand::Accept(args)) = &args.command {
        return accepting::run(output, socket, args).await;
    }
    let (health, target) = examine(output, socket, &args.machine).await?;
    output.page(&args.result, &health, |_| health.page(&target.machine))?;
    match health.findings.in_short() {
        None => Ok(()),
        Some(counts) => Err(Failure {
            exit: Exit::SomeFailed,
            what: "say that all is well".to_owned(),
            why: counts,
            next: "`fartlek doctor` lists each of them, with what to do.".to_owned(),
        }),
    }
}

/// What `fartlek doctor` finds on this machine, for the terminal interface.
pub async fn look(output: &Output, socket: Option<&Path>) -> Result<Findings, Failure> {
    let (health, _) = examine(output, socket, &MachineArgs::default()).await?;
    Ok(health.findings)
}

async fn examine(
    output: &Output,
    socket: Option<&Path>,
    machine: &MachineArgs,
) -> Result<(Health, Target), Failure> {
    let target = Target::new(WHAT, machine)?;
    // As for `daemon status`: a socket that was named is another daemon's, and this machine's service
    // is not about that one.
    let named = socket.filter(|_| !machine.is_pretend());
    let socket = match named {
        Some(socket) => socket.to_owned(),
        None => target.socket()?,
    };

    let mut findings = Findings::default();
    let service = match named {
        Some(_) => None,
        None => look_at_service(&target, &mut findings).await,
    };
    let daemon = look_at_daemon(&target, named, &socket, service.as_ref(), &mut findings).await;
    let left = match &daemon {
        Daemon::NotInstalled => Some(Left::look(&target, &mut findings).await?),
        _ => None,
    };
    let client = match &daemon {
        Daemon::Answers(client) => Some(client),
        Daemon::NotInstalled | Daemon::Silent => None,
    };
    let runners = match client {
        Some(client) => ask_daemon(output, client, &mut findings).await,
        None => None,
    };
    let whose = match (client, named, &target.machine) {
        (Some(client), ..) if client.info.simulated => GitHubIs::Fake(client),
        // Whoever named a socket, or a pretend machine, may mean one with a GitHub of its own. The
        // person's own token has nothing to do with that (GH-9).
        (None, Some(_), _) | (_, _, Machine::Pretend(_)) => GitHubIs::Unknown,
        _ => GitHubIs::Real,
    };
    let targets = runners.iter().flatten();
    let targets = targets.map(|runner| runner.target.clone()).collect();
    let login = match whose {
        GitHubIs::Unknown => {
            // Without a daemon there is nothing to sign in to.
            if !matches!(daemon, Daemon::NotInstalled) {
                findings.unchecked.push(unchecked(
                    &["GH-4", "GH-6", "GH-8"],
                    "Which GitHub this daemon's clients use is known once it answers.",
                ));
            }
            None
        }
        GitHubIs::Fake(client) => sign_in(output, Some(client), targets, &mut findings).await,
        GitHubIs::Real => sign_in(output, None, targets, &mut findings).await,
    };

    let health = Health {
        healthy: findings.are_none(),
        client_version: CLIENT_VERSION,
        daemon_version: client.map(|client| client.info.version.clone()),
        login,
        runners: runners.map(|runners| runners.len()),
        left,
        findings,
    };
    Ok((health, target))
}

enum GitHubIs<'a> {
    Real,
    /// The one of this simulated daemon.
    Fake(&'a Client),
    Unknown,
}

/// The service of this machine's daemon. `None` if the system does not say, which is then said.
async fn look_at_service(
    target: &Target,
    findings: &mut Findings,
) -> Option<Option<DaemonServiceStatus>> {
    match target.platform.daemon_service.inspect().await {
        Ok(service) => Some(service),
        Err(error) => {
            let why = target.failure(WHAT, &error).why;
            findings.unchecked.push(unchecked(
                &["DMN-2"],
                &format!("Nobody knows whether the daemon is installed, because {why}."),
            ));
            None
        }
    }
}

/// Whether the daemon answers, starts with the machine, and is the same version as this program.
async fn look_at_daemon(
    target: &Target,
    named: Option<&Path>,
    socket: &Path,
    service: Option<&Option<DaemonServiceStatus>>,
    findings: &mut Findings,
) -> Daemon {
    let machine = &target.machine;
    let found = service.and_then(Option::as_ref);
    let daemon = match daemon::ask(socket).await {
        Ok(client) => {
            let by_hand = match service {
                Some(None) => Some("install"),
                Some(Some(found)) if !found.running => Some("restart"),
                _ => None,
            };
            findings.findings.extend(by_hand.map(|command| {
                let command = machine.command(command);
                let next = format!("Stop it where it was started, then run `{command}`.");
                Finding::new(
                    "DMN-2",
                    "The daemon that answers was started by hand.",
                    "It does not start again with this machine.",
                    &next,
                    None,
                )
            }));
            Daemon::Answers(client)
        }
        Err(problem) => {
            let installed = match service {
                Some(Some(_)) => Installed::Yes,
                Some(None) => Installed::No,
                None => Installed::Unknown,
            };
            let refused = problem.is_refusal();
            let system = OperatingSystem::CURRENT;
            let chosen = named.is_some();
            let Failure { why, next, .. } =
                daemon::why_not(problem, socket, chosen, installed, system, machine);
            let command = match installed {
                _ if refused => None,
                Installed::Yes => Some(machine.command("restart")),
                Installed::No => Some(machine.command("install")),
                Installed::Unknown => None,
            };
            findings.findings.push(Finding::new(
                if refused { "DMN-22" } else { "DMN-2" },
                &format!("The daemon cannot be reached, because {why}."),
                "Nobody can add, change or remove runners without it.",
                &next,
                command.filter(|command| next.contains(command)),
            ));
            match installed {
                Installed::No if !refused => Daemon::NotInstalled,
                _ => {
                    findings.unchecked.push(unchecked(
                        &finding::BY_THE_DAEMON,
                        "Only the daemon can look at storage, accounts and runners.",
                    ));
                    Daemon::Silent
                }
            }
        }
    };
    // One that does not answer is still the version that was installed.
    let (version, simulated) = match &daemon {
        Daemon::Answers(client) => (Some(&*client.info.version), client.info.simulated),
        _ => (found.and_then(|found| found.version.as_deref()), false),
    };
    let known = match (named, machine) {
        (Some(_), _) if simulated => None,
        _ => Some(machine),
    };
    let differs = version.and_then(|version| daemon::version_differs(version, known));
    findings.findings.extend(differs.map(|differs| {
        Finding::new(
            "DMN-61",
            &differs.what,
            "What only the newer one knows does not work until then.",
            &differs.next,
            differs.command,
        )
    }));
    daemon
}

/// What the daemon finds, and its runners.
async fn ask_daemon(
    output: &Output,
    client: &Client,
    findings: &mut Findings,
) -> Option<Vec<runners::Entry>> {
    match findings::list(client).await {
        Ok(Some(found)) => findings.add(found),
        Ok(None) => findings.unchecked.push(unchecked(
            &finding::BY_THE_DAEMON,
            "The daemon is an older one, which does not look for what is wrong.",
        )),
        Err(Failure { why, .. }) => findings.unchecked.push(unchecked(
            &finding::BY_THE_DAEMON,
            &format!("The daemon did not look at storage, accounts and runners, because {why}."),
        )),
    }
    match runners::list(client).await {
        Ok(runners) => Some(runners),
        Err(Failure { why, .. }) => {
            output.detail(&format!("The runners are not known, because {why}."));
            findings.unchecked.push(unchecked(
                &["GH-4"],
                &format!(
                    "Which targets the token has to manage the runners of is not known, because \
                     {why}."
                ),
            ));
            None
        }
    }
}

/// Whether the person is signed in to GitHub, and can manage the runners of these targets (GH-4).
/// Returns who it is.
async fn sign_in(
    output: &Output,
    client: Option<&Client>,
    targets: BTreeSet<String>,
    findings: &mut Findings,
) -> Option<String> {
    const WITHOUT: &str = "Runners cannot be added, repaired or removed without GitHub.";
    let mut fails = |rule: &'static str, what: &str, failure: Failure| {
        let Failure {
            exit, why, next, ..
        } = failure;
        if exit == Exit::SignIn {
            let what = format!("{what}, because {why}.");
            findings
                .findings
                .push(Finding::new(rule, &what, WITHOUT, &next, None));
        } else {
            findings.unchecked.push(unchecked(
                &[rule, "GH-4"],
                &format!("Nobody knows who you are on GitHub, because {why}. {next}"),
            ));
        }
    };
    let connection = match github::connect(output, client, WHAT).await {
        Ok(connection) => connection,
        Err(failure) => {
            fails("GH-6", "You are not signed in to GitHub", failure);
            return None;
        }
    };
    let login = match connection.github.who_am_i().await {
        Ok(me) => me.login,
        Err(error) => {
            let failure = connection.failure(WHAT, &error);
            fails("GH-8", "You are not signed in to GitHub", failure);
            return None;
        }
    };
    for access in auth::check(&connection, targets).await {
        let target = &access.target;
        let Some(why) = &access.why else { continue };
        match access.can_manage_runners {
            Some(_) => findings.findings.push(Finding::new(
                "GH-4",
                &format!("As {login}, you cannot manage the runners of {target}, because {why}."),
                "You can neither add runners there, nor repair or remove the ones there are.",
                &access.next,
                None,
            )),
            None => findings.unchecked.push(unchecked(
                &["GH-4"],
                &format!(
                    "Nobody knows whether you can manage the runners of {target}, because {why}. {}",
                    access.next
                ),
            )),
        }
    }
    Some(login)
}

fn unchecked(rules: &[&str], why: &str) -> Unchecked {
    Unchecked {
        rules: rules.iter().map(|rule| (*rule).to_owned()).collect(),
        about: vec![],
        why: why.to_owned(),
    }
}

impl Left {
    /// Looks for everything that Fartlek puts on a machine, apart from what is in its own files. Those
    /// are root's, and only a daemon opens the store.
    async fn look(target: &Target, findings: &mut Findings) -> Result<Self, Failure> {
        let platform = &target.platform;
        let mut not_known = |what: &str, error: &Error| {
            let why = target.failure(WHAT, error).why;
            findings.unchecked.push(unchecked(
                &["CLI-55"],
                &format!("Nobody knows {what}, because {why}."),
            ));
        };
        let services = platform.supervisor.list().await;
        let services = services
            .inspect_err(|error| not_known("whether a runner still has a service", error))
            .ok()
            .map(|names| names.iter().map(|name| name.as_str().to_owned()).collect());
        let users = platform.managed_users.list().await;
        let users = users
            .inspect_err(|error| not_known("whether a user is left that Fartlek made", error))
            .ok();
        let paths = target.paths(WHAT)?;
        // What cannot be looked at is there.
        let there = |path: PathBuf| path.try_exists().unwrap_or(true).then_some(path);
        let left = Self {
            services,
            users,
            program: there(paths.daemon_program),
            state_directory: there(paths.state_dir),
        };
        findings.findings.extend(left.finding(&target.machine));
        Ok(left)
    }

    /// What works on its own, or takes up a name, and nothing looks after any more.
    fn finding(&self, machine: &Machine) -> Option<Finding> {
        let services = self.services.iter().flatten();
        let services = services.map(|name| match &**name {
            KEEPER => "the key keeper, which `sudo fartlek linux disconnect` removes".to_owned(),
            name => format!("the service of the runner `{name}`"),
        });
        let users = self.users.iter().flatten();
        let users = users.map(|name| format!("the user `{name}`"));
        let program = self.program.iter();
        let program = program.map(|path| format!("the program {}", path.display()));
        let left: Vec<_> = services.chain(users).chain(program).collect();
        (!left.is_empty()).then(|| {
            Finding::new(
                "CLI-55",
                &format!(
                    "The daemon is gone, and this is still here: {}.",
                    left.join(", ")
                ),
                "Nothing looks after it any more.",
                &format!(
                    "To remove it, run `{}` again. Then remove every runner with `fartlek rm` and \
                     every account with `fartlek account rm`, and run `{}`.",
                    machine.command("install"),
                    machine.command("uninstall")
                ),
                None,
            )
        })
    }

    /// Whether everything that could be left was looked for, and is not there.
    fn is_nothing(&self) -> bool {
        self.services.as_ref().is_some_and(Vec::is_empty)
            && self.users.as_ref().is_some_and(Vec::is_empty)
            && self.program.is_none()
            && self.state_directory.is_none()
    }

    /// Says that nothing is left, if that is so, or that its own files are.
    fn sentences(&self, machine: &Machine) -> Option<String> {
        if self.is_nothing() {
            return Some(
                "Nothing of Fartlek's is left on this machine: no service, no program, no user that it \
                 made and no directory."
                    .to_owned(),
            );
        }
        let dir = self.state_directory.as_ref()?;
        Some(format!(
            "Its own files are still in {}. `{}` deletes them, unless there is something of somebody's \
             among them: a runner or an account that was not removed, or what Fartlek does not know. \
             It says what that is and what removes it.",
            dir.display(),
            machine.command("uninstall")
        ))
    }
}

impl Health {
    fn page(&self, machine: &Machine) -> String {
        let left = self.left.iter().filter_map(|left| left.sentences(machine));
        let mut paragraphs: Vec<_> = self.findings.paragraphs().chain(left).collect();
        if paragraphs.is_empty() {
            paragraphs.push(self.all_is_well());
        }
        let notes = self.findings.notes.iter();
        paragraphs.extend(notes.map(|note| format!("{}: {}", note.rule, note.text)));
        let now = SystemTime::now();
        let accepted = self.findings.accepted.iter().map(|accepted| {
            let Finding {
                rule, what, next, ..
            } = &accepted.finding;
            format!("{rule}, accepted: {what} {} {next}", accepted.by_whom(now))
        });
        paragraphs.extend(accepted);
        let lines = paragraphs.iter().map(|text| printable(text) + "\n");
        lines.collect::<Vec<_>>().join("\n")
    }

    fn all_is_well(&self) -> String {
        let what = match self.runners {
            None | Some(0) => {
                "the daemon, storage and accounts. There are no runners yet".to_owned()
            }
            Some(1) => "the daemon, storage, accounts and 1 runner".to_owned(),
            Some(count) => format!("the daemon, storage, accounts and {count} runners"),
        };
        let who = self.login.as_deref().unwrap_or("somebody");
        format!("All is well with {what}. You are signed in to GitHub as {who}.")
    }
}
