//! `fartlek setup`, which guides through the first run (CLI-54).
//!
//! Every step looks first and leaves alone what is there. What it does, it does by running the command
//! that a person would type, with the same words, and it says which one that is. So there is one way
//! to do each thing, and whoever used `setup` knows the commands.
//!
//! Nothing is written down about how far it came. The machine says that itself, so it can be
//! interrupted anywhere and run again.

use std::path::{Path, PathBuf};

use clap::{Args, Command};
use fartlek_core::{Target as GithubTarget, looks_like_token};
use fartlek_github::FoundRepository;
use fartlek_platform::OperatingSystem;
use serde::Serialize;

use super::account::{self, AccountCommand};
use super::service::{self, MachineArgs, Target};
use super::storage::{self as storage_command, StorageCommand};
use super::{add, repair};
use crate::accounts;
use crate::ask::{self, AskArgs, DryRunArgs, confirm};
use crate::daemon::{self, Client, Installed, Machine};
use crate::failure::{Exit, Failure};
use crate::github::{self, Connection};
use crate::output::{Output, ResultArgs};
use crate::runners::{self, Entry};
use crate::running::for_a_shell;
use crate::storage;
use crate::table::printable;

const WHAT: &str = "set this machine up";

/// What an account is called that nobody gave another name (ACC-20).
const ACCOUNT: &str = "ci";

/// How many repositories and organisations are offered. Any other can be typed.
const OFFERED: usize = 20;

#[derive(Args)]
pub struct SetupArgs {
    /// Have runners' files go into this directory, which has to exist and to be empty. Without this,
    /// it asks.
    #[arg(long, value_name = "DIRECTORY")]
    storage: Option<PathBuf>,

    /// The account that jobs run as. It is created if it is not there. Without this, it is the one
    /// there is, or a new one called `ci`.
    #[arg(long, value_name = "NAME")]
    account: Option<String>,

    /// Add a runner for this repository, written `owner/name`, or for this organisation. Without
    /// this, it shows the ones there are to choose from.
    #[arg(long, value_name = "TARGET")]
    runner: Option<String>,

    /// Add no runner.
    #[arg(long, conflicts_with = "runner")]
    no_runner: bool,

    #[command(flatten)]
    machine: MachineArgs,

    #[command(flatten)]
    dry_run: DryRunArgs,

    #[command(flatten)]
    ask: AskArgs,

    #[command(flatten)]
    result: ResultArgs,
}

/// What it prints with `--json`.
#[derive(Serialize)]
struct Report<'a> {
    dry_run: bool,
    /// Whether anything was changed.
    changed: bool,
    steps: &'a [Step],
}

#[derive(Serialize)]
struct Step {
    /// `daemon`, `storage`, `account`, `sign-in` or `runner`.
    step: &'static str,
    /// `was-done`, `done`, `would-do`, or `left-out` if the person wants none.
    result: &'static str,
    /// What there is to say about it. Whole sentences.
    text: String,
    /// The command that does it, or did. `null` if there is nothing to do.
    command: Option<String>,
}

/// How a step stands before anything is done about it.
enum Look {
    /// It needs nothing. Whole sentences that say why.
    Done(String),
    /// The person wants none.
    LeftOut(String),
    /// It can only be told what it would be, because a step before it was not done.
    Later(String),
    Do(Todo),
}

struct Todo {
    /// What it is good for. Whole sentences.
    why: String,
    run: Run,
    /// Whether the person has said already that this is what they want.
    agreed: bool,
}

