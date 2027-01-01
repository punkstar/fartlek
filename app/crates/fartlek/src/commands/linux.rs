//! `fartlek linux connect` and `disconnect`: the GitHub Apps that Linux runners are registered with,
//! one for each owner (LNX-30, LNX-39). Like `fartlek daemon install`, they change a service of this machine as root, and ask no
//! daemon.

use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};

use clap::{Args, Subcommand};
use fartlek_daemon::keeper::{Connected, Connection, NotConnected};
use serde::Serialize;

use super::service::{MachineArgs, Target};
use crate::ask::{AskArgs, Change, DryRunArgs, confirm_changes, show_changes};
use crate::failure::{Exit, Failure};
use crate::output::{Output, ResultArgs};

const CONNECT: &str = "connect the GitHub App";
const DISCONNECT: &str = "disconnect the GitHub App";

/// More than a key has.
const MOST_READ: u64 = 64 * 1024;

#[derive(Subcommand)]
pub enum LinuxCommand {
    /// Connect the GitHub App that Linux runners are registered with. Its private key comes in on
    /// standard input.
    Connect(ConnectArgs),
    /// Delete a GitHub App's key from this machine. The Linux runners of its owner have to be removed
    /// first.
    Disconnect(DisconnectArgs),
}

#[derive(Args)]
pub struct ConnectArgs {
    /// The App's client id, which is on its page on GitHub.
    #[arg(long, value_name = "CLIENT ID", value_parser = client_id)]
    app: String,

    #[command(flatten)]
    machine: MachineArgs,

    #[command(flatten)]
    dry_run: DryRunArgs,

    #[command(flatten)]
    result: ResultArgs,
}

#[derive(Args)]
pub struct DisconnectArgs {
    /// Whose App it is: a person's account or an organisation. It can be left out if only one is
    /// connected.
    owner: Option<String>,

    #[command(flatten)]
    machine: MachineArgs,

    #[command(flatten)]
    dry_run: DryRunArgs,

    #[command(flatten)]
    ask: AskArgs,

    #[command(flatten)]
    result: ResultArgs,
}

fn client_id(text: &str) -> Result<String, String> {
    let plain = |c: u8| c.is_ascii_alphanumeric() || c == b'.' || c == b'_';
    match !text.is_empty() && text.len() <= 100 && text.bytes().all(plain) {
        true => Ok(text.to_owned()),
        false => {
            Err("a client id is letters and digits, such as `Iv23liAbCdEfGhIjKlMn`".to_owned())
        }
    }
}

/// What `connect` prints.
#[derive(Serialize)]
struct NowConnected<'a> {
    /// The App's name on GitHub.
    name: &'a str,
    /// Whom it belongs to.
    owner: &'a str,
    app: &'a str,
}

/// What `disconnect` prints.
#[derive(Serialize)]
struct Disconnected {
    /// Whether an App was connected.
    changed: bool,
}

/// `typed` is the command line as the person gave it.
pub async fn run(
    output: &Output,
    socket: Option<&Path>,
    command: &LinuxCommand,
    typed: &[String],
) -> Result<(), Failure> {
    match command {
        LinuxCommand::Connect(args) => connect(output, socket, args, typed).await,
        LinuxCommand::Disconnect(args) => disconnect(output, socket, args, typed).await,
    }
}

async fn connect(
    output: &Output,
    socket: Option<&Path>,
    args: &ConnectArgs,
    typed: &[String],
) -> Result<(), Failure> {
    let target = Target::to_change(CONNECT, socket, &args.machine)?;
    if !args.dry_run.dry_run {
        target.require_root(CONNECT, typed)?;
    }
    let paths = target.paths(CONNECT)?;
    let pretend = args.machine.is_pretend();
    let program = match paths.daemon_program.is_file() {
        true => paths.daemon_program,
        // Nobody else can change what a pretend daemon runs either.
        false if pretend => own_program()?,
        false => {
            return Err(Failure {
                exit: Exit::CommandFailed,
                what: CONNECT.to_owned(),
                why: "the daemon is not installed, and the key keeper runs the same program"
                    .to_owned(),
                next: "Install it with `sudo fartlek daemon install`, then run this again."
                    .to_owned(),
            });
        }
    };
    let connection = connection(&target, CONNECT)?;
    if args.dry_run.dry_run {
        let what = format!("connect the GitHub App {}", args.app);
        let steps = vec![
            "check the key with GitHub, which says whose App it is".to_owned(),
            "keep it in a file that only a new hidden user can read".to_owned(),
            "take it in place of an App of the same owner that is connected".to_owned(),
            "start a service that registers Linux runners with it".to_owned(),
        ];
        return show_changes(output, &args.result, &[Change { what, steps }]);
    }
    let pem = read_key()?;
    let fake = pretend.then(|| paths.socket.with_file_name("github.sock"));
    let checked = Connection::check(&args.app, &pem, fake.as_deref()).await;
    let found = checked.map_err(|why| failure(CONNECT, why))?;
    output.detail("GitHub accepts the key. Starting the key keeper.");
    let app = Connected {
        owner: found.owner.clone(),
        app: args.app.clone(),
    };
    let connected = connection.connect(&app, &pem, &program, fake).await;
    connected.map_err(|why| failure(CONNECT, why))?;
    let text = format!(
        "The GitHub App “{}” is connected, for Linux runners of {}. Its key is in a file that only the \
         key keeper can read. You can delete the file that you downloaded.",
        found.name, found.owner
    );
    let connected = NowConnected {
        name: &found.name,
        owner: &found.owner,
        app: &args.app,
    };
    output.outcome(&args.result, &connected, &text)
}

