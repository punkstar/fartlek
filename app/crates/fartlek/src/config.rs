//! `fartlek.toml`, as the commands that read it have it in common: finding it, showing what is wrong
//! with it, and planning what makes this machine as it says.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use clap::Args;
use fartlek_core::Target;
use fartlek_core::account::{AccountName, SearchPath, UserName};
use fartlek_core::config::{
    AccountState, Change, Condition, File, Impossible, Kind, KnownAccount, KnownRunner, LeftAlone,
    Machine, NoPlan, Plan, Problem, Refused, Thing, Unusable, User,
};
use fartlek_core::runner::{Arch, GroupName, Identity, PoolName, Run, RunnerName, Settings};
use fartlek_core::storage::StorageRoot;
use miette::{
    Diagnostic, GraphicalReportHandler, GraphicalTheme, LabeledSpan, MietteDiagnostic, NamedSource,
    Report,
};
use serde::Serialize;

use crate::accounts;
use crate::ask;
use crate::commands;
use crate::daemon::Client;
use crate::failure::{Exit, Failure};
use crate::github::{self, Connection};
use crate::machines;
use crate::output::Output;
use crate::runners;
use crate::storage;
use crate::table::printable;
use crate::terminal::Stream;

/// Where the file is looked for if nobody names one (CFG-10).
const USUAL_PLACES: [&str; 2] = ["./fartlek.toml", "/etc/fartlek/fartlek.toml"];

/// What a command wants of the file.
#[derive(Args)]
pub struct FileArgs {
    /// The file to read. Without this it is `./fartlek.toml`, and if that is not there,
    /// `/etc/fartlek/fartlek.toml`.
    #[arg(long, value_name = "FILE")]
    pub file: Option<PathBuf>,

    /// Remove the runners and the accounts that the file does not have.
    #[arg(long)]
    pub prune: bool,
}

/// A file that was read, and what makes this machine as it says.
pub struct Planned {
    /// The file, as people are told of it.
    pub path: String,
    pub plan: Plan,
    /// What the daemon says that choosing the storage root would do, if that is in the plan.
    pub storage: Option<ask::Change>,
}

/// Reads the file. This needs no daemon.
pub fn read(output: &Output, args: &FileArgs, what: &str) -> Result<(String, File), Failure> {
    let places = match &args.file {
        Some(path) => vec![path.clone()],
        None => USUAL_PLACES.map(PathBuf::from).to_vec(),
    };
    let (path, text) = first_of(&places, what)?;
    let path = path.display().to_string();
    output.detail(&format!("Reading {path}."));
    match File::read(&text) {
        Ok(file) => Ok((path, file)),
        Err(refused) => Err(mistakes(output, what, &path, &refused)),
    }
}

