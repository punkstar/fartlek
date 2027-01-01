//! `fartlek completions <shell>`

use clap::{Args, ValueEnum};
use clap_complete::env::{Bash, EnvCompleter, Fish, Zsh};

use crate::completion;
use crate::failure::Failure;
use crate::output::Output;

const HOW: &str = "\
Have your shell read the script whenever it starts:
  bash  source <(fartlek completions bash)    in ~/.bashrc
  zsh   source <(fartlek completions zsh)     in ~/.zshrc, after compinit
  fish  fartlek completions fish | source     in ~/.config/fish/config.fish";

#[derive(Args)]
#[command(after_help = HOW)]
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
    let shell: &dyn EnvCompleter = match args.shell {
        Shell::Bash => &Bash,
        Shell::Zsh => &Zsh,
        Shell::Fish => &Fish,
    };
    output.document(&completion::script(shell))
}