/// A command of Fartlek's, as a person would type it after `fartlek`.
enum Run {
    Daemon(&'static str),
    Storage(PathBuf),
    Account(String),
    Add { target: String, account: String },
    Repair(String),
}

/// Which account the runner gets.
enum Account {
    Is(String),
    /// There are several.
    ToChoose,
    /// There will be one.
    WouldBe,
}

const ADD_LATER: &str = "`fartlek add <owner>/<repository>` adds one whenever you want.";

struct Guide<'a> {
    output: &'a Output,
    /// Where the steps are told, and what they run prints. Without its results if only one JSON document
    /// is wanted.
    told: Output,
    args: &'a SetupArgs,
    target: Target,
    /// The socket that was named, which is another daemon's.
    named: Option<PathBuf>,
    /// The program, as the person typed it.
    typed: Option<String>,
    steps: Vec<Step>,
}

/// `typed` is the command line as the person gave it.
pub async fn run(
    output: &Output,
    socket: Option<&Path>,
    args: &SetupArgs,
    typed: &[String],
) -> Result<(), Failure> {
    // Before anything is done, and not repeated, because it may be a token (GH-7).
    if let Some(target) = &args.runner {
        if looks_like_token(target) {
            return Err(Failure {
                exit: Exit::WrongCommandLine,
                what: WHAT.to_owned(),
                why: "what `--runner` was given looks like a token, and not like a target"
                    .to_owned(),
                next: "Name a repository, as `owner/name`, or an organisation. A token goes to \
                       `fartlek auth login --with-token`, and never on a command line."
                    .to_owned(),
            });
        }
        GithubTarget::parse(target).map_err(|invalid| Failure::invalid(WHAT, invalid))?;
    }
    let mut guide = Guide {
        output,
        told: match args.result.is_json() {
            true => output.without_results(),
            false => *output,
        },
        args,
        target: Target::new(WHAT, &args.machine)?,
        named: socket
            .filter(|_| !args.machine.is_pretend())
            .map(Path::to_owned),
        typed: typed.first().cloned(),
        steps: vec![],
    };
    guide.go().await.map_err(and_again)
}

/// Whatever stops it, this is not where it ends.
fn and_again(mut failure: Failure) -> Failure {
    // Whoever said no, or has to say more, was told what to do. Ctrl-C has its own words.
    if !matches!(failure.exit, Exit::Refused | Exit::Interrupted) {
        failure.next += " Then run `fartlek setup` again, which goes on from here.";
    }
    failure
}

