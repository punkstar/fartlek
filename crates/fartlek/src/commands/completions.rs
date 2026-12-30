//! `fartlek completions <shell>`

use clap::{Args, Command, CommandFactory, ValueEnum};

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
    clap_complete::generate(
        shell,
        &mut without_hidden(&Cli::command()),
        "fartlek",
        &mut script,
    );
    output.document(&String::from_utf8_lossy(&script))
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
}
