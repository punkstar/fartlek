//! `fartlek daemon install`, `uninstall`, `restart` and `status`.
//!
//! They have to work when no daemon does, so they ask the operating system themselves, through the
//! platform seam. Only `doctor` does too. Which machine they change is decided in one place,
//! [`Target::new`]: this one, or with `--simulate` the pretend one in a directory.

use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::Args;
use fartlek_api::daemon::v1::GetInfoResponse;
use fartlek_core::runner::KEEPER;
use fartlek_core::storage::{StorageId, StorageRecord, StorageRoot};
use fartlek_daemon::leaving::{self, Files, Recorded};
use fartlek_platform::fake::FakePlatform;
use fartlek_platform::{DaemonServiceStatus, Error, OperatingSystem, Paths, Platform, ServiceName};
use serde::Serialize;
use tokio::time::{Instant, sleep};

use crate::accounts;
use crate::ask::{AskArgs, Change, DryRunArgs, confirm_changes, show_changes};
use crate::daemon::{self, Installed, Machine};
use crate::failure::{Exit, Failure};
use crate::output::{Output, Report, ResultArgs};
use crate::runners;
use crate::running::for_a_shell;
use crate::storage;
use crate::table::{Cell, Column, Table};

mod left;

use left::{Left, Own};

/// How long a daemon that was just started gets until it answers.
const START: Duration = Duration::from_secs(30);

const ASK_EVERY: Duration = Duration::from_millis(50);

const INSTALL: &str = "install the daemon";
const UNINSTALL: &str = "remove the daemon's service";
const RESTART: &str = "restart the daemon";
const STATUS: &str = "look at the daemon";

/// Which machine a command is about.
#[derive(Args, Default)]
pub(super) struct MachineArgs {
    /// Do this on the pretend machine in `--dir`, and leave this one alone. Needs no root.
    #[arg(long, requires = "dir")]
    simulate: bool,

    /// The pretend machine's directory, which must exist.
    #[arg(long, requires = "simulate", value_name = "DIRECTORY")]
    dir: Option<PathBuf>,
}

impl MachineArgs {
    pub(super) fn is_pretend(&self) -> bool {
        self.simulate
    }
}

#[derive(Args)]
pub struct InstallArgs {
    #[command(flatten)]
    machine: MachineArgs,

    #[command(flatten)]
    dry_run: DryRunArgs,

    #[command(flatten)]
    ask: AskArgs,

    #[command(flatten)]
    result: ResultArgs,
}

#[derive(Args)]
pub struct UninstallArgs {
    #[command(flatten)]
    machine: MachineArgs,

    #[command(flatten)]
    dry_run: DryRunArgs,

    #[command(flatten)]
    ask: AskArgs,

    #[command(flatten)]
    result: ResultArgs,
}

#[derive(Args)]
pub struct RestartArgs {
    #[command(flatten)]
    machine: MachineArgs,

    #[command(flatten)]
    dry_run: DryRunArgs,

    #[command(flatten)]
    result: ResultArgs,
}

#[derive(Args)]
pub struct StatusArgs {
    #[command(flatten)]
    machine: MachineArgs,

    #[command(flatten)]
    result: ResultArgs,
}

/// The machine that a command is about.
pub(super) struct Target {
    pub(super) machine: Machine,
    pub(super) platform: Platform,
}

/// What `install` and `restart` print.
#[derive(Serialize)]
struct Started {
    /// Always, because both start the daemon anew.
    changed: bool,
    /// What the service runs.
    program: String,
    /// What `install` made that from.
    #[serde(skip_serializing_if = "Option::is_none")]
    copied_from: Option<String>,
    version: String,
    socket: String,
}

/// What `uninstall` prints.
#[derive(Serialize)]
struct Removed {
    /// Whether there was a service.
    changed: bool,
    /// The directories that were deleted.
    deleted: Vec<String>,
    left: Left,
}

#[derive(Serialize)]
struct Status {
    client: Client,
    /// `null` when the daemon could not be reached.
    daemon: Option<Daemon>,
    service: Service,
    socket: String,
}

#[derive(Serialize)]
struct Client {
    version: &'static str,
}

