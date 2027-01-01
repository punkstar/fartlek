//! What a shell offers when somebody presses Tab (CLI-31).
//!
//! The script that `fartlek completions` prints does nothing but call `fartlek` again, at each Tab, with
//! [`ASKED`] in its environment and what has been typed after a `--`. So the names of runners, accounts
//! and targets are the ones that the daemon has at that moment, and commands and flags are the ones of
//! the program that is installed.

use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::{Command, CommandFactory};
use clap_complete::engine::{ArgValueCandidates, CompletionCandidate};
use clap_complete::env::{Bash, EnvCompleter, Fish, Shells, Zsh};
use fartlek_api::accounts::v1::ListAccountsRequest;
use fartlek_api::accounts::v1::accounts_service_client::AccountsServiceClient;
use fartlek_api::runners::v1::ListRunnersRequest;
use fartlek_api::runners::v1::runners_service_client::RunnersServiceClient;
use fartlek_api::runners::v1::target::Kind;
use fartlek_core::Target;
use fartlek_core::account::AccountName;
use fartlek_core::runner::{PoolName, RunnerName};

use crate::{Cli, daemon};

/// The variable by which the script says that it asks, and which shell it is for.
const ASKED: &str = "FARTLEK_COMPLETE";

const SHELLS: Shells<'static> = Shells(&[&Bash, &Zsh, &Fish]);

/// How long the daemon gets to say its names. All of it together may take half a second, and the program
/// has to start and to answer too.
const PATIENCE: Duration = Duration::from_millis(300);

/// The script for a shell.
pub fn script(shell: &dyn EnvCompleter) -> String {
    let mut script = Vec::new();
    // Writing to memory does not fail.
    let _ = shell.write_registration(ASKED, "fartlek", "fartlek", "fartlek", &mut script);
    String::from_utf8_lossy(&script).into_owned()
}

/// Whether it is the script that runs this program, for which shell, and what has been typed.
pub fn asked_for(args: &[OsString]) -> Option<(OsString, &[OsString])> {
    let shell = std::env::var_os(ASKED)?;
    let (separator, words) = args.get(1..)?.split_first()?;
    (separator == "--" && !words.is_empty()).then_some((shell, words))
}

/// Prints what could come next, as the script wants it. If that cannot be found out, prints nothing,
/// here or on standard error.
pub fn answer(shell: &OsStr, words: &[OsString]) {
    let Some(shell) = shell.to_str().and_then(|shell| SHELLS.completer(shell)) else {
        return;
    };
    let mut commands = commands(socket_in(words));
    let mut answer = Vec::new();
    let here = std::env::current_dir().ok();
    let written = shell.write_complete(&mut commands, words.to_vec(), here.as_deref(), &mut answer);
    if written.is_ok() {
        let output =
            crate::output::Output::new(crate::terminal::When::Never, crate::output::Volume::Quiet);
        let _ = output.bytes(&answer);
    }
}

/// The daemon's socket as the words that have been typed name it, or else the environment.
fn socket_in(words: &[OsString]) -> Option<PathBuf> {
    let mut named = None;
    let mut words = words.iter().filter_map(|word| word.to_str());
    while let Some(word) = words.next() {
        match word.strip_prefix("--socket") {
            Some("") => named = words.next(),
            Some(value) => named = value.strip_prefix('=').or(named),
            None => {}
        }
    }
    let named = named.filter(|path| !path.is_empty()).map(PathBuf::from);
    named.or_else(|| std::env::var_os("FARTLEK_SOCKET").map(PathBuf::from))
}

/// What only the daemon knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Names {
    /// And pools, because a pool's name stands for its runners wherever a runner's name goes (CLI-30).
    Runners,
    Accounts,
    /// The ones that runners on this machine are registered with.
    Targets,
}

/// The names that belong into an argument of a command, such as `account rm`.
fn names_for(command: &str, argument: &str) -> Option<Names> {
    match (command, argument) {
        // They name something new.
        ("add", "name") | ("account create" | "account adopt", _) => None,
        ("account path" | "account rm", "name") | (_, "account") => Some(Names::Accounts),
        (_, "names" | "name") => Some(Names::Runners),
        ("setup", "runner") | ("fallback token", "repositories") | (_, "target") => {
            Some(Names::Targets)
        }
        _ => None,
    }
}

