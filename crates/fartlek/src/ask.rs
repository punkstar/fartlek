//! Asking before something is removed or replaced (CLI-20, CLI-21), and showing what a command would
//! do without doing it (CLI-22).
//!
//! A command says what it is about to do as [`Change`]s. [`confirm_changes`] and [`show_changes`]
//! show the same ones, so what a person agrees to is what `--dry-run` said.

use std::io::{self, IsTerminal};

use clap::Args;
use serde::Serialize;

use crate::failure::{Exit, Failure};
use crate::output::{Output, ResultArgs};
use crate::table::printable;

/// The options of every command that asks first.
#[derive(Args, Default)]
pub struct AskArgs {
    /// Do it without asking.
    #[arg(long)]
    yes: bool,
}

impl AskArgs {
    /// For a command that does something for another one, which has asked.
    pub fn yes() -> Self {
        Self { yes: true }
    }

    pub fn is_yes(&self) -> bool {
        self.yes
    }
}

/// The option of every command that changes something.
#[derive(Args, Default)]
pub struct DryRunArgs {
    /// Only show what it would do.
    #[arg(long)]
    pub dry_run: bool,
}

/// Something that a command is about to do. The fields are what `--json` prints with `--dry-run`, so
/// they are only ever added to (CLI-2).
#[derive(Serialize)]
pub struct Change {
    /// It can be read after "This will", such as "remove the runner `web`".
    pub what: String,
    /// What that means, in order. Each can be read after "This will" too.
    pub steps: Vec<String>,
}

#[derive(Serialize)]
struct DryRun<'a> {
    dry_run: bool,
    changes: &'a [Change],
}

/// Writes changes as a person reads them, after "This will" or "This would".
fn listed(start: &str, changes: &[Change]) -> String {
    let mut lines = vec![];
    for Change { what, steps } in changes {
        let end = if steps.is_empty() { "." } else { ":" };
        lines.push(format!("{start} {what}{end}"));
        lines.extend(steps.iter().map(|step| format!("  - {step}")));
    }
    lines.join("\n")
}

/// Shows what a command would do, as its result (CLI-22). The caller then does nothing.
pub fn show_changes(
    output: &Output,
    result: &ResultArgs,
    changes: &[Change],
) -> Result<(), Failure> {
    let json = DryRun {
        dry_run: true,
        changes,
    };
    output.page(result, &json, |_| {
        let text = match changes {
            [] => "There is nothing to do.".to_owned(),
            _ => listed("This would", changes) + "\nNothing was changed.",
        };
        text.lines().map(|line| printable(line) + "\n").collect()
    })
}

/// Whether somebody can answer.
pub fn is_terminal() -> bool {
    io::stdin().is_terminal()
}

/// Asks for one line, and gives back what was typed without the space around it. `None` if nobody
/// answers any more. Only for somebody at a terminal (CLI-21).
pub fn line(output: &Output, question: &str) -> Option<String> {
    output.question(question);
    let mut answer = String::new();
    let read = io::stdin().read_line(&mut answer).ok()?;
    (read > 0).then(|| answer.trim().to_owned())
}

/// Like [`confirm`], for changes. Returns whether a person was asked, which takes a while, so that
/// things may be different now.
pub fn confirm_changes(
    output: &Output,
    args: &AskArgs,
    what: &str,
    changes: &[Change],
) -> Result<bool, Failure> {
    confirm(output, args, what, &listed("This will", changes))?;
    Ok(!args.yes)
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