#[derive(Serialize)]
struct Daemon {
    version: String,
    api_version: String,
    simulated: bool,
}

#[derive(Serialize)]
struct Service {
    /// `null` when that is not known.
    installed: Option<bool>,
    running: Option<bool>,
    program: Option<String>,
    /// The version of that program. The daemon that answers may still be another.
    version: Option<String>,
}

/// `typed` is the command line as the person gave it.
pub async fn install(
    output: &Output,
    socket: Option<&Path>,
    args: &InstallArgs,
    typed: &[String],
) -> Result<(), Failure> {
    let target = Target::to_change(INSTALL, socket, &args.machine)?;
    // To see what it would do takes no root.
    if !args.dry_run.dry_run {
        target.require_root(INSTALL, typed)?;
    }
    let program = std::env::current_exe().and_then(|program| program.canonicalize());
    let program = program.map_err(|error| Failure {
        exit: Exit::CommandFailed,
        what: INSTALL.to_owned(),
        why: format!("this program does not find itself: {error}"),
        next: "Run it again by its whole path.".to_owned(),
    })?;
    let copy = target.paths(INSTALL)?.daemon_program;
    let found = target.may_install(&copy).await?;
    let changes = [change_to_install(found.as_ref(), &program, &copy)];
    if args.dry_run.dry_run {
        return show_changes(output, &args.result, &changes);
    }
    // Putting a newer copy in place of an older one is what installing again is for. A service that
    // runs anything else is another program's (CLI-20).
    if found.as_ref().is_some_and(|found| found.program != copy) {
        confirm_changes(output, &args.ask, INSTALL, &changes)?;
    }
    target.install(&program).await?;
    let info = target.answers(START).await?;
    let start = match found {
        None => "The daemon is installed and running.",
        Some(_) => "The daemon was installed again and is running.",
    };
    let text = format!(
        "{start} It is {}, version {}, a copy of {}, and starts whenever this machine does.{}",
        copy.display(),
        info.version,
        program.display(),
        target.how_to_reach()?
    );
    let done = Started {
        changed: true,
        program: copy.to_string_lossy().into_owned(),
        copied_from: Some(program.to_string_lossy().into_owned()),
        version: info.version,
        socket: target.socket()?.to_string_lossy().into_owned(),
    };
    output.outcome(&args.result, &done, &text)
}

pub async fn uninstall(
    output: &Output,
    socket: Option<&Path>,
    args: &UninstallArgs,
    typed: &[String],
) -> Result<(), Failure> {
    let target = Target::to_change(UNINSTALL, socket, &args.machine)?;
    if !args.dry_run.dry_run {
        target.require_root(UNINSTALL, typed)?;
    }
    let found = target.look(UNINSTALL).await?;
    let changed = found.is_some();
    target.require_no_runners().await?;
    let paths = target.paths(UNINSTALL)?;
    let running = found.is_some_and(|found| found.running);
    let files = target.own_files(&paths, running).await;
    let copy = changed.then_some(&*paths.daemon_program);
    let is_root = target.platform.daemon_service.caller_is_root();
    let change = target.own(&paths, &files).change(copy, is_root);
    let changes: Vec<_> = change.into_iter().collect();
    if args.dry_run.dry_run {
        return show_changes(output, &args.result, &changes);
    }
    if !changes.is_empty() {
        // Somebody may have started one meanwhile.
        if confirm_changes(output, &args.ask, UNINSTALL, &changes)? {
            target.require_no_runners().await?;
        }
    }
    target.uninstall(changed).await?;
    // What was said to stay does, whatever has changed since (CLI-20). The rest is looked at once more
    // before it is deleted, because an operation that was in progress could have added something.
    let files = match files.stay() {
        true => files,
        false => target.delete_own_files(&paths).await?,
    };
    let own = target.own(&paths, &files);
    let start = match changed {
        true => "The daemon is not installed any more.",
        false => "The daemon was not installed.",
    };
    let text = format!("{start}{}", own.sentences());
    let removed = Removed {
        changed,
        deleted: own.deleted(),
        left: own.left(),
    };
    output.outcome(&args.result, &removed, &text)
}

