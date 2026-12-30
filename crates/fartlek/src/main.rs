//! The `fartlek` executable: the CLI, the TUI and the daemon in one program.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand, ValueEnum};
use fartlek_daemon::{LogFormat, Mode};

/// A terminal-based manager for self-hosted GitHub Actions runners.
#[derive(Parser)]
#[command(name = "fartlek", version, arg_required_else_help = true)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Manage the daemon, which does Fartlek's work.
    #[command(subcommand)]
    Daemon(DaemonCommand),
}

#[derive(Subcommand)]
enum DaemonCommand {
    /// Run the daemon in the foreground, until Ctrl-C or SIGTERM.
    Run(RunArgs),
}

#[derive(Args)]
struct RunArgs {
    /// Manage a pretend machine. Needs no root and touches no real account, service or volume.
    #[arg(long, requires = "dir")]
    simulate: bool,

    /// The directory a pretend machine is kept in. It must exist.
    #[arg(long, requires = "simulate", value_name = "DIRECTORY")]
    dir: Option<PathBuf>,

    /// How to write the log, which goes to standard error.
    #[arg(long, value_enum, default_value = "text", value_name = "FORMAT")]
    log_format: LogFormatArg,
}

#[derive(Clone, Copy, ValueEnum)]
enum LogFormatArg {
    Text,
    Json,
}

fn main() -> ExitCode {
    match Cli::parse().command {
        Command::Daemon(DaemonCommand::Run(args)) => run_daemon(args),
    }
}

fn run_daemon(args: RunArgs) -> ExitCode {
    // `--simulate` and `--dir` are only accepted together.
    let mode = match args.dir {
        Some(dir) => Mode::Simulated { dir },
        None => Mode::Real,
    };
    let format = match args.log_format {
        LogFormatArg::Text => LogFormat::Text,
        LogFormatArg::Json => LogFormat::Json,
    };
    fartlek_daemon::run(mode, format)
}
