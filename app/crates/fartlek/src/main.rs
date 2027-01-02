//! The `fartlek` executable: the CLI, the TUI and the daemon in one program.

#![warn(clippy::print_stdout, clippy::print_stderr)]

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, CommandFactory, Parser, Subcommand, ValueEnum};
use fartlek_core::looks_like_token;
use fartlek_daemon::{LogFormat, NotStarted};
use fartlek_platform::native;

mod accounts;
mod ask;
mod browser;
mod checklist;
mod commands;
mod completion;
mod config;
mod daemon;
mod failure;
mod findings;
mod github;
mod machines;
mod operation;
mod output;
mod registration;
mod runners;
mod running;
mod storage;
mod table;
mod terminal;
mod tui;
mod watch;

use commands::account::{self, AccountCommand};
use commands::add::{self, AddArgs};
use commands::apply::{self, ApplyArgs};
use commands::auth::{self, AuthCommand};
use commands::completions::{self, CompletionsArgs};
use commands::doctor::{self, DoctorArgs};
use commands::env::{self, EnvArgs};
use commands::export::{self, ExportArgs};
use commands::fallback::{self, FallbackCommand};
use commands::follow::{self, FollowArgs};
use commands::jobs::{self, JobsArgs};
use commands::label::{self, LabelArgs};
use commands::linux::{self, LinuxCommand};
use commands::logs::{self, LogsArgs};
use commands::ls::{self, LsArgs};
use commands::metrics::{self as metrics_command, MetricsCommand};
use commands::plan::{self, PlanArgs};
use commands::pretend::{self, PretendArgs};
use commands::pretend_session::{self, PretendSessionArgs};
use commands::pretend_volume::{self, PretendVolumeArgs};
use commands::repair::{self, RepairArgs};
use commands::rm::{self, RmArgs};
use commands::running::{self as start_stop, RestartArgs, StartArgs, StopArgs};
use commands::service;
use commands::set::{self, SetArgs};
use commands::setup::{self, SetupArgs};
use commands::status::{self, StatusArgs};
use commands::storage::{self as storage_command, StorageCommand};
use commands::version::{self, VersionArgs};
use failure::{Exit, Failure};
use output::{Output, Volume};
use terminal::When;

/// A terminal-based manager for self-hosted GitHub Actions runners.
#[derive(Parser)]
#[command(name = "fartlek", version)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,

    #[command(flatten)]
    global: GlobalArgs,
}