impl Guide<'_> {
    async fn go(&mut self) -> Result<(), Failure> {
        self.answers_are_there().await?;
        let look = self.daemon().await?;
        self.step("daemon", look).await?;
        if self.dry_run() && self.client().await.is_err() {
            return self.the_rest();
        }
        let look = self.storage().await?;
        self.step("storage", look).await?;
        let (look, account) = self.account().await?;
        let account = match (&look, self.dry_run()) {
            // It would be there by then.
            (Look::Do(_), true) => Account::WouldBe,
            _ => account.map_or(Account::ToChoose, Account::Is),
        };
        self.step("account", look).await?;
        let connection = self.sign_in().await?;
        let look = self.runner(&connection, account).await?;
        self.step("runner", look).await?;
        self.finish()
    }

    fn dry_run(&self) -> bool {
        self.args.dry_run.dry_run
    }

    /// Without a daemon there is nobody to ask how the rest stands, so this only says what it would be
    /// about.
    fn the_rest(&mut self) -> Result<(), Failure> {
        let storage = match &self.args.storage {
            Some(path) => (
                "would-do",
                "Runners' files would go there.",
                Some(Run::Storage(path.clone())),
            ),
            None => (
                "would-do",
                "It would ask where runners' files go, if they can still go elsewhere.",
                None,
            ),
        };
        let name = self.args.account.clone().unwrap_or(ACCOUNT.to_owned());
        let account = (
            "would-do",
            "It would create an account for jobs, if there is none.",
            Some(Run::Account(name.clone())),
        );
        let sign_in = (
            "would-do",
            "It would ask GitHub who you are, and stop there if you are not signed in.",
            None,
        );
        let runner = match &self.args.runner {
            _ if self.args.no_runner => ("left-out", ADD_LATER, None),
            Some(target) => {
                let target = target.clone();
                let account = name;
                (
                    "would-do",
                    "It would add a runner, if there is none for that.",
                    Some(Run::Add { target, account }),
                )
            }
            None => (
                "would-do",
                "It would ask what to add a runner for, if there is none.",
                None,
            ),
        };
        for (name, (result, text, run)) in ["storage", "account", "sign-in", "runner"]
            .into_iter()
            .zip([storage, account, sign_in, runner])
        {
            let command = run.map(|run| run.shown(&self.target.machine));
            let command_text = command.iter().map(|command| format!(" With `{command}`."));
            let text = text.to_owned() + &command_text.collect::<String>();
            self.tell(name, result, text, command)?;
        }
        self.finish()
    }

    async fn client(&self) -> Result<Client, Failure> {
        let socket = self.socket()?;
        let client = daemon::ask(&socket).await;
        client.map_err(|problem| {
            let (system, chosen) = (OperatingSystem::CURRENT, self.named.is_some());
            let machine = &self.target.machine;
            daemon::why_not(
                problem,
                &socket,
                chosen,
                Installed::Unknown,
                system,
                machine,
            )
        })
    }

    fn socket(&self) -> Result<PathBuf, Failure> {
        match &self.named {
            Some(socket) => Ok(socket.clone()),
            None => self.target.socket(),
        }
    }

    /// Without a terminal nobody can be asked, so nothing is begun that would then stop halfway
    /// (CLI-21).
    async fn answers_are_there(&self) -> Result<(), Failure> {
        let needs_none = self.dry_run() || ask::is_terminal();
        if needs_none || self.args.no_runner || self.args.runner.is_some() {
            return Ok(());
        }
        match self.client().await {
            Ok(client) if !runners::list(&client).await?.is_empty() => Ok(()),
            _ => Err(nobody_to_choose()),
        }
    }

    // --- The steps, each of which only looks. ---

    async fn daemon(&self) -> Result<Look, Failure> {
        let socket = self.socket()?;
        let problem = match daemon::ask(&socket).await {
            Ok(client) => {
                let machine = &self.target.machine;
                let known = match (&self.named, client.info.simulated) {
                    (Some(_), true) => None,
                    _ => Some(machine),
                };
                if let Some(warning) = daemon::other_version(&client.info, known) {
                    self.told.warn(&warning);
                }
                return Ok(Look::Done(
                    "It runs. `fartlek daemon status` shows more.".to_owned(),
                ));
            }
            Err(problem) => problem,
        };
        // Another daemon is started where it came from.
        if self.named.is_some() || problem.is_refusal() {
            return Err(daemon::why_not(
                problem,
                &socket,
                self.named.is_some(),
                Installed::Unknown,
                OperatingSystem::CURRENT,
                &self.target.machine,
            ));
        }
        let command = match self.target.look(WHAT).await? {
            Some(_) => "restart",
            None => "install",
        };
        if !self.dry_run() {
            self.target.require_root(
                &format!("{command} the daemon"),
                &self.typed(&Run::Daemon(command)),
            )?;
        }
        Ok(Look::Do(Todo {
            why: match command {
                "restart" => "It is installed, and does not run.",
                _ => {
                    "It does Fartlek's work, as root, and starts whenever this machine does. \
                     Runners go on when it stops."
                }
            }
            .to_owned(),
            run: Run::Daemon(command),
            agreed: false,
        }))
    }

    async fn storage(&self) -> Result<Look, Failure> {
        let client = self.client().await?;
        let now = storage::get(&client).await?.path;
        let done = || {
            Look::Done(format!(
                "Runners' files go into {now}. `fartlek storage status` checks whether runners can \
                 work there."
            ))
        };
        let wanted = |path: &Path, agreed| {
            Look::Do(Todo {
                why: "Everything that runners have goes there: their programs, workspaces, caches \
                      and logs."
                    .to_owned(),
                run: Run::Storage(path.to_owned()),
                agreed,
            })
        };
        if let Some(path) = &self.args.storage {
            return Ok(match path.as_os_str() == now.as_str() {
                true => done(),
                false => wanted(path, true),
            });
        }
        // It was chosen already, or cannot be any more (STO-14).
        let default = self.target.paths(WHAT).ok();
        let default = default.map(|paths| paths.default_storage_root());
        let is_default = self.named.is_some() || default.is_none_or(|path| path == Path::new(&now));
        let accounts = accounts::list(&client).await?;
        let in_use = !runners::list(&client).await?.is_empty()
            || accounts.iter().any(|account| account.kind == "managed");
        if !is_default || in_use || self.args.ask.is_yes() || self.dry_run() {
            return Ok(done());
        }
        if !ask::is_terminal() {
            return Err(Failure {
                exit: Exit::Refused,
                what: "choose where runners' files go".to_owned(),
                why: "there is nobody at a terminal to ask".to_owned(),
                next: format!(
                    "Pass `--storage <directory>` for another volume, or `--yes` to use {now}."
                ),
            });
        }
        let path = ask::line(
            self.output,
            &format!(
                "\nRunners' files will go into {now}. That cannot be changed once there are runners. \
                 To have them on another volume, type the whole path of an empty directory there. \
                 To leave it as it is, press Enter.\nDirectory: "
            ),
        )
        .unwrap_or_default();
        Ok(match path.is_empty() {
            true => done(),
            false => wanted(Path::new(&path), true),
        })
    }

    /// Also gives the name of the account that the runner gets.
    /// `None` if there are several to choose from.
    async fn account(&self) -> Result<(Look, Option<String>), Failure> {
        let accounts = accounts::list(&self.client().await?).await?;
        let mut ready = accounts.iter().filter(|account| account.state == "ready");
        let found = match &self.args.account {
            Some(name) => ready.find(|account| account.name == *name),
            None => ready.next(),
        };
        if let Some(found) = found {
            let name = found.name.clone();
            let others = self.args.account.is_none() && ready.next().is_some();
            let text = match others {
                true => "This machine has accounts. `fartlek account ls` shows them.".to_owned(),
                false => format!(
                    "Jobs run as the account `{name}`. `fartlek account ls` shows every account."
                ),
            };
            return Ok((Look::Done(text), (!others).then_some(name)));
        }
        // One that is there and not ready was interrupted, and creating it again finishes it (ACC-25).
        let name = match (&self.args.account, accounts.first()) {
            (Some(name), _) => name.clone(),
            (None, Some(unfinished)) => unfinished.name.clone(),
            (None, None) => ACCOUNT.to_owned(),
        };
        let todo = Todo {
            why: "Jobs run as an account of their own, which keeps them away from your files. Nobody \
                  can sign in as it."
                .to_owned(),
            run: Run::Account(name.clone()),
            agreed: false,
        };
        Ok((Look::Do(todo), Some(name)))
    }

    /// Finds out who the person is on GitHub. Without a token this is where it ends, with how to sign
    /// in, and nobody is asked for one here (GH-6).
    async fn sign_in(&mut self) -> Result<Connection, Failure> {
        const SIGN_IN: &str = "find out who you are on GitHub";
        let client = self.client().await?;
        let connection = github::connect(&self.told, Some(&client), SIGN_IN).await?;
        let me = connection.github.who_am_i().await;
        let me = me.map_err(|error| connection.failure(SIGN_IN, &error))?;
        self.tell(
            "sign-in",
            "was-done",
            format!(
                "You are {} on GitHub. `fartlek auth status` shows what you can do there.",
                me.login
            ),
            None,
        )?;
        Ok(connection)
    }

    async fn runner(&self, connection: &Connection, account: Account) -> Result<Look, Failure> {
        let all = runners::list(&self.client().await?).await?;
        let wanted = self.args.runner.as_deref();
        let is_wanted = |runner: &&Entry| {
            wanted.is_none_or(|wanted| runner.target.eq_ignore_ascii_case(wanted))
        };
        let there: Vec<_> = all.iter().filter(is_wanted).collect();
        if self.args.no_runner {
            return Ok(Look::LeftOut(ADD_LATER.to_owned()));
        }
        // One that a run of this was interrupted at, for example.
        let broken = there.iter().find(|runner| runner.needs_repair());
        if let Some(broken) = broken.filter(|_| there.iter().all(|runner| runner.needs_repair())) {
            return Ok(Look::Do(Todo {
                why: broken.sentences(),
                run: Run::Repair(broken.name.clone()),
                agreed: false,
            }));
        }
        match &there[..] {
            [] => {}
            [only] if only.needs_someone() => return Ok(Look::Done(only.sentences())),
            [only] => {
                return Ok(Look::Done(format!(
                    "The runner `{0}` for {1} is {2}. `fartlek status {0}` shows more.",
                    only.name, only.target, only.state
                )));
            }
            several => {
                return Ok(Look::Done(format!(
                    "There are {} runners. `fartlek ls` shows them.",
                    several.len()
                )));
            }
        }
        let (target, agreed) = match wanted {
            Some(target) => (target.to_owned(), false),
            None if self.dry_run() => {
                let text = "It would ask what to add a runner for.";
                return Ok(Look::LeftOut(format!("{text} {ADD_LATER}")));
            }
            None => match self.choose_target(connection).await? {
                Some(target) => (target, true),
                None => return Ok(Look::LeftOut(ADD_LATER.to_owned())),
            },
        };
        let account = match account {
            Account::Is(name) => name,
            Account::ToChoose => self.choose_account().await?,
            // The command would only say that there is no such account.
            Account::WouldBe => {
                return Ok(Look::Later(format!(
                    "It would add a runner for {target}, once there is that account."
                )));
            }
        };
        Ok(Look::Do(Todo {
            why: format!("It runs the jobs of {target} on this machine."),
            run: Run::Add { target, account },
            agreed,
        }))
    }

    /// Has the person choose from what GitHub says they can add a runner for. `None` if they want none.
    async fn choose_target(&self, connection: &Connection) -> Result<Option<String>, Failure> {
        const LIST: &str = "list what you can add a runner for";
        if !ask::is_terminal() {
            return Err(nobody_to_choose());
        }
        let repositories = connection.github.repositories().await;
        let repositories = repositories.map_err(|error| connection.failure(LIST, &error))?;
        let organisations = match connection.github.organisations().await {
            Ok(organisations) => organisations,
            // Many tokens may not list them, and one can be typed all the same.
            Err(error) => {
                let Failure { why, .. } = connection.failure(LIST, &error);
                self.told.detail(&format!(
                    "Your organisations are not among the choices, because {why}."
                ));
                vec![]
            }
        };
        let manageable = |found: &&FoundRepository| found.administrator;
        let repositories = repositories.iter().filter(manageable);
        let repositories = repositories.map(|found| found.repository.to_string());
        let organisations = organisations.iter().map(ToString::to_string);
        // Repositories come newest first, and there can be any number of them.
        let choices: Vec<_> = organisations.chain(repositories).collect();
        let mut text = "\nWhat should the first runner run jobs for?\n".to_owned();
        for (index, choice) in choices.iter().take(OFFERED).enumerate() {
            let organisation = if choice.contains('/') { "" } else { " (org)" };
            text += &format!("  {:>2}. {choice}{organisation}\n", index + 1);
        }
        if choices.len() > OFFERED {
            text += &format!("  and {} more\n", choices.len() - OFFERED);
        }
        text +=
            "Type a number, or a name as `owner/name`. To add none now, press Enter.\nRunner for: ";
        loop {
            let answer = ask::line(self.output, &text).unwrap_or_default();
            if answer.is_empty() {
                return Ok(None);
            }
            let why = match answer.parse::<usize>() {
                Ok(number) => match number.checked_sub(1).and_then(|index| choices.get(index)) {
                    Some(choice) => return Ok(Some(choice.clone())),
                    None => format!("There is no number {number}."),
                },
                Err(_) => match GithubTarget::parse(&answer) {
                    Ok(target) => return Ok(Some(target.to_string())),
                    // It is not repeated, because it may be a token (GH-7).
                    Err(_) => "That is neither a repository nor an organisation.".to_owned(),
                },
            };
            text =
                format!("{why} Type a number or a name, or press Enter to add none.\nRunner for: ");
        }
    }

    /// With several accounts, nobody is guessed (ACC-4).
    async fn choose_account(&self) -> Result<String, Failure> {
        let accounts = accounts::list(&self.client().await?).await?;
        let ready = accounts.iter().filter(|account| account.state == "ready");
        let names: Vec<_> = ready.map(|account| account.name.as_str()).collect();
        if !ask::is_terminal() || self.dry_run() {
            return Err(Failure {
                exit: Exit::Refused,
                what: "choose the account that jobs run as".to_owned(),
                why: format!("this machine has several: {}", names.join(", ")),
                next: "Say which one with `--account <name>`.".to_owned(),
            });
        }
        loop {
            let question = format!(
                "Its jobs run as one of these: {}.\nAccount: ",
                names.join(", ")
            );
            match ask::line(self.output, &question) {
                Some(answer) if names.contains(&&*answer) => return Ok(answer),
                Some(answer) if !answer.is_empty() => {}
                _ => return Err(said_no("choose the account that jobs run as")),
            }
        }
    }

    // --- Doing them. ---

    async fn step(&mut self, name: &'static str, look: Look) -> Result<(), Failure> {
        let Todo { why, run, agreed } = match look {
            Look::Done(text) => return self.tell(name, "was-done", text, None),
            Look::LeftOut(text) => return self.tell(name, "left-out", text, None),
            Look::Later(text) => return self.tell(name, "would-do", text, None),
            Look::Do(todo) => todo,
        };
        let command = run.shown(&self.target.machine);
        if self.dry_run() {
            let text = format!("{why} It would run `{command}`.");
            self.tell(name, "would-do", text, Some(command))?;
        } else {
            let text = format!("{why} This runs `{command}`.");
            // The question says it, and is asked even if nothing else is printed.
            if agreed || self.args.ask.is_yes() {
                self.tell(name, "done", text, Some(command))?;
            } else {
                let question = format!("\n{}", self.titled(name, &text));
                confirm(self.output, &self.args.ask, WHAT, &question).map_err(|failure| {
                    match ask::is_terminal() {
                        true => said_no(WHAT),
                        false => failure,
                    }
                })?;
                self.note(name, "done", text, Some(command));
            }
        }
        self.run(run).await
    }

    fn titled(&self, step: &str, text: &str) -> String {
        let title = match step {
            "daemon" => "The daemon",
            "storage" => "Storage",
            "account" => "An account",
            "sign-in" => "GitHub",
            _ => "A runner",
        };
        format!("{} of 5. {title}. {text}", self.steps.len() + 1)
    }

    /// Says how a step stands, and keeps it for the JSON.
    fn tell(
        &mut self,
        step: &'static str,
        result: &'static str,
        text: String,
        command: Option<String>,
    ) -> Result<(), Failure> {
        let line = printable(&self.titled(step, &text));
        let space = if self.steps.is_empty() { "" } else { "\n" };
        let page = |_| format!("{space}{line}\n");
        self.told.page(&self.args.result, &(), page)?;
        self.note(step, result, text, command);
        Ok(())
    }

    fn note(
        &mut self,
        step: &'static str,
        result: &'static str,
        text: String,
        command: Option<String>,
    ) {
        self.steps.push(Step {
            step,
            result,
            text,
            command,
        });
    }

    fn finish(&self) -> Result<(), Failure> {
        let changed = self.steps.iter().any(|step| step.result == "done");
        let text = match (self.dry_run(), changed) {
            (true, _) => "\nNothing was changed.",
            (false, true) => {
                "\nThis machine is set up. `fartlek status` sums it up, and `fartlek doctor` checks \
                 everything."
            }
            (false, false) => "\nAll of it was there already, and nothing was changed.",
        };
        let report = Report {
            dry_run: self.dry_run(),
            changed,
            steps: &self.steps,
        };
        let page = |_| format!("{text}\n");
        self.output.page(&self.args.result, &report, page)
    }

    /// The whole command line of one of the commands about the daemon, for the one to run with `sudo`.
    /// The program is kept as it was typed.
    fn typed(&self, run: &Run) -> Vec<String> {
        let program = self.typed.clone().unwrap_or("fartlek".to_owned());
        let words = run.words(&self.target.machine);
        [vec![program], words].concat()
    }

    /// Runs a command as if the person had typed it.
    async fn run(&self, run: Run) -> Result<(), Failure> {
        let output = &self.told;
        let whole = self.typed(&run);
        let mut words = run.words(&self.target.machine);
        if self.dry_run() {
            words.push("--dry-run".to_owned());
        }
        // These ask something themselves. A repair was agreed to here.
        let asks = matches!(run, Run::Daemon("install") | Run::Storage(_));
        if self.args.ask.is_yes() && asks || matches!(run, Run::Repair(_)) {
            words.push("--yes".to_owned());
        }
        // What names the command itself, such as `account create`.
        let named = match run {
            Run::Add { .. } | Run::Repair(_) => 1,
            _ => 2,
        };
        let words = &words[named..];
        let socket = match (&self.named, &self.target.machine) {
            (None, Machine::This) => None,
            _ => Some(self.socket()?),
        };
        let socket = socket.as_deref();
        match run {
            Run::Daemon("restart") => service::restart(output, None, &parsed(words)?, &whole).await,
            Run::Daemon(_) => service::install(output, None, &parsed(words)?, &whole).await,
            Run::Storage(_) => {
                let command = StorageCommand::Init(parsed(words)?);
                storage_command::run(output, socket, &command).await
            }
            Run::Account(_) => {
                let command = AccountCommand::Create(parsed(words)?);
                account::run(output, socket, &command).await
            }
            Run::Add { .. } => add::run(output, socket, &parsed(words)?).await,
            Run::Repair(_) => repair::run(output, socket, &parsed(words)?).await,
        }
    }
}