/// The text of the first of these files that is there.
fn first_of<'a>(places: &'a [PathBuf], what: &str) -> Result<(&'a Path, String), Failure> {
    let failed = |exit, why, next: &str| Failure {
        exit,
        what: what.to_owned(),
        why,
        next: next.to_owned(),
    };
    for path in places {
        match std::fs::read(path) {
            Ok(text) => {
                let text = String::from_utf8(text).map_err(|_| {
                    failed(
                        Exit::CommandFailed,
                        format!("{} is not text", path.display()),
                        "Save it as UTF-8, or name another file with `--file`.",
                    )
                })?;
                return Ok((path, text));
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => {
                return Err(failed(
                    Exit::CommandFailed,
                    format!("{} cannot be read: {error}", path.display()),
                    "Put that right, or name another file with `--file`.",
                ));
            }
        }
    }
    let places: Vec<_> = places
        .iter()
        .map(|path| path.display().to_string())
        .collect();
    Err(match &places[..] {
        [only] => failed(
            Exit::NoSuchThing,
            format!("there is no file {only}"),
            "Name one that is there with `--file`.",
        ),
        _ => failed(
            Exit::NoSuchThing,
            format!("there is neither {}", places.join(" nor ")),
            "Go to the directory that the file is in, or name it with `--file`.",
        ),
    })
}

/// Shows everything that is wrong with a file (CFG-6), and returns how the command fails.
fn mistakes(output: &Output, what: &str, path: &str, refused: &Refused) -> Failure {
    let mut shown = String::new();
    for Problem { at, why, expected } in &refused.problems {
        let mistake = MietteDiagnostic::new(printable(why))
            .with_help(printable(expected))
            .with_label(LabeledSpan::new_with_span(None, at.clone()));
        let source = NamedSource::new(printable(path), refused.shown.clone());
        let mistake = Report::new(mistake).with_source_code(source);
        shown += &drawn(output.progress_stream(), mistake.as_ref());
        shown.push('\n');
    }
    output.mistakes(&shown);
    let count = refused.problems.len();
    Failure {
        exit: Exit::CommandFailed,
        what: what.to_owned(),
        why: match count {
            1 => format!("there is a mistake in {path}, which is shown above"),
            _ => format!("there are {count} mistakes in {path}, which are shown above"),
        },
        next: "Nothing was changed. Correct the file, then run the command again.".to_owned(),
    }
}

/// Points at a mistake. Of the line that it is on, only the offending part is shown.
fn drawn(stream: Stream, mistake: &dyn Diagnostic) -> String {
    let theme = match stream.color {
        true => GraphicalTheme::unicode(),
        false => GraphicalTheme::unicode_nocolor(),
    };
    let handler = GraphicalReportHandler::new_themed(theme)
        .with_links(false)
        .with_context_lines(0)
        .with_width(stream.width.unwrap_or(100));
    let mut drawn = String::new();
    // Writing to memory does not fail.
    let _ = handler.render_report(&mut drawn, mistake);
    drawn
}

/// Compares the file with this machine. GitHub is asked only about targets that something new would be
/// registered with (CFG-20).
pub async fn plan(
    output: &Output,
    client: &Client,
    (path, file): (String, File),
    prune: bool,
    what: &str,
) -> Result<Planned, Failure> {
    let machine = machine(client, what).await?;
    let no_plan = |no_plan| match no_plan {
        NoPlan::File(refused) => mistakes(output, what, &path, &refused),
        NoPlan::Storage { why, next } => Failure {
            exit: Exit::CommandFailed,
            what: what.to_owned(),
            why,
            next,
        },
    };
    let mut plan = Plan::new(&file, &machine, prune, &[]).map_err(no_plan)?;
    // Without it nothing else can be done, so GitHub is not asked for nothing.
    let storage = choosing_storage(output, client, &plan).await?;
    let targets = plan.targets();
    if !targets.is_empty() {
        let connection = github::connect(output, Some(client), what).await?;
        let (named, unusable) = check(output, &connection, targets).await;
        let file = file.with_targets(&named);
        plan = Plan::new(&file, &machine, prune, &unusable).map_err(no_plan)?;
    }
    for warning in &plan.warnings {
        output.warn(warning);
    }
    Ok(Planned {
        path,
        plan,
        storage,
    })
}

/// Has the daemon check the directory that would become the storage root, as `fartlek storage init` does
/// before it asks. One that cannot be chosen is a mistake in the file, and there is no plan.
async fn choosing_storage(
    output: &Output,
    client: &Client,
    plan: &Plan,
) -> Result<Option<ask::Change>, Failure> {
    let mut changes = plan.changes.iter();
    let root = changes.find_map(|change| match change {
        Change::ChooseStorage { root, .. } => Some(root),
        _ => None,
    });
    let Some(root) = root else {
        return Ok(None);
    };
    let would = commands::storage::would(client, root).await;
    let (change, warnings) = would.map_err(|failure| match failure.exit {
        // The path was in the file, and not on the command line.
        Exit::WrongCommandLine => Failure {
            exit: Exit::CommandFailed,
            ..failure
        },
        _ => failure,
    })?;
    for warning in warnings {
        output.warn(&warning);
    }
    Ok(Some(change))
}

/// Asks GitHub about each target. Returns what it calls the ones that can be used, and the others.
async fn check(
    output: &Output,
    connection: &Connection,
    targets: Vec<Target>,
) -> (Vec<(Target, Target)>, Vec<Unusable>) {
    let (mut named, mut unusable) = (vec![], vec![]);
    for target in targets {
        output.detail(&format!("Asking GitHub about {target}."));
        match connection.github.check(&target).await {
            Ok(name) => named.push((target, name)),
            Err(error) => {
                let Failure { why, next, .. } = connection.failure("use the target", &error);
                unusable.push(Unusable { target, why, next });
            }
        }
    }
    (named, unusable)
}

/// Asks the daemon how the machine is.
pub async fn machine(client: &Client, what: &str) -> Result<Machine, Failure> {
    let unknown = || Failure {
        exit: Exit::CommandFailed,
        what: what.to_owned(),
        why: "the daemon has something that this program does not know".to_owned(),
        next: "Install the version of Fartlek that the daemon has.".to_owned(),
    };
    let accounts = accounts::list(client).await?;
    let runners = runners::list(client).await?;
    let storage = storage::get(client).await?;
    let is_own = |account: &accounts::Entry| {
        let mut linux = runners.iter().filter(|runner| runner.linux);
        linux.any(|runner| runner.account == account.name)
    };
    let accounts = accounts.iter().filter(|account| !is_own(account));
    let accounts = accounts.map(known_account);
    let runners = runners.iter().map(known_runner);
    Ok(Machine {
        simulated: client.info.simulated,
        metrics: commands::metrics::known(client, what)
            .await?
            .ok_or_else(unknown)?,
        storage_root: StorageRoot::parse(&storage.path).map_err(|_| unknown())?,
        mac: machines::mac(client),
        has_translator: client.info.has_translator,
        accounts: accounts.collect::<Option<_>>().ok_or_else(unknown)?,
        runners: runners.collect::<Option<_>>().ok_or_else(unknown)?,
    })
}

/// `None` if it is of a kind that only a newer Fartlek knows.
fn known_account(account: &accounts::Entry) -> Option<KnownAccount> {
    let path = account.path.as_deref().map(SearchPath::parse).transpose();
    Some(KnownAccount {
        name: AccountName::parse(&account.name).ok()?,
        user: match account.kind {
            "managed" => User::Managed,
            "existing" => User::Existing(UserName::parse(&account.user).ok()?),
            _ => return None,
        },
        path: path.ok()?,
        state: match account.state {
            "ready" => AccountState::Ready,
            "creating" => AccountState::Creating,
            "deleting" => AccountState::Deleting,
            _ => return None,
        },
    })
}

fn known_runner(runner: &runners::Entry) -> Option<KnownRunner> {
    let group = runner.group.as_deref().map(GroupName::parse).transpose();
    let pool = runner.pool.as_deref().map(PoolName::parse).transpose();
    let name = RunnerName::parse(&runner.name).ok()?;
    let target = Target::parse(&runner.target).ok()?;
    let (group, pool) = (group.ok()?, pool.ok()?);
    let identity = match runner.linux {
        true => {
            let arch = Arch::from_name(runner.arch?)?;
            Identity::new_linux(name, target, group, pool).and_then(|made| made.for_arch(arch))
        }
        false => {
            let account = AccountName::parse(&runner.account).ok()?;
            Identity::new(name, target, account, group, pool)
        }
    };
    let settings = Settings::new(
        runner.labels.iter().map(String::as_str),
        runner.env.iter().map(|(name, value)| (&**name, &**value)),
        Run::from_name(&runner.run)?,
    );
    Some(KnownRunner {
        identity: identity.ok()?.with_gui(runner.gui),
        settings: Settings {
            machine: runner
                .machine
                .map(machines::Entry::machine)
                .unwrap_or_default(),
            ..settings.ok()?
        },
        condition: match &runner.why {
            _ if runner.state == "removing" => Condition::Removing,
            why if runner.needs_repair() => {
                Condition::Broken(why.clone().unwrap_or("it has failed".to_owned()))
            }
            _ => Condition::Whole,
        },
    })
}

/// A plan as `--json` prints it. Its fields are only ever added to (CLI-2).
#[derive(Serialize)]
pub struct Shown {
    pub file: String,
    pub changes: Vec<ShownChange>,
    pub not_possible: Vec<ShownImpossible>,
    /// What the file does not have, and what stays.
    pub left_alone: Vec<ShownLeft>,
}

#[derive(Clone, Serialize)]
pub struct ShownChange {
    /// `create`, `change`, `replace` or `remove`.
    pub change: &'static str,
    /// `storage`, `metrics`, `account` or `runner`.
    pub kind: &'static str,
    /// The path, for `storage`. The address or `off`, for `metrics`.
    pub name: String,
    pub details: Vec<String>,
}

#[derive(Serialize)]
pub struct ShownImpossible {
    pub kind: &'static str,
    pub name: String,
    pub why: String,
    pub next: String,
}

#[derive(Serialize)]
pub struct ShownLeft {
    pub kind: &'static str,
    pub name: String,
    /// `null` if it stays because nobody asked for it to be removed.
    pub why: Option<String>,
}

impl ShownChange {
    pub fn new(change: &Change) -> Self {
        let thing = change.thing();
        Self {
            change: change.kind().word(),
            kind: thing.word(),
            name: thing.name().into_owned(),
            details: change.details(),
        }
    }

    /// Without what is to happen to it.
    pub fn line(&self) -> String {
        let start = format!("  {} {}", self.kind, self.name);
        match self.details.is_empty() {
            true => start,
            false => format!("{start}: {}", self.details.join("; ")),
        }
    }
}

impl Shown {
    pub fn new(planned: &Planned) -> Self {
        let Plan {
            changes,
            impossible,
            left_alone,
            // They were said already.
            warnings: _,
        } = &planned.plan;
        let named = |thing: &Thing| (thing.word(), thing.name().into_owned());
        let impossible = impossible.iter().map(|Impossible { thing, why, next }| {
            let (kind, name) = named(thing);
            let (why, next) = (why.clone(), next.clone());
            ShownImpossible {
                kind,
                name,
                why,
                next,
            }
        });
        let left_alone = left_alone.iter().map(|LeftAlone { thing, why }| {
            let (kind, name) = named(thing);
            let why = why.clone();
            ShownLeft { kind, name, why }
        });
        Self {
            file: planned.path.clone(),
            changes: changes.iter().map(ShownChange::new).collect(),
            not_possible: impossible.collect(),
            left_alone: left_alone.collect(),
        }
    }

    pub fn has_nothing_to_do(&self) -> bool {
        self.changes.is_empty() && self.not_possible.is_empty()
    }

    /// The plan for people: a line for each change, in groups (CFG-20).
    pub fn page(&self) -> String {
        let mut groups = vec![];
        let file = &self.file;
        let mut start = format!("To make this machine as {file} says:");
        if self.has_nothing_to_do() {
            start = format!("This machine is as {file} says. There is nothing to change.");
        }
        for kind in Kind::ALL {
            let changes = self.changes.iter();
            let changes = changes.filter(|change| change.change == kind.word());
            let lines: Vec<_> = changes.map(ShownChange::line).collect();
            groups.push((capital(kind.word()), lines));
        }
        let impossible = self.not_possible.iter();
        let impossible = impossible.map(|one| {
            let ShownImpossible {
                kind,
                name,
                why,
                next,
            } = one;
            format!("  {kind} {name}, because {why}. {next}")
        });
        groups.push(("Not possible".to_owned(), impossible.collect()));
        let left = self.left_alone.iter().map(|left| {
            let why = left.why.iter().map(|why| format!(", because {why}"));
            format!("  {} {}{}", left.kind, left.name, why.collect::<String>())
        });
        groups.push(("Not in the file, left alone".to_owned(), left.collect()));

        let mut lines = vec![start];
        for (title, group) in groups.into_iter().filter(|(_, group)| !group.is_empty()) {
            lines.extend([String::new(), title]);
            lines.extend(group);
        }
        if !self.changes.is_empty() {
            lines.extend([String::new(), self.sum()]);
        }
        lines.iter().map(|line| printable(line) + "\n").collect()
    }

    /// `2 to create, 1 to remove.`
    fn sum(&self) -> String {
        let count = |kind: Kind| {
            let changes = self.changes.iter();
            let count = changes
                .filter(|change| change.change == kind.word())
                .count();
            (count > 0).then(|| format!("{count} to {}", kind.word()))
        };
        let counts: Vec<_> = Kind::ALL.into_iter().filter_map(count).collect();
        format!("{}.", counts.join(", "))
    }
}

fn capital(word: &str) -> String {
    let (first, rest) = word.split_at(1);
    first.to_uppercase() + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cfg_10_the_first_file_that_is_there_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let places = ["here.toml", "there.toml"].map(|name| dir.path().join(name));
        let failure = first_of(&places, "plan").unwrap_err();
        assert_eq!(failure.exit, Exit::NoSuchThing);
        for place in &places {
            assert!(
                failure.why.contains(&*place.to_string_lossy()),
                "{failure:?}"
            );
        }
        for (place, text) in places.iter().zip(["here", "there"]).rev() {
            std::fs::write(place, text).unwrap();
            let read = first_of(&places, "plan").unwrap();
            assert_eq!(read, (&**place, text.to_owned()));
        }
        // One that is there and cannot be read is not passed over.
        std::fs::remove_file(&places[0]).unwrap();
        std::fs::create_dir(&places[0]).unwrap();
        let failure = first_of(&places, "plan").unwrap_err();
        assert_eq!(failure.exit, Exit::CommandFailed);
        assert_eq!(
            USUAL_PLACES,
            ["./fartlek.toml", "/etc/fartlek/fartlek.toml"]
        );
    }
}