#[derive(Subcommand)]
enum Command {
    /// Set this machine up, step by step. It can be run again at any time.
    Setup(SetupArgs),
    /// Add a runner for a repository.
    Add(AddArgs),
    /// List the runners on this machine.
    Ls(LsArgs),
    /// Show runners in detail, or a summary of the machine.
    Status(StatusArgs),
    /// Start runners, now and whenever this machine starts.
    Start(StartArgs),
    /// Stop runners after their current jobs, or at once.
    Stop(StopArgs),
    /// Stop runners after their current jobs, or at once, and start them again.
    Restart(RestartArgs),
    /// Remove runners from this machine and from GitHub.
    Rm(RmArgs),
    /// Register runners again whose registration was lost, or that never got one.
    Repair(RepairArgs),
    /// Set the labels of runners, here and on GitHub.
    Label(LabelArgs),
    /// Set what the machines of Linux runners may use.
    Set(SetArgs),
    /// Show or change the extra environment variables of runners' jobs.
    Env(EnvArgs),
    /// Print a runner's log.
    Logs(LogsArgs),
    /// Show the jobs that runners have run.
    Jobs(JobsArgs),
    /// Show what would make this machine as `fartlek.toml` says.
    Plan(PlanArgs),
    /// Make this machine as `fartlek.toml` says.
    Apply(ApplyArgs),
    /// Print a `fartlek.toml` that describes this machine as it is.
    Export(ExportArgs),
    /// Follow an operation until it has ended, and show its result.
    Follow(FollowArgs),
    /// Try following an operation that does nothing.
    #[command(hide = true)]
    Pretend(PretendArgs),
    /// Sign a user in at the desktop of a pretend machine, or out.
    #[command(hide = true)]
    PretendSession(PretendSessionArgs),
    /// Unplug the volume with runners' files on a pretend machine, or plug it in again.
    #[command(hide = true)]
    PretendVolume(PretendVolumeArgs),
    /// Run GitHub's runner. Only a runner's service does this.
    #[command(hide = true)]
    Shim {
        /// The runner's name.
        name: String,
    },
    /// Run Linux machines, one after another. Only a Linux runner's service does this.
    #[command(hide = true)]
    Machine {
        /// The runner's name.
        name: String,
    },
    /// Run one Linux machine. Only `fartlek machine` does this.
    #[command(hide = true)]
    OneMachine,
    /// Hold the GitHub App's key, and register Linux runners. Only its service does this.
    #[command(hide = true)]
    KeyKeeper,
    /// Pretend to be GitHub's runner. Only the shim does this, on a pretend machine.
    #[command(hide = true)]
    PretendRunner {
        /// The runner's `run.sh`.
        script: PathBuf,
    },
    /// Manage the accounts that runners run as.
    #[command(subcommand)]
    Account(AccountCommand),
    /// Show or choose where runners' files are.
    #[command(subcommand)]
    Storage(StorageCommand),
    /// Show or choose whether Prometheus can read how the runners are doing.
    #[command(subcommand)]
    Metrics(MetricsCommand),
    /// Manage what Linux runners need on this machine.
    #[command(subcommand)]
    Linux(LinuxCommand),
    /// Set repositories up for the action that uses GitHub's runners when yours are busy or off.
    #[command(subcommand)]
    Fallback(FallbackCommand),
    /// Manage how you are signed in to GitHub.
    #[command(subcommand)]
    Auth(AuthCommand),
    /// Show the versions of this program and of the daemon.
    Version(VersionArgs),
    /// Print a script that completes commands and flags in your shell.
    Completions(CompletionsArgs),
    /// Check everything, and say what is wrong and what to do about it.
    Doctor(DoctorArgs),
    /// Manage the daemon, which does Fartlek's work.
    #[command(subcommand)]
    Daemon(DaemonCommand),
}

/// Options that every command accepts.
#[derive(Args)]
#[command(next_help_heading = "Global options")]
struct GlobalArgs {
    /// Reach the daemon at this socket instead of this machine's own.
    #[arg(long, global = true, env = "FARTLEK_SOCKET", value_name = "PATH")]
    socket: Option<PathBuf>,

    /// When to use colour.
    #[arg(
        long,
        global = true,
        value_enum,
        default_value = "auto",
        value_name = "WHEN"
    )]
    color: When,

    /// Never use colour. The same as `--color never`.
    #[arg(long, global = true, conflicts_with = "color")]
    no_color: bool,

    /// Print only errors.
    #[arg(long, global = true)]
    quiet: bool,

    /// Also say what Fartlek is doing, and why.
    #[arg(long, global = true, conflicts_with = "quiet")]
    verbose: bool,
}

impl GlobalArgs {
    fn output(&self) -> Output {
        let color = if self.no_color {
            When::Never
        } else {
            self.color
        };
        let volume = match (self.quiet, self.verbose) {
            (true, _) => Volume::Quiet,
            (false, true) => Volume::Verbose,
            (false, false) => Volume::Normal,
        };
        Output::new(color, volume)
    }
}

#[derive(Subcommand)]
enum DaemonCommand {
    /// Install the daemon as a service, which starts now and whenever this machine starts.
    Install(service::InstallArgs),
    /// Remove the daemon's service. Every runner has to be stopped first. When no runner and no account
    /// is left either, this also deletes Fartlek's own files.
    Uninstall(service::UninstallArgs),
    /// Show whether the daemon is installed, running and up to date.
    Status(service::StatusArgs),
    /// Stop the daemon and start it again. Runners go on running.
    Restart(service::RestartArgs),
    /// Run the daemon in the foreground, until Ctrl-C or SIGTERM.
    Run(RunArgs),
}