pub async fn restart(
    output: &Output,
    socket: Option<&Path>,
    args: &RestartArgs,
    typed: &[String],
) -> Result<(), Failure> {
    let target = Target::to_change(RESTART, socket, &args.machine)?;
    if !args.dry_run.dry_run {
        target.require_root(RESTART, typed)?;
    }
    let found = target.may_restart().await?;
    if args.dry_run.dry_run {
        let what = match found.running {
            true => "stop the daemon and start it again",
            false => "start the daemon",
        };
        let change = Change {
            what: what.to_owned(),
            steps: vec!["leave the runners running".to_owned()],
        };
        return show_changes(output, &args.result, &[change]);
    }
    let restarted = target.platform.daemon_service.restart().await;
    restarted.map_err(|error| target.failure(RESTART, &error))?;
    let info = target.answers(START).await?;
    let text = format!(
        "The daemon was {}. Its version is {}. The runners were left as they were.",
        if found.running {
            "restarted"
        } else {
            "started"
        },
        info.version
    );
    let done = Started {
        changed: true,
        program: found.program.to_string_lossy().into_owned(),
        copied_from: None,
        version: info.version,
        socket: target.socket()?.to_string_lossy().into_owned(),
    };
    output.outcome(&args.result, &done, &text)
}

/// Prints what there is to say even when the daemon cannot be reached, and then fails.
pub async fn status(
    output: &Output,
    socket: Option<&Path>,
    args: &StatusArgs,
) -> Result<(), Failure> {
    let target = Target::new(STATUS, &args.machine)?;
    // A socket that was named is another daemon's, and this machine's service is not about that.
    let named = socket.filter(|_| !args.machine.simulate);
    let (socket, service) = match named {
        Some(socket) => (socket.to_owned(), None),
        None => {
            let service = target.platform.daemon_service.inspect().await;
            (target.socket()?, Some(service))
        }
    };
    let asked = daemon::ask(&socket).await;
    let known = service.as_ref().and_then(|service| service.as_ref().ok());
    let found = known.and_then(Option::as_ref);
    let status = Status {
        client: Client {
            version: daemon::CLIENT_VERSION,
        },
        daemon: asked.as_ref().ok().map(|client| Daemon {
            version: client.info.version.clone(),
            api_version: client.info.api_version.clone(),
            simulated: client.info.simulated,
        }),
        service: Service {
            installed: known.map(Option::is_some),
            running: known.map(|found| found.as_ref().is_some_and(|found| found.running)),
            program: found.map(|found| found.program.to_string_lossy().into_owned()),
            version: found.and_then(|found| found.version.clone()),
        },
        socket: socket.to_string_lossy().into_owned(),
    };
    output.result(&args.result, &status)?;

    if let Some(Err(error)) = &service {
        let Failure { why, next, .. } = target.failure(STATUS, error);
        output.warn(&format!(
            "Could not look at the daemon's service, because {why}. {next}"
        ));
    }
    let installed = match known {
        Some(Some(_)) => Installed::Yes,
        Some(None) => Installed::No,
        None => Installed::Unknown,
    };
    let client = asked.map_err(|problem| {
        let system = OperatingSystem::CURRENT;
        daemon::why_not(
            problem,
            &socket,
            named.is_some(),
            installed,
            system,
            &target.machine,
        )
    })?;
    if let Some(warning) = daemon::other_version(&client.info, Some(&target.machine)) {
        output.warn(&warning);
    }
    let started_by_hand = "The daemon that answers was started by hand, so it does not start with \
                           this machine.";
    match known {
        Some(None) => output.warn(&format!(
            "{started_by_hand} Stop it, then install it with `{}`.",
            target.machine.command("install")
        )),
        Some(Some(found)) if !found.running => output.warn(&format!(
            "{started_by_hand} Stop it, then start the one that is installed with `{}`.",
            target.machine.command("restart")
        )),
        _ => {}
    }
    Ok(())
}

