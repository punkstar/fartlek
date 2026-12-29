//! Asking before something is removed or replaced (CLI-20, CLI-21).

use std::io::{self, IsTerminal};

use clap::Args;

use crate::failure::{Exit, Failure};
use crate::output::Output;

/// The options of every command that asks first.
#[derive(Args)]
pub struct AskArgs {
    /// Do it without asking.
    #[arg(long)]
    yes: bool,
}

/// Goes on only if the person says yes, or has said so already with `--yes`.
///
/// `what` completes "Could not …", and `will_do` is whole sentences that say what happens after
/// a yes.
pub fn confirm(output: &Output, args: &AskArgs, what: &str, will_do: &str) -> Result<(), Failure> {
    if args.yes {
        return Ok(());
    }
    let refused = |why: &str, next: &str| Failure {
        exit: Exit::Refused,
        what: what.to_owned(),
        why: why.to_owned(),
        next: next.to_owned(),
    };
    let stdin = io::stdin();
    if !stdin.is_terminal() {
        return Err(refused(
            "that needs a yes, and there is nobody at a terminal to ask",
            "Pass `--yes` to go ahead, or `--dry-run` to see what it would do.",
        ));
    }
    output.question(&format!("{will_do}\nGo ahead? [y/N] "));
    let mut answer = String::new();
    // An answer that cannot be read is not a yes.
    let read = stdin.read_line(&mut answer).is_ok();
    let answer = answer.trim().to_ascii_lowercase();
    if read && ["y", "yes"].contains(&&*answer) {
        return Ok(());
    }
    Err(refused(
        "the answer was not yes",
        "Nothing was changed. Run the command again if you change your mind.",
    ))
}