#[derive(Args)]
struct RunArgs {
    /// Manage a pretend machine. Needs no root and touches no real account, service or volume.
    #[arg(long)]
    simulate: bool,

    /// Keep the pretend machine in this directory, which must exist. Its runners go on running
    /// when the daemon stops, until the directory is deleted. Without this, the machine gets a new
    /// directory, which is deleted when the daemon stops.
    #[arg(long, requires = "simulate", value_name = "DIRECTORY")]
    dir: Option<PathBuf>,

    /// Start a new pretend machine without the accounts and runners it would otherwise have.
    #[arg(long, requires = "simulate")]
    empty: bool,

    /// How to write the log, which goes to standard error.
    #[arg(long, value_enum, default_value = "text", value_name = "FORMAT")]
    log_format: LogFormatArg,
}

impl RunArgs {
    fn mode(&self) -> running::Mode<'_> {
        let empty = self.empty;
        match (self.simulate, &self.dir) {
            (false, _) => running::Mode::Real,
            (true, None) => running::Mode::SimulatedInNewDirectory { empty },
            (true, Some(dir)) => running::Mode::Simulated { dir, empty },
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum LogFormatArg {
    Text,
    Json,
}

impl From<LogFormatArg> for LogFormat {
    fn from(format: LogFormatArg) -> Self {
        match format {
            LogFormatArg::Text => Self::Text,
            LogFormatArg::Json => Self::Json,
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().collect();
    if let Some((shell, words)) = completion::asked_for(&args) {
        completion::answer(&shell, words);
        // Whatever went wrong, whoever pressed Tab is typing something else (CLI-31).
        return ExitCode::SUCCESS;
    }
    let cli = match Cli::try_parse_from(&args) {
        Ok(cli) => cli,
        Err(answer) => {
            let output = Output::new(color_asked_for(&args), Volume::Normal);
            return match output.usage(&answer, &tokens_in(&args)) {
                Ok(()) => ExitCode::SUCCESS,
                Err(exit) => exit.into(),
            };
        }
    };
    let output = cli.global.output();
    let done = match &cli.command {
        Some(Command::Daemon(DaemonCommand::Run(args))) => {
            return running::run(&output, args.mode(), args.log_format.into());
        }
        Some(Command::Daemon(command)) => wait_for(manage(
            &output,
            cli.global.socket.as_deref(),
            command,
            &args,
        )),
        Some(Command::Shim { name }) => return shim(&output, name),
        Some(Command::Machine { name }) => {
            return serve(&output, name, fartlek_daemon::run_machines(name, &native()));
        }
        Some(Command::OneMachine) => return fartlek_daemon::run_one_machine(&native()).into(),
        Some(Command::KeyKeeper) => {
            return ended(&output, "run the key keeper", fartlek_daemon::keeper::run());
        }
        Some(Command::PretendRunner { script }) => {
            return fartlek_daemon::run_pretend_runner(script);
        }
        Some(Command::Version(args)) => {
            wait_for(version::run(&output, cli.global.socket.as_deref(), args))
        }
        Some(Command::Setup(setup)) => wait_for(setup::run(
            &output,
            cli.global.socket.as_deref(),
            setup,
            &words(&args),
        )),
        Some(Command::Add(args)) => wait_for(add::run(&output, cli.global.socket.as_deref(), args)),
        Some(Command::Ls(args)) => wait_for(ls::run(&output, cli.global.socket.as_deref(), args)),
        Some(Command::Status(args)) => {
            wait_for(status::run(&output, cli.global.socket.as_deref(), args))
        }
        Some(Command::Start(args)) => wait_for(start_stop::start(
            &output,
            cli.global.socket.as_deref(),
            args,
        )),
        Some(Command::Stop(args)) => wait_for(start_stop::stop(
            &output,
            cli.global.socket.as_deref(),
            args,
        )),
        Some(Command::Restart(args)) => wait_for(start_stop::restart(
            &output,
            cli.global.socket.as_deref(),
            args,
        )),
        Some(Command::Rm(args)) => wait_for(rm::run(&output, cli.global.socket.as_deref(), args)),
        Some(Command::Repair(args)) => {
            wait_for(repair::run(&output, cli.global.socket.as_deref(), args))
        }
        Some(Command::Label(args)) => {
            wait_for(label::run(&output, cli.global.socket.as_deref(), args))
        }
        Some(Command::Set(args)) => wait_for(set::run(&output, cli.global.socket.as_deref(), args)),
        Some(Command::Env(args)) => wait_for(env::run(&output, cli.global.socket.as_deref(), args)),
        Some(Command::Logs(args)) => {
            wait_for(logs::run(&output, cli.global.socket.as_deref(), args))
        }
        Some(Command::Jobs(args)) => {
            wait_for(jobs::run(&output, cli.global.socket.as_deref(), args))
        }
        Some(Command::Plan(args)) => {
            wait_for(plan::run(&output, cli.global.socket.as_deref(), args))
        }
        Some(Command::Apply(args)) => {
            wait_for(apply::run(&output, cli.global.socket.as_deref(), args))
        }
        Some(Command::Export(args)) => {
            wait_for(export::run(&output, cli.global.socket.as_deref(), args))
        }
        Some(Command::Follow(args)) => {
            wait_for(follow::run(&output, cli.global.socket.as_deref(), args))
        }
        Some(Command::PretendSession(args)) => wait_for(pretend_session::run(
            &output,
            cli.global.socket.as_deref(),
            args,
        )),
        Some(Command::PretendVolume(args)) => wait_for(pretend_volume::run(
            &output,
            cli.global.socket.as_deref(),
            args,
        )),
        Some(Command::Pretend(args)) => {
            wait_for(pretend::run(&output, cli.global.socket.as_deref(), args))
        }
        Some(Command::Account(command)) => {
            wait_for(account::run(&output, cli.global.socket.as_deref(), command))
        }
        Some(Command::Storage(command)) => wait_for(storage_command::run(
            &output,
            cli.global.socket.as_deref(),
            command,
        )),
        Some(Command::Metrics(command)) => wait_for(metrics_command::run(
            &output,
            cli.global.socket.as_deref(),
            command,
        )),
        Some(Command::Linux(command)) => wait_for(linux::run(
            &output,
            cli.global.socket.as_deref(),
            command,
            &words(&args),
        )),
        Some(Command::Fallback(command)) => wait_for(fallback::run(
            &output,
            cli.global.socket.as_deref(),
            command,
        )),
        Some(Command::Auth(command)) => {
            wait_for(auth::run(&output, cli.global.socket.as_deref(), command))
        }
        Some(Command::Doctor(args)) => {
            wait_for(doctor::run(&output, cli.global.socket.as_deref(), args))
        }
        Some(Command::Completions(args)) => completions::run(&output, args),
        None => match tui::screen(&output) {
            Some(color) => wait_for(tui::run(color, cli.global.socket.as_deref())),
            None => output.help(&mut Cli::command()),
        },
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => output.fail(&failure).into(),
    }
}

/// A command line as text.
fn words(args: &[OsString]) -> Vec<String> {
    let words = args.iter().map(|arg| arg.to_string_lossy().into_owned());
    words.collect()
}

/// Runs a command that manages the daemon's service. `args` is the whole command line.
async fn manage(
    output: &Output,
    socket: Option<&Path>,
    command: &DaemonCommand,
    args: &[OsString],
) -> Result<(), Failure> {
    let typed = words(args);
    match command {
        DaemonCommand::Install(args) => service::install(output, socket, args, &typed).await,
        DaemonCommand::Uninstall(args) => service::uninstall(output, socket, args, &typed).await,
        DaemonCommand::Status(args) => service::status(output, socket, args).await,
        DaemonCommand::Restart(args) => service::restart(output, socket, args, &typed).await,
        // `main` has done this without a runtime, because the daemon has its own.
        DaemonCommand::Run(_) => Ok(()),
    }
}

/// Runs a runner to its end. The service manager keeps what this prints, beside the runner's log.
fn shim(output: &Output, name: &str) -> ExitCode {
    serve(output, name, fartlek_daemon::run_shim(name))
}

fn serve(output: &Output, name: &str, result: Result<u8, NotStarted>) -> ExitCode {
    let what = format!("run the runner `{}`", name.escape_default());
    ended(output, &what, result)
}

fn ended(output: &Output, what: &str, result: Result<u8, NotStarted>) -> ExitCode {
    match result {
        Ok(code) => code.into(),
        Err(NotStarted { why, next }) => output
            .fail(&Failure {
                exit: Exit::CommandFailed,
                what: what.to_owned(),
                why,
                next,
            })
            .into(),
    }
}

/// Runs a command that talks to the daemon.
fn wait_for(command: impl Future<Output = Result<(), Failure>>) -> Result<(), Failure> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| Failure {
            exit: Exit::CommandFailed,
            what: "start the command".to_owned(),
            why: format!("the system refused what it needs: {error}"),
            next: "Close some programs, then run the command again.".to_owned(),
        })?
        .block_on(command)
}

/// Finds the tokens that someone put on the command line, where none belongs. The parser quotes
/// what it does not understand, and a token must not be printed (GH-7).
fn tokens_in(args: &[OsString]) -> Vec<&str> {
    args.iter()
        .filter_map(|arg| arg.to_str())
        .flat_map(|arg| arg.split('='))
        .filter(|part| looks_like_token(part))
        .collect()
}

/// Finds what a command line that could not be parsed says about colour, so that the message
/// about it obeys that too (CLI-3).
fn color_asked_for(args: &[OsString]) -> When {
    let mut color = When::Auto;
    let mut args = args
        .iter()
        .filter_map(|arg| arg.to_str())
        .take_while(|arg| *arg != "--");
    while let Some(arg) = args.next() {
        let value = match arg {
            "--no-color" => return When::Never,
            "--color" => args.next(),
            _ => arg.strip_prefix("--color="),
        };
        if let Some(asked) = value.and_then(|value| When::from_str(value, false).ok()) {
            color = asked;
        }
    }
    color
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_line_is_well_formed() {
        Cli::command().debug_assert();
    }

    /// Every command that is not listed here changes something. A new one that does not has to be
    /// added here, and any other has to accept `--dry-run`.
    #[test]
    fn cli_22_every_command_that_changes_something_can_say_what_it_would_do() {
        const CHANGE_NOTHING: [&str; 17] = [
            "ls",
            "status",
            "logs",
            "jobs",
            "plan",
            "export",
            "follow",
            "version",
            "completions",
            "doctor",
            "account ls",
            "storage status",
            "metrics dashboard",
            "metrics status",
            "auth status",
            "daemon status",
            // It is the daemon.
            "daemon run",
        ];
        fn check(command: &clap::Command, path: &str, seen: &mut Vec<String>) {
            for command in command.get_subcommands().filter(|c| !c.is_hide_set()) {
                let path = format!("{path} {}", command.get_name());
                let path = path.trim_start();
                if command.has_subcommands() {
                    check(command, path, seen);
                }
                // `doctor` does something by itself too.
                if command.is_subcommand_required_set() {
                    continue;
                }
                let can = command.get_arguments().any(|arg| arg.get_id() == "dry_run");
                assert_ne!(can, CHANGE_NOTHING.contains(&path), "{path}");
                seen.push(path.to_owned());
            }
        }
        let mut seen = vec![];
        check(&Cli::command(), "", &mut seen);
        for name in CHANGE_NOTHING {
            assert!(seen.iter().any(|seen| seen == name), "{name}");
        }
    }

    #[test]
    fn cli_3_a_wrong_command_line_still_says_whether_to_use_colour() {
        let asked = |line: &str| {
            let args: Vec<_> = line.split(' ').map(OsString::from).collect();
            color_asked_for(&args)
        };
        assert_eq!(asked("fartlek versoin"), When::Auto);
        assert_eq!(asked("fartlek --no-color versoin"), When::Never);
        assert_eq!(asked("fartlek versoin --color always"), When::Always);
        assert_eq!(asked("fartlek versoin --color=never"), When::Never);
        assert_eq!(asked("fartlek versoin -- --no-color"), When::Auto);
    }
}