impl Target {
    /// The only place that decides between the real machine and a pretend one.
    pub(super) fn new(what: &str, args: &MachineArgs) -> Result<Self, Failure> {
        let dir = match (args.simulate, &args.dir) {
            (false, None) => {
                return Ok(Self {
                    machine: Machine::This,
                    platform: fartlek_platform::native(),
                });
            }
            (true, Some(dir)) => dir,
            // The parser lets neither through. If it did, this would not touch the real machine.
            _ => {
                return Err(Failure {
                    exit: Exit::WrongCommandLine,
                    what: what.to_owned(),
                    why: "`--simulate` and `--dir` only work together".to_owned(),
                    next: "Give both for a pretend machine, or neither for this one.".to_owned(),
                });
            }
        };
        let pretend = std::path::absolute(dir)
            .map_err(|error| error.to_string())
            .and_then(|dir| {
                let fake = FakePlatform::new(&dir).map_err(|error| error.to_string())?;
                Ok((dir, fake))
            });
        let (dir, fake) = pretend.map_err(|why| Failure {
            exit: Exit::CommandFailed,
            what: what.to_owned(),
            why: why.trim_end_matches('.').to_owned(),
            next: "Name a directory that exists with `--dir`.".to_owned(),
        })?;
        fake.act_for_a_command();
        Ok(Self {
            machine: Machine::Pretend(dir),
            platform: fake.platform(),
        })
    }

    /// The same for a command that changes something. Whoever named a socket is using some other
    /// daemon, which is usually a pretend one, and must not change this machine by accident.
    pub(super) fn to_change(
        what: &str,
        socket: Option<&Path>,
        args: &MachineArgs,
    ) -> Result<Self, Failure> {
        if socket.is_some() && !args.simulate {
            return Err(Failure {
                exit: Exit::WrongCommandLine,
                what: what.to_owned(),
                why: "`--socket` or `FARTLEK_SOCKET` names another daemon, and this command \
                      changes this machine's own"
                    .to_owned(),
                next: "Leave both out to change this machine, or name a pretend machine with \
                       `--simulate --dir <directory>`."
                    .to_owned(),
            });
        }
        Self::new(what, args)
    }

    pub(super) fn require_root(&self, what: &str, typed: &[String]) -> Result<(), Failure> {
        if self.platform.daemon_service.caller_is_root() {
            return Ok(());
        }
        Err(Failure {
            exit: Exit::CommandFailed,
            what: what.to_owned(),
            why: "only root can change the services of a machine".to_owned(),
            next: format!("Run `{}`.", with_sudo(typed)),
        })
    }

    pub(super) fn paths(&self, what: &str) -> Result<Paths, Failure> {
        let paths = self.platform.layout.paths();
        paths.map_err(|error| self.failure(what, &error))
    }

    pub(super) fn socket(&self) -> Result<PathBuf, Failure> {
        Ok(self.paths(STATUS)?.socket)
    }

    pub(super) async fn look(&self, what: &str) -> Result<Option<DaemonServiceStatus>, Failure> {
        let found = self.platform.daemon_service.inspect().await;
        found.map_err(|error| self.failure(what, &error))
    }

    /// Makes sure that the daemon can be installed as this copy. Which program that is made from, and
    /// who can change that one, does not matter: copying it is what makes it safe (D-014). Returns the
    /// service that is there.
    async fn may_install(&self, copy: &Path) -> Result<Option<DaemonServiceStatus>, Failure> {
        if let Some(path) = self.changeable(INSTALL, copy).await? {
            return Err(changeable_place(INSTALL, copy, &path));
        }
        let found = self.look(INSTALL).await?;
        let running = found.as_ref().is_some_and(|found| found.running);
        self.require_no_other(INSTALL, running).await?;
        Ok(found)
    }

    async fn may_restart(&self) -> Result<DaemonServiceStatus, Failure> {
        let found = self.look(RESTART).await?;
        let found = found.ok_or_else(|| self.failure(RESTART, &Error::DaemonNotInstalled))?;
        if let Some(path) = self.changeable(RESTART, &found.program).await? {
            let mut failure = changeable_place(RESTART, &found.program, &path);
            // Then the service was made by something else.
            if found.program != self.paths(RESTART)?.daemon_program {
                failure.next = format!(
                    "Run `{}`, which has the daemon run a copy that only root can change.",
                    self.machine.command("install")
                );
            }
            return Err(failure);
        }
        self.require_no_other(RESTART, found.running).await?;
        Ok(found)
    }

