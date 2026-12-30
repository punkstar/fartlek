//! `fartlek auth status`, `login` and `logout`. They need no daemon. `status` says more if there
//! is one.

use std::collections::BTreeSet;
use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};

use anstyle::AnsiColor;
use clap::{Args, Subcommand};
use fartlek_core::{Host, Secret, Target, parse_token};
use fartlek_github::{GitHub, Source, variable_in_use};
use fartlek_platform::{Error, Keychain, Place, keychain};
use serde::Serialize;

use crate::ask::{Change, DryRunArgs, show_changes};
use crate::failure::{Exit, Failure};
use crate::output::{Output, ResultArgs};
use crate::table::{Cell, Column, Table, printable};
use crate::terminal::Stream;
use crate::{daemon, github, runners};

/// More than a token has.
const MOST_READ: u64 = 64 * 1024;

#[derive(Subcommand)]
pub enum AuthCommand {
    /// Show who you are on GitHub, and where your token was found.
    Status(StatusArgs),
    /// Check a GitHub token and save it for you.
    Login(LoginArgs),
    /// Delete the token that `login` saved.
    Logout(LogoutArgs),
}

#[derive(Args)]
pub struct StatusArgs {
    #[command(flatten)]
    result: ResultArgs,
}

#[derive(Args)]
pub struct LoginArgs {
    /// Read the token from standard input.
    #[arg(long, required = true)]
    with_token: bool,

    #[command(flatten)]
    dry_run: DryRunArgs,

    #[command(flatten)]
    result: ResultArgs,
}

#[derive(Args)]
pub struct LogoutArgs {
    #[command(flatten)]
    dry_run: DryRunArgs,

    #[command(flatten)]
    result: ResultArgs,
}

pub async fn run(
    output: &Output,
    socket: Option<&Path>,
    command: &AuthCommand,
) -> Result<(), Failure> {
    // Only a daemon that was named can be a simulated one. This machine's own never is, so it
    // need not even run.
    let client = match socket {
        Some(_) => Some(daemon::connect(output, socket).await?),
        None => None,
    };
    match command {
        AuthCommand::Status(args) => status(output, client.as_ref(), args).await,
        AuthCommand::Login(args) => {
            not_in_simulation("sign in", client.as_ref())?;
            login(output, args).await
        }
        AuthCommand::Logout(args) => {
            not_in_simulation("sign out", client.as_ref())?;
            logout(output, args)
        }
    }
}

#[derive(Serialize)]
struct Status {
    login: String,
    /// `environment`, `file`, `keychain`, `gh` or `simulation`.
    token_from: &'static str,
    /// The environment variable, if it came from one.
    variable: Option<&'static str>,
    /// The file, if it came from one.
    file: Option<PathBuf>,
    /// Every target of this machine's runners. `null` if there is no daemon to say.
    targets: Option<Vec<Access>>,
    #[serde(skip)]
    shown: String,
}

/// Whether the token can manage the runners of a target (GH-4).
#[derive(Serialize)]
pub(super) struct Access {
    pub(super) target: String,
    /// `repository`, `organisation`, or `unknown` if only a newer Fartlek knows.
    target_kind: &'static str,
    /// `null` if nobody knows.
    pub(super) can_manage_runners: Option<bool>,
    /// Why it cannot, or why nobody knows. Completes "because …".
    pub(super) why: Option<String>,
    #[serde(skip)]
    pub(super) next: String,
}

impl Status {
    fn new(login: String, source: Option<&Source>, targets: Option<Vec<Access>>) -> Self {
        let (token_from, variable, file) = match source {
            Some(Source::Variable(name)) => ("environment", Some(*name), None),
            Some(Source::Saved(place)) => {
                let (kind, file) = kind_of(place);
                (kind, None, file)
            }
            Some(Source::Gh) => ("gh", None, None),
            None => ("simulation", None, None),
        };
        let shown = source.map_or("the simulation".to_owned(), Source::to_string);
        Self {
            login,
            token_from,
            variable,
            file,
            targets,
            shown,
        }
    }
}