impl Run {
    /// What a person types after `fartlek`.
    fn words(&self, machine: &Machine) -> Vec<String> {
        let words = |words: &[&str]| words.iter().map(|word| (*word).to_owned()).collect();
        match self {
            Self::Daemon(command) => match machine {
                Machine::This => words(&["daemon", command]),
                Machine::Pretend(dir) => {
                    let dir = dir.to_string_lossy();
                    words(&["daemon", command, "--simulate", "--dir", &dir])
                }
            },
            Self::Storage(path) => words(&["storage", "init", &path.to_string_lossy()]),
            Self::Account(name) => words(&["account", "create", name]),
            Self::Add { target, account } => words(&["add", target, "--account", account]),
            Self::Repair(name) => words(&["repair", name]),
        }
    }

    /// The whole command, as a person types it.
    fn shown(&self, machine: &Machine) -> String {
        let words = self.words(machine);
        let words: Vec<_> = words.iter().map(|word| for_a_shell(word)).collect();
        format!("fartlek {}", words.join(" "))
    }
}

/// Reads a command's arguments with the parser that reads them when they are typed.
fn parsed<A: Args>(words: &[String]) -> Result<A, Failure> {
    let command = A::augment_args(Command::new("fartlek").no_binary_name(true));
    let read = command.try_get_matches_from(words);
    let read = read.and_then(|read| A::from_arg_matches(&read));
    // What was given is not repeated: it may be something that is not for everyone to see.
    read.map_err(|error| Failure {
        exit: Exit::WrongCommandLine,
        what: WHAT.to_owned(),
        why: format!("a name or a path cannot be used: {}", error.kind()),
        next: "Give it another one.".to_owned(),
    })
}