    /// What of this path somebody else than root could change, if anything.
    async fn changeable(&self, what: &str, program: &Path) -> Result<Option<PathBuf>, Failure> {
        let changeable = self.platform.daemon_service.changeable_by_others(program);
        let changeable = changeable.await;
        changeable.map_err(|error| self.failure(what, &error))
    }

    /// Refuses if a daemon answers that is not the service's. Only one can run (DMN-5), so the
    /// service's own could not start.
    async fn require_no_other(&self, what: &str, service_runs: bool) -> Result<(), Failure> {
        if service_runs || !daemon::is_there(&self.socket()?).await {
            return Ok(());
        }
        Err(Failure {
            exit: Exit::CommandFailed,
            what: what.to_owned(),
            why: "a daemon that was started by hand is running, and there can only be one"
                .to_owned(),
            next: "Stop that one, with Ctrl-C where it was started, then run the command again."
                .to_owned(),
        })
    }

    async fn install(&self, program: &Path) -> Result<(), Failure> {
        let service = &self.platform.daemon_service;
        let installed = service.install(program, daemon::CLIENT_VERSION).await;
        installed.map_err(|error| self.failure(INSTALL, &error))?;
        self.restart_key_keeper().await
    }

    /// It runs the same program, and would go on with the old one until this machine restarts.
    async fn restart_key_keeper(&self) -> Result<(), Failure> {
        let supervisor = &self.platform.supervisor;
        let restarted = async {
            let name: ServiceName = KEEPER.parse()?;
            if supervisor.inspect(&name).await?.is_some() {
                supervisor.stop(&name).await?;
                supervisor.start(&name).await?;
            }
            Ok(())
        };
        let restarted: fartlek_platform::Result<()> = restarted.await;
        restarted.map_err(|error| self.failure(INSTALL, &error))
    }

    /// Done even if nothing seems to be there, so that it finishes what was interrupted. `installed`
    /// is whether there is a service.
    ///
    /// An operation that is in progress can make a runner's service until the daemon has gone. So the
    /// daemon is stopped first, and nothing is deleted if there is one then (DMN-14).
    async fn uninstall(&self, installed: bool) -> Result<(), Failure> {
        let service = &self.platform.daemon_service;
        let stopped = service.stop().await;
        stopped.map_err(|error| self.failure(UNINSTALL, &error))?;
        let looked = self.require_no_runners().await;
        looked.map_err(|mut failure| {
            if installed {
                let before = match failure.exit {
                    Exit::Refused => {
                        "An operation was still in progress, and made this while the daemon was \
                         stopping. Nothing was deleted."
                    }
                    _ => "The daemon was stopped, and nothing was deleted.",
                };
                failure.next = format!("{before} {}", failure.next);
            }
            failure
        })?;
        let removed = service.remove().await;
        removed.map_err(|error| self.failure(UNINSTALL, &error))
    }

    /// Waits until the daemon answers.
    async fn answers(&self, patience: Duration) -> Result<GetInfoResponse, Failure> {
        let paths = self.paths(STATUS)?;
        let given_up = Instant::now() + patience;
        loop {
            if let Ok(client) = daemon::ask(&paths.socket).await {
                return Ok(client.info);
            }
            if Instant::now() >= given_up {
                break;
            }
            sleep(ASK_EVERY).await;
        }
        let log = match &paths.daemon_log {
            Some(log) => format!("Its log, {}, says why.", log.display()),
            None => "Its log, which is in the journal, says why.".to_owned(),
        };
        Err(Failure {
            exit: Exit::DaemonUnreachable,
            what: "reach the daemon that was started".to_owned(),
            why: format!(
                "it did not answer at {} within {} seconds",
                paths.socket.display(),
                patience.as_secs()
            ),
            next: format!(
                "It is still installed. {log} Then run `{}`.",
                self.machine.command("restart")
            ),
        })
    }