impl Status {
    fn page(&self, stream: Stream) -> String {
        let me = Table {
            columns: [Column::new("LOGIN", 2), Column::new("TOKEN FROM", 1)],
            rows: vec![[Cell::new(&self.login), Cell::new(&self.shown)]],
        };
        let mut page = me.render(stream);
        let targets = self.targets.as_deref().unwrap_or_default();
        if targets.is_empty() {
            return page;
        }
        let row = |access: &Access| {
            let (can, style) = match access.can_manage_runners {
                Some(true) => ("yes", AnsiColor::Green),
                Some(false) => ("no", AnsiColor::Red),
                None => ("unknown", AnsiColor::Yellow),
            };
            [
                Cell::new(runners::target_and_kind(&access.target, access.target_kind)),
                Cell::new(can).style(style.on_default()),
            ]
        };
        let targets_table = Table {
            columns: [
                Column::new("TARGET", 2),
                Column::new("CAN MANAGE RUNNERS", 1),
            ],
            rows: targets.iter().map(row).collect(),
        };
        page += &format!("\n{}", targets_table.render(stream));
        // Not in the table, because a terminal that is too narrow would cut it short.
        for access in targets {
            if let Some(why) = &access.why {
                let text = format!("{}: {why}. {}", access.target, access.next);
                page += &format!("\n{}\n", printable(&text));
            }
        }
        page
    }
}

/// The targets of this machine's runners, each once. `None` if there is no daemon to say, which
/// is no reason not to say who somebody is.
async fn targets(output: &Output, client: Option<&daemon::Client>) -> Option<BTreeSet<String>> {
    let own;
    let client = match client {
        Some(client) => client,
        None => match daemon::connect(output, None).await {
            Ok(client) => {
                own = client;
                &own
            }
            Err(Failure { what, why, .. }) => {
                output.detail(&format!(
                    "The targets of this machine's runners are not checked, because Fartlek \
                     could not {what}: {why}."
                ));
                return None;
            }
        },
    };
    match runners::list(client).await {
        Ok(runners) => Some(runners.into_iter().map(|runner| runner.target).collect()),
        Err(Failure { why, .. }) => {
            output.warn(&format!(
                "The targets of this machine's runners were not checked, because {why}."
            ));
            None
        }
    }
}

/// Asks GitHub about each target.
pub(super) async fn check(
    connection: &github::Connection,
    targets: BTreeSet<String>,
) -> Vec<Access> {
    let mut checked = vec![];
    // Once GitHub does not answer, it is not asked again: each time could take minutes.
    let mut no_answer: Option<Failure> = None;
    for target in targets {
        let unknown = |why: &str, next: &str| (None, Some(why.to_owned()), next.to_owned());
        let known = Target::parse(&target);
        let target_kind = known.as_ref().map_or("unknown", Target::kind);
        let (can_manage_runners, why, next) = match (known, &no_answer) {
            (_, Some(failure)) => unknown(&failure.why, &failure.next),
            (Ok(target), None) => match connection.github.check(&target).await {
                Ok(_) => (Some(true), None, String::new()),
                Err(error) => {
                    let failure = connection.failure("check it", &error);
                    if failure.exit == Exit::CommandFailed {
                        let answer = unknown(&failure.why, &failure.next);
                        no_answer = Some(failure);
                        answer
                    } else {
                        (Some(false), Some(failure.why), failure.next)
                    }
                }
            },
            (Err(_), None) => unknown(
                "this program does not know what it is",
                "Install the version of Fartlek that the daemon has.",
            ),
        };
        checked.push(Access {
            target,
            target_kind,
            can_manage_runners,
            why,
            next,
        });
    }
    checked
}

async fn status(
    output: &Output,
    client: Option<&daemon::Client>,
    args: &StatusArgs,
) -> Result<(), Failure> {
    const WHAT: &str = "ask GitHub who you are";
    let connection = github::connect(output, client, WHAT).await?;
    let me = connection.github.who_am_i().await;
    let me = me.map_err(|error| connection.failure(WHAT, &error))?;
    let targets = match targets(output, client).await {
        Some(targets) => Some(check(&connection, targets).await),
        None => None,
    };
    let status = Status::new(me.login, connection.source.as_ref(), targets);
    output.page(&args.result, &status, |stream| status.page(stream))
}

#[derive(Serialize)]
struct SignedIn {
    login: String,
    /// `file` or `keychain`.
    saved_in: &'static str,
    file: Option<PathBuf>,
}