async fn disconnect(
    output: &Output,
    socket: Option<&Path>,
    args: &DisconnectArgs,
    typed: &[String],
) -> Result<(), Failure> {
    let target = Target::to_change(DISCONNECT, socket, &args.machine)?;
    if !args.dry_run.dry_run {
        target.require_root(DISCONNECT, typed)?;
    }
    let connection = connection(&target, DISCONNECT)?;
    let apps = connection.apps().map_err(|why| failure(DISCONNECT, why))?;
    let owner = args.owner.as_deref();
    if owner.is_none() && apps.len() > 1 {
        let owners: Vec<_> = apps.iter().map(|app| &*app.owner).collect();
        return Err(Failure {
            exit: Exit::WrongCommandLine,
            what: DISCONNECT.to_owned(),
            why: format!("there is more than one, of {}", owners.join(" and of ")),
            next: "Say whose, as in `sudo fartlek linux disconnect <owner>`.".to_owned(),
        });
    }
    let used = connection.used_by(owner);
    let used = used.map_err(|why| failure(DISCONNECT, why))?;
    if !used.is_empty() {
        return Err(failure(DISCONNECT, NotConnected::InUse(used)));
    }
    let is_meant =
        |app: &Connected| owner.is_none_or(|owner| app.owner.eq_ignore_ascii_case(owner));
    let changes: Vec<_> = apps
        .iter()
        .filter(|app| is_meant(app))
        .map(|app| Change {
            what: format!("disconnect the GitHub App {} of {}", app.app, app.owner),
            steps: vec![
                "delete the App's key from this machine".to_owned(),
                match apps.len() {
                    1 => "stop the key keeper and delete its user".to_owned(),
                    _ => "restart the key keeper, which has other Apps".to_owned(),
                },
            ],
        })
        .collect();
    if args.dry_run.dry_run {
        return show_changes(output, &args.result, &changes);
    }
    if !changes.is_empty() {
        confirm_changes(output, &args.ask, DISCONNECT, &changes)?;
    }
    // Also if nothing seems to be there, so that it finishes what was interrupted.
    let changed = connection.disconnect(owner).await;
    let changed = changed.map_err(|why| failure(DISCONNECT, why))?;
    let text = match changed {
        true => {
            "The GitHub App is not connected any more, and its key was deleted from this machine. \
             GitHub still accepts the key until you delete it on the App's page there."
                .to_owned()
        }
        false => match owner {
            Some(owner) => format!("No GitHub App of {owner} was connected."),
            None => "No GitHub App was connected.".to_owned(),
        },
    };
    output.outcome(&args.result, &Disconnected { changed }, &text)
}

fn connection(target: &Target, what: &str) -> Result<Connection, Failure> {
    let connection = Connection::new(target.platform.clone());
    connection.map_err(|error| target.failure(what, &error))
}

fn own_program() -> Result<PathBuf, Failure> {
    std::env::current_exe().map_err(|error| Failure {
        exit: Exit::CommandFailed,
        what: CONNECT.to_owned(),
        why: format!("this program does not find itself: {error}"),
        next: "Run it again by its whole path.".to_owned(),
    })
}

fn failure(what: &str, why: NotConnected) -> Failure {
    let (exit, why, next) = match why {
        NotConnected::InUse(names) => (
            Exit::Refused,
            format!("these Linux runners need it: {}", names.join(", ")),
            "Remove them with `fartlek rm <name>`, then run the command again.".to_owned(),
        ),
        NotConnected::Failed(why) => (
            Exit::CommandFailed,
            why,
            "Put that right, then run the command again.".to_owned(),
        ),
    };
    Failure {
        exit,
        what: what.to_owned(),
        why,
        next,
    }
}

fn read_key() -> Result<String, Failure> {
    let failed = |exit, why: String| Failure {
        exit,
        what: CONNECT.to_owned(),
        why,
        next:
            "Give it the .pem file that GitHub made for the App, such as with `sudo fartlek linux \
               connect --app <client id> < key.pem`."
                .to_owned(),
    };
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        let why = "no key came in on standard input".to_owned();
        return Err(failed(Exit::WrongCommandLine, why));
    }
    let mut text = String::new();
    let read = stdin.lock().take(MOST_READ).read_to_string(&mut text);
    // The error says nothing of what was read.
    read.map_err(|error| {
        let why = format!("standard input could not be read: {error}");
        failed(Exit::CommandFailed, why)
    })?;
    Ok(text)
}