    /// Refuses while any runner has a service (DMN-14). It runs the shim from the installed copy, so
    /// without that copy it could not start again, and nothing would look after it.
    async fn require_no_runners(&self) -> Result<(), Failure> {
        let runners = self.platform.supervisor.list().await;
        let runners = runners.map_err(|error| self.failure(UNINSTALL, &error))?;
        let names: Vec<_> = runners.iter().map(ServiceName::as_str).collect();
        // It goes last, because Linux runners need it.
        if names == [KEEPER] {
            return Err(Failure {
                exit: Exit::Refused,
                what: UNINSTALL.to_owned(),
                why: "the GitHub App for Linux runners is still connected".to_owned(),
                next: format!(
                    "Run `{}`, then run the command again.",
                    self.machine.command_of("linux", "disconnect")
                ),
            });
        }
        let names: Vec<_> = names.into_iter().filter(|name| *name != KEEPER).collect();
        let (these, them, which) = match names[..] {
            [] => return Ok(()),
            [name] => ("this runner still has a service that needs it", "it", name),
            _ => (
                "these runners still have services that need it",
                "them",
                "--all",
            ),
        };
        let socket = self.socket()?;
        // Only the daemon can stop a runner.
        let first = if daemon::is_there(&socket).await {
            String::new()
        } else {
            let start = match self.look(UNINSTALL).await? {
                Some(_) => "restart",
                None => "install",
            };
            let start = self.machine.command(start);
            format!("The daemon is not running, so start it first with `{start}`. ")
        };
        let on = self.on(&socket);
        Err(Failure {
            exit: Exit::Refused,
            what: UNINSTALL.to_owned(),
            why: format!("{these}: {}", names.join(", ")),
            next: format!(
                "{first}Stop {them} with `{on}fartlek stop {which}`, then run the command again."
            ),
        })
    }

    /// Looks at Fartlek's own files. `running` is whether the service's daemon runs.
    async fn own_files(&self, paths: &Paths, running: bool) -> Files {
        // Only the daemon opens the store as long as there is one.
        let recorded = match daemon::ask(&paths.socket).await {
            Ok(client) => recorded(&client).await,
            Err(_) => None,
        };
        let mut files = leaving::look(paths, recorded).await;
        if !running && files.state_dir.is_some() && daemon::is_there(&paths.socket).await {
            files.unknown = Some(leaving::IN_USE.to_owned());
        }
        files
    }

    /// Deletes them, if nothing of anyone's is among them (DMN-15). The daemon has gone.
    async fn delete_own_files(&self, paths: &Paths) -> Result<Files, Failure> {
        leaving::delete(paths).await.map_err(|why| Failure {
            exit: Exit::CommandFailed,
            what: "delete Fartlek's own files".to_owned(),
            why,
            next: "The daemon is not installed any more. Put that right, then run the command again. It \
                   finishes what is left to do."
                .to_owned(),
        })
    }

    fn own<'a>(&'a self, paths: &Paths, files: &'a Files) -> Own<'a> {
        Own {
            files,
            default_storage_root: paths.default_storage_root(),
            machine: &self.machine,
            on: self.on(&paths.socket),
        }
    }

    /// What goes in front of a command that asks this machine's daemon for something.
    fn on(&self, socket: &Path) -> String {
        match self.machine {
            Machine::This => String::new(),
            Machine::Pretend(_) => {
                format!("FARTLEK_SOCKET={} ", for_a_shell(&socket.to_string_lossy()))
            }
        }
    }

    fn how_to_reach(&self) -> Result<String, Failure> {
        if let Machine::This = self.machine {
            return Ok(String::new());
        }
        let socket = self.socket()?;
        Ok(format!(
            " This is a pretend machine. To use it, put FARTLEK_SOCKET={} in front of a command. \
             Before you delete its directory, run `{}`.",
            for_a_shell(&socket.to_string_lossy()),
            self.machine.command("uninstall")
        ))
    }

    pub(super) fn failure(&self, what: &str, error: &Error) -> Failure {
        let (why, next) = match error {
            Error::NotImplemented { platform, what } => (
                format!("Fartlek cannot {what} on {platform} yet: that part is not implemented"),
                "To try it on a pretend machine, add `--simulate --dir <directory>`.".to_owned(),
            ),
            Error::DaemonNotInstalled => (
                "it is not installed".to_owned(),
                format!("Install it with `{}`.", self.machine.command("install")),
            ),
            error => (
                match error {
                    Error::Failed { what, why } => format!("the system did not {what}: {why}"),
                    error => error.to_string().trim_end_matches('.').to_owned(),
                },
                "Fix that, then run the command again. It finishes what is left to do.".to_owned(),
            ),
        };
        Failure {
            exit: Exit::CommandFailed,
            what: what.to_owned(),
            why,
            next,
        }
    }
}

