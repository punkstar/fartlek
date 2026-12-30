//! The `fartlek` executable: the CLI, the TUI and the daemon in one program.

use clap::Parser;

/// A terminal-based manager for self-hosted GitHub Actions runners.
#[derive(Parser)]
#[command(name = "fartlek", version, arg_required_else_help = true)]
struct Cli {}

fn main() {
    Cli::parse();
}
