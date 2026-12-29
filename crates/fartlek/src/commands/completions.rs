//! `fartlek completions <shell>`

use clap::{Args, CommandFactory, ValueEnum};

use crate::Cli;
use crate::failure::Failure;
use crate::output::Output;

#[derive(Args)]
pub struct CompletionsArgs {
    /// The shell to print a script for.
    #[arg(value_enum)]
    shell: Shell,
}

#[derive(Clone, Copy, ValueEnum)]
enum Shell {
    Bash,
    Zsh,
    Fish,
}

pub fn run(output: &Output, args: &CompletionsArgs) -> Result<(), Failure> {
    let shell = match args.shell {
        Shell::Bash => clap_complete::Shell::Bash,
        Shell::Zsh => clap_complete::Shell::Zsh,
        Shell::Fish => clap_complete::Shell::Fish,
    };
    // Written to memory first, because the generator panics when writing fails.
    let mut script = Vec::new();
    clap_complete::generate(shell, &mut Cli::command(), "fartlek", &mut script);
    output.document(&String::from_utf8_lossy(&script))
}