/// Every command that is not hidden, with the daemon's names where they belong.
fn commands(socket: Option<PathBuf>) -> Command {
    let socket = daemon::socket(socket.as_deref());
    with_names(without_hidden(&Cli::command()), "", socket.as_deref())
}

fn with_names(command: Command, path: &str, socket: Option<&Path>) -> Command {
    let command = command.mut_args(|arg| {
        let names = names_for(path, arg.get_id().as_str());
        let (Some(names), Some(socket)) = (names, socket.map(Path::to_owned)) else {
            return arg;
        };
        // Asked only if it is this argument that is being typed.
        let candidates = move || {
            let names = names_now(&socket, names);
            names
                .into_iter()
                .map(CompletionCandidate::new)
                .collect::<Vec<_>>()
        };
        arg.add(ArgValueCandidates::new(candidates))
    });
    command.mut_subcommands(|command| {
        let path = format!("{path} {}", command.get_name());
        with_names(command, path.trim_start(), socket)
    })
}

/// The names, or none if the daemon does not say them at once.
fn names_now(socket: &Path, names: Names) -> BTreeSet<String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let Ok(runtime) = runtime else {
        return BTreeSet::new();
    };
    runtime.block_on(ask_quickly(socket, names))
}

async fn ask_quickly(socket: &Path, names: Names) -> BTreeSet<String> {
    let asked = tokio::time::timeout(PATIENCE, ask(socket, names)).await;
    asked.ok().flatten().unwrap_or_default()
}

/// Whatever a shell would not take for one plain word is left out.
async fn ask(socket: &Path, names: Names) -> Option<BTreeSet<String>> {
    let channel = fartlek_api::connect(socket).await.ok()?;
    let mut daemon =
        RunnersServiceClient::new(channel.clone()).max_decoding_message_size(usize::MAX);
    let runners = daemon.list_runners(ListRunnersRequest {}).await.ok()?;
    let runners = runners.into_inner().runners.into_iter();
    let runners = runners.filter_map(|runner| runner.identity);
    if names == Names::Accounts {
        // The account of a Linux runner is nobody's to choose or to remove (LNX-2).
        let linux = runners.filter(|runner| runner.linux);
        let own: BTreeSet<_> = linux.map(|runner| runner.account).collect();
        let mut daemon = AccountsServiceClient::new(channel).max_decoding_message_size(usize::MAX);
        let accounts = daemon.list_accounts(ListAccountsRequest {}).await.ok()?;
        let accounts = accounts.into_inner().accounts.into_iter();
        let accounts = accounts.map(|account| account.name);
        return Some(
            accounts
                .filter(|name| AccountName::parse(name).is_ok() && !own.contains(name))
                .collect(),
        );
    }
    Some(if names == Names::Targets {
        let targets = runners.filter_map(|runner| match runner.target?.kind? {
            Kind::Repository(target) | Kind::Organisation(target) => Some(target),
        });
        targets
            .filter(|target| Target::parse(target).is_ok())
            .collect()
    } else {
        let names = runners.flat_map(|runner| {
            let name = Some(runner.name).filter(|name| RunnerName::parse(name).is_ok());
            let pool = Some(runner.pool).filter(|pool| PoolName::parse(pool).is_ok());
            name.into_iter().chain(pool)
        });
        names.collect()
    })
}