/// The daemon is root, and would run what somebody else could have written.
fn changeable_place(what: &str, program: &Path, path: &Path) -> Failure {
    Failure {
        exit: Exit::CommandFailed,
        what: what.to_owned(),
        why: format!(
            "it runs {} as root, and users other than root can change {}",
            program.display(),
            path.display()
        ),
        next: format!(
            "Make {} root's own, writable by nobody else, then run the command again.",
            path.display()
        ),
    }
}

/// What there is to agree to. `found` is the service that is there.
fn change_to_install(found: Option<&DaemonServiceStatus>, program: &Path, copy: &Path) -> Change {
    let version = daemon::CLIENT_VERSION;
    let shown = copy.display();
    let mut steps = vec![match found {
        Some(found) if found.program == copy => {
            let old = found.version.as_deref();
            let old = old.map(|version| format!(", which is version {version}"));
            format!("replace the copy at {shown}{}", old.unwrap_or_default())
        }
        _ => format!("copy it to {shown}"),
    }];
    if let Some(found) = found {
        if found.program != copy {
            let old = found.program.display();
            steps.push(format!("replace the daemon that is {old}"));
        }
        steps.push("leave the runners running".to_owned());
    }
    steps.push(match found {
        Some(found) if found.running => {
            "restart it, and start it whenever this machine starts".to_owned()
        }
        _ => "start it, now and whenever this machine starts".to_owned(),
    });
    Change {
        what: format!(
            "install {}, version {version}, as the daemon",
            program.display()
        ),
        steps,
    }
}

impl Report<2> for Status {
    fn table(&self) -> Table<2> {
        let service = match (self.service.installed, self.service.running) {
            (Some(true), Some(true)) => "installed, running",
            (Some(true), _) => "installed, not running",
            (Some(false), _) => "not installed",
            (None, _) => "not known",
        };
        let daemon = match &self.daemon {
            Some(daemon) if daemon.simulated => format!("answers, {} (simulated)", daemon.version),
            Some(daemon) => format!("answers, {}", daemon.version),
            None => "not reached".to_owned(),
        };
        let mut rows = vec![["Service", service].map(Cell::new)];
        if let Some(program) = &self.service.program {
            rows.push(["Program", program].map(Cell::new));
        }
        if self.service.installed == Some(true) {
            let version = self.service.version.as_deref().unwrap_or("not known");
            rows.push(["Installed", version].map(Cell::new));
        }
        rows.extend([
            ["Daemon", &daemon].map(Cell::new),
            ["Client", self.client.version].map(Cell::new),
            ["Socket", &self.socket].map(Cell::new),
        ]);
        Table {
            columns: [Column::new("PART", 2), Column::new("STATUS", 1)],
            rows,
        }
    }
}

/// The command to run as root in place of the one that was typed (CLI-52).
fn with_sudo(typed: &[String]) -> String {
    let mut words = typed.iter();
    // Root may look for programs in other places, so a path is kept.
    let program = words.next().filter(|program| program.contains('/'));
    let program = program.map_or("fartlek", String::as_str);
    let words = std::iter::once(program).chain(words.map(String::as_str));
    let words: Vec<_> = words.map(for_a_shell).collect();
    format!("sudo {}", words.join(" "))
}

/// What the daemon says that its store has. `None` if it does not say all of it.
async fn recorded(client: &daemon::Client) -> Option<Recorded> {
    let runners = runners::list(client).await.ok()?;
    let accounts = accounts::list(client).await.ok()?;
    let storage = storage::get(client).await.ok()?;
    Some(Recorded {
        runners: runners.into_iter().map(|runner| runner.name).collect(),
        accounts: accounts.into_iter().map(|account| account.name).collect(),
        storage: Some(StorageRecord {
            id: StorageId::parse(&storage.id?)?,
            root: StorageRoot::parse(&storage.path).ok()?,
            volume: storage.recorded_volume,
        }),
    })
}

#[cfg(test)]
mod tests;
