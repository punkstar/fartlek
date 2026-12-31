//! How a command fails. There is no other way: a command returns a [`Failure`], and `main`
//! prints it and exits with its code.

use std::process::ExitCode;

use fartlek_core::Invalid;

/// The exit codes (CLI-12). They are part of the interface, so a number never changes its
/// meaning.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Exit {
    CommandFailed = 1,
    WrongCommandLine = 2,
    DaemonUnreachable = 3,
    /// GitHub sign-in is missing or lacks a permission.
    SignIn = 4,
    /// Some of several things failed.
    SomeFailed = 5,
    /// The thing named does not exist.
    NoSuchThing = 6,
    /// It needs confirmation, or a flag that the message names.
    Refused = 7,
    /// Someone pressed Ctrl-C while the command followed an operation (CLI-41).
    Interrupted = 130,
}

impl From<Exit> for ExitCode {
    fn from(exit: Exit) -> Self {
        Self::from(exit as u8)
    }
}

/// What failed, why, and what to do next (CLI-10). It is printed as
///
/// ```text
/// error: Could not {what}, because {why}.
///   {next}
/// ```
#[derive(Debug)]
pub struct Failure {
    pub exit: Exit,
    /// Completes "Could not …".
    pub what: String,
    /// Completes "because …".
    pub why: String,
    /// One or more whole sentences. They name the command that helps, if there is one.
    pub next: String,
}

impl Failure {
    /// Something on the command line cannot be used.
    pub fn invalid(what: &str, invalid: Invalid) -> Self {
        Self {
            exit: Exit::WrongCommandLine,
            what: what.to_owned(),
            why: invalid.why,
            next: invalid.next,
        }
    }

    /// Something was named that does not exist. Suggests the closest name that does
    /// (CLI-11).
    ///
    /// `kind` is the word for such a thing, such as "runner", and `list` the command that
    /// shows them all.
    pub fn no_such<'a>(
        kind: &str,
        name: &str,
        known: impl IntoIterator<Item = &'a str>,
        list: &str,
    ) -> Self {
        let suggestion = closest(name, known)
            .map(|known| format!("Did you mean `{known}`? "))
            .unwrap_or_default();
        Self {
            exit: Exit::NoSuchThing,
            what: format!("find the {kind} `{name}`"),
            why: format!("there is no {kind} with that name"),
            next: format!("{suggestion}Run `{list}` to see every {kind}."),
        }
    }
}

/// The known name most like the one given, if any is like it. The argument parser uses the
/// same measure and limit for commands and flags.
fn closest<'a>(name: &str, known: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    known
        .into_iter()
        .map(|known| (strsim::jaro(name, known), known))
        .filter(|(likeness, _)| *likeness > 0.7)
        .max_by(|(a, _), (b, _)| a.total_cmp(b))
        .map(|(_, known)| known)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_12_exit_codes_are_the_ones_in_the_spec() {
        let codes = [
            (Exit::CommandFailed, 1),
            (Exit::WrongCommandLine, 2),
            (Exit::DaemonUnreachable, 3),
            (Exit::SignIn, 4),
            (Exit::SomeFailed, 5),
            (Exit::NoSuchThing, 6),
            (Exit::Refused, 7),
            (Exit::Interrupted, 130),
        ];
        for (exit, code) in codes {
            assert_eq!(ExitCode::from(exit), ExitCode::from(code), "{exit:?}");
        }
    }

    #[test]
    fn cli_11_a_mistyped_name_gets_the_closest_one() {
        let known = ["api", "ios-app", "ios-app-2"];
        let failure = Failure::no_such("runner", "ios-ap", known, "fartlek ls");
        assert_eq!(failure.exit, Exit::NoSuchThing);
        assert_eq!(
            failure.next,
            "Did you mean `ios-app`? Run `fartlek ls` to see every runner."
        );

        let failure = Failure::no_such("runner", "zzz", known, "fartlek ls");
        assert_eq!(failure.next, "Run `fartlek ls` to see every runner.");
    }
}