/// The same commands without the hidden ones, which clap's generator would offer. A command
/// cannot be taken out of another, so this makes new ones, with what a script needs.
fn without_hidden(command: &Command) -> Command {
    let mut visible = Command::new(command.get_name().to_owned())
        .args(command.get_arguments())
        .subcommands(
            command
                .get_subcommands()
                .filter(|command| !command.is_hide_set())
                .map(without_hidden),
        );
    if let Some(about) = command.get_about() {
        visible = visible.about(about.clone());
    }
    if let Some(version) = command.get_version() {
        visible = visible.version(version.to_owned());
    }
    visible
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every command there is, by its whole name, with whether it or one above it is hidden.
    fn names(command: &Command, above: &str, hidden: bool, into: &mut Vec<(String, bool)>) {
        for command in command.get_subcommands() {
            let name = format!("{above} {}", command.get_name());
            let hidden = hidden || command.is_hide_set();
            names(command, &name, hidden, into);
            into.push((name, hidden));
        }
    }

    #[test]
    fn cli_31_hidden_commands_are_left_out_and_nothing_else_is() {
        let (mut all, mut offered) = (vec![], vec![]);
        names(&Cli::command(), "fartlek", false, &mut all);
        names(
            &without_hidden(&Cli::command()),
            "fartlek",
            false,
            &mut offered,
        );

        let hidden = all.iter().filter(|(_, hidden)| *hidden).count();
        assert!(hidden > 0, "nothing is hidden, so this test proves nothing");
        all.retain(|(_, hidden)| !hidden);
        assert_eq!(offered, all);
    }

    #[test]
    fn cli_31_what_is_left_keeps_its_flags_and_descriptions() {
        let whole = Cli::command();
        let offered = without_hidden(&whole);
        let flags = |command: &Command| -> Vec<_> {
            command
                .get_arguments()
                .map(|flag| flag.get_id().clone())
                .collect()
        };
        for name in ["version", "daemon"] {
            let find = |command: &Command| command.find_subcommand(name).cloned().unwrap();
            let (before, after) = (find(&whole), find(&offered));
            assert_eq!(flags(&before), flags(&after));
            assert!(after.get_about().is_some());
        }
        assert_eq!(flags(&whole), flags(&offered));
    }

    /// Every argument that takes a value, options among them, with the names that are offered for it.
    /// One that is new to this program is seen here, and has to be added to `names_for` if it takes
    /// names that the daemon knows.
    #[test]
    fn cli_31_each_argument_that_names_something_gets_names_of_that_kind() {
        fn check(command: &Command, path: &str, seen: &mut Vec<String>) {
            for arg in command.get_arguments() {
                let id = arg.get_id().as_str();
                let names = names_for(path, id);
                if !arg.get_action().takes_values() {
                    assert_eq!(names, None, "{path} {id} takes no value");
                    continue;
                }
                let shown = match arg.get_long() {
                    Some(long) => format!("--{long}"),
                    None => id.to_owned(),
                };
                let names = names.map_or("nothing".to_owned(), |names| format!("{names:?}"));
                // The ones of `fartlek` itself go with every command.
                seen.push(format!("{path} {shown}: {names}").trim_start().to_owned());
            }
            for command in command.get_subcommands() {
                let path = format!("{path} {}", command.get_name());
                check(command, path.trim_start(), seen);
            }
        }
        let mut seen = vec![];
        check(&without_hidden(&Cli::command()), "", &mut seen);
        seen.sort();
        insta::assert_snapshot!(seen.join("\n"));
    }

    /// The clock stands still but for what the program itself waits, so this does not depend on how
    /// fast the machine is.
    #[tokio::test(start_paused = true)]
    async fn cli_31_a_daemon_that_does_not_answer_is_not_waited_for_longer_than_that() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("daemon.sock");
        // It takes connections, and never says anything.
        let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        for names in [Names::Runners, Names::Accounts, Names::Targets] {
            let start = tokio::time::Instant::now();
            assert!(ask_quickly(&socket, names).await.is_empty());
            let waited = start.elapsed();
            assert!(waited < Duration::from_millis(500), "{waited:?}");
        }
    }

    #[test]
    fn cli_8_cli_31_the_socket_is_the_one_that_is_being_typed() {
        let socket = |words: &str| {
            let words: Vec<_> = words.split(' ').map(OsString::from).collect();
            socket_in(&words)
        };
        let one = Some(PathBuf::from("/one.sock"));
        assert_eq!(socket("fartlek --socket /one.sock stop w"), one);
        assert_eq!(socket("fartlek stop --socket=/one.sock w"), one);
        assert_eq!(socket("fartlek --socket=/a stop --socket /one.sock"), one);
    }
}