fn nobody_to_choose() -> Failure {
    Failure {
        exit: Exit::Refused,
        what: WHAT.to_owned(),
        why: "there is nobody at a terminal to choose what to add a runner for".to_owned(),
        next:
            "Pass `--runner <owner>/<repository>`, or `--no-runner` to add none. With `--yes` it \
               asks nothing else."
                .to_owned(),
    }
}

/// Somebody was asked, and did not agree.
fn said_no(what: &str) -> Failure {
    Failure {
        exit: Exit::Refused,
        what: what.to_owned(),
        why: "the answer was not yes".to_owned(),
        next:
            "What was there before this question stays as it is. `fartlek setup` goes on from here \
               when you run it again."
                .to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use fartlek_platform::fake::FakePlatform;

    use super::*;
    use crate::output::Volume;
    use crate::terminal::When;

    #[derive(clap::Parser)]
    struct Typed {
        #[command(flatten)]
        args: SetupArgs,
    }

    /// As on this machine, for somebody who is not root. No test can get there with the real one.
    #[tokio::test]
    async fn cli_52_cli_54_without_root_it_gives_the_sudo_command_and_can_be_run_again() {
        let dir = tempfile::tempdir().unwrap();
        let fake = FakePlatform::new(dir.path()).unwrap();
        fake.set_caller_is_root(false);
        let output = Output::new(When::Never, Volume::Quiet);
        let Typed { args } = clap::Parser::parse_from(["fartlek", "--yes", "--no-runner"]);
        let mut guide = Guide {
            output: &output,
            told: output,
            args: &args,
            target: Target {
                machine: Machine::This,
                platform: fake.platform(),
            },
            named: None,
            typed: Some("/opt/bin/fartlek".to_owned()),
            steps: vec![],
        };
        let failure = and_again(guide.go().await.unwrap_err());
        assert_eq!(failure.what, "install the daemon");
        assert_eq!(
            failure.next,
            "Run `sudo /opt/bin/fartlek daemon install`. Then run `fartlek setup` again, which goes \
             on from here."
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    /// What it says it runs is what it runs.
    #[test]
    fn cli_54_every_command_it_shows_can_be_typed() {
        use crate::commands::{account::CreateArgs, add::AddArgs, repair::RepairArgs};
        use crate::commands::{service::InstallArgs, service::RestartArgs, storage::InitArgs};
        fn reads<A: Args>(run: &Run, named: usize) -> bool {
            let pretend = Machine::Pretend("/tmp/a machine".into());
            let machines = [Machine::This, pretend];
            let mut words = machines.iter().map(|machine| run.words(machine));
            words.all(|words| parsed::<A>(&words[named..]).is_ok())
        }
        assert!(reads::<InstallArgs>(&Run::Daemon("install"), 2));
        assert!(reads::<RestartArgs>(&Run::Daemon("restart"), 2));
        assert!(reads::<InitArgs>(&Run::Storage("/a b".into()), 2));
        assert!(reads::<CreateArgs>(&Run::Account("ci".into()), 2));
        assert!(reads::<RepairArgs>(&Run::Repair("web".into()), 1));
        let add = Run::Add {
            target: "acme/web".into(),
            account: "ci".into(),
        };
        assert!(reads::<AddArgs>(&add, 1));
        let shown = add.shown(&Machine::This);
        assert_eq!(shown, "fartlek add acme/web --account ci");
        let odd = Run::Account("-ghp_not_a_real_token".into());
        let Err(failure) = parsed::<CreateArgs>(&odd.words(&Machine::This)[2..]) else {
            panic!("that is no name");
        };
        assert!(!format!("{failure:?}").contains("ghp_"));
    }
}