async fn login(output: &Output, args: &LoginArgs) -> Result<(), Failure> {
    const WHAT: &str = "sign in";
    let keychain = keychain();
    // Before the token is read, so that nobody gives one for nothing.
    let place = keychain.place().map_err(|error| keychain_failure(&error))?;
    let token = read_token()?;

    output.detail("Asking GitHub whose token this is.");
    let to_check = Secret::new(token.expose().to_owned()).ok_or_else(no_token_given)?;
    let github = GitHub::new(Host::GitHubCom, to_check);
    let github = github.map_err(|error| github::failure(WHAT, &error))?;
    let me = github.who_am_i().await;
    let login = me.map_err(|error| github::failure(WHAT, &error))?.login;

    if args.dry_run.dry_run {
        let save = Change {
            what: format!("save the token of {login} in {place}"),
            steps: vec![],
        };
        return show_changes(output, &args.result, &[save]);
    }

    let saved = keychain.save(&token);
    saved.map_err(|error| keychain_failure(&error))?;
    let note = match &place {
        Place::Keychain => "",
        Place::File(_) => ", which only you can read",
    };
    let text = format!("Signed in as {login}. The token is saved in {place}{note}.");
    let (saved_in, file) = kind_of(&place);
    let signed_in = SignedIn {
        login,
        saved_in,
        file,
    };
    output.outcome(&args.result, &signed_in, &text)?;
    if let Some(name) = variable_in_use(&|name| std::env::var_os(name)) {
        output.warn(&format!(
            "{name} is set, so Fartlek uses the token in it and not the one just saved."
        ));
    }
    Ok(())
}

fn read_token() -> Result<Secret, Failure> {
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        // What is typed at a terminal can be seen.
        return Err(Failure {
            exit: Exit::WrongCommandLine,
            ..no_token_given()
        });
    }
    let mut text = Vec::new();
    let read = stdin.lock().take(MOST_READ).read_to_end(&mut text);
    read.map_err(|error| Failure {
        why: format!("standard input could not be read: {error}"),
        ..no_token_given()
    })?;
    let token = parse_token(&text).map_err(|_| Failure {
        why: "what came in on standard input is not a token".to_owned(),
        ..no_token_given()
    })?;
    token.ok_or_else(no_token_given)
}

fn no_token_given() -> Failure {
    Failure {
        exit: Exit::SignIn,
        what: "sign in".to_owned(),
        why: "no token came in on standard input".to_owned(),
        next: "Pipe one in, such as from a file with `fartlek auth login --with-token < file`."
            .to_owned(),
    }
}

#[derive(Serialize)]
struct SignedOut {
    /// Whether there was a saved token.
    deleted: bool,
}

fn logout(output: &Output, args: &LogoutArgs) -> Result<(), Failure> {
    let keychain = keychain();
    let dry_run = args.dry_run.dry_run;
    let deleted = match dry_run {
        true => keychain.load().map(|token| token.is_some()),
        false => keychain.delete(),
    };
    let deleted = match deleted {
        // Where nothing can be saved, nothing was.
        Err(Error::NotImplemented { .. }) => false,
        deleted => deleted.map_err(|error| Failure {
            next: "Put that right, then run the command again.".to_owned(),
            ..github::cannot_use_keychain("sign out", &error)
        })?,
    };
    if dry_run {
        let delete = deleted.then(|| Change {
            what: "delete the saved token".to_owned(),
            steps: vec![],
        });
        return show_changes(output, &args.result, delete.as_slice());
    }
    let text = if deleted {
        "Deleted the saved token."
    } else {
        "There was no saved token to delete."
    };
    output.outcome(&args.result, &SignedOut { deleted }, text)
}

/// The fake GitHub knows one token, which its clients always send. So there is nothing to sign
/// in to, and the person's real token stays out of it.
fn not_in_simulation(what: &str, client: Option<&daemon::Client>) -> Result<(), Failure> {
    match client {
        Some(client) if client.info.simulated => Err(Failure {
            exit: Exit::CommandFailed,
            what: what.to_owned(),
            why: "the daemon is simulated, and a simulation is always signed in to its own fake \
                  GitHub"
                .to_owned(),
            next: "For the real GitHub, leave out `--socket` and `FARTLEK_SOCKET`.".to_owned(),
        }),
        _ => Ok(()),
    }
}

fn kind_of(place: &Place) -> (&'static str, Option<PathBuf>) {
    match place {
        Place::Keychain => ("keychain", None),
        Place::File(path) => ("file", Some(path.clone())),
    }
}

fn keychain_failure(error: &Error) -> Failure {
    match error {
        Error::NotImplemented { platform, .. } => Failure {
            exit: Exit::CommandFailed,
            what: "sign in".to_owned(),
            why: format!(
                "Fartlek cannot use the {platform} keychain yet, and does not save a token in a \
                 plain file here"
            ),
            next: "Put the token in `FARTLEK_GITHUB_TOKEN`, or sign in with `gh auth login`."
                .to_owned(),
        },
        error => github::cannot_use_keychain("sign in", error),
    }
}
