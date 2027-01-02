//! What runners with a desktop need of the machine: that nobody is asked for a password before a UI test
//! (GUI-8), and somebody who signs in after a restart (GUI-7).

use super::storage::Answer;
use super::{About, Finding, Note, Report, Unchecked};
use crate::name::some_of;
use crate::runner::RunnerName;

/// What makes macOS stop asking. It asks for an administrator's password itself, once.
pub const STOP_ASKING: &str =
    "sudo automationmodetool enable-automationmode-without-authentication";

/// What there is to know. It is asked only while there is a runner with a desktop.
#[derive(Clone, Debug)]
pub struct Facts<'a> {
    /// Each user who has such runners, with these.
    pub desktops: Vec<Desktop<'a>>,
    /// Whether the machine asks for a password before a UI test may drive an app. `None` if it has no
    /// such setting.
    pub asks_for_password: Answer<Option<bool>>,
    pub sign_in: Answer<SignIn>,
}

#[derive(Clone, Debug)]
pub struct Desktop<'a> {
    /// The system's name for the user.
    pub user: String,
    /// Never empty.
    pub runners: Vec<&'a RunnerName>,
}

/// What happens at the login window after a restart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignIn {
    /// The machine signs this user in by itself.
    Automatic(String),
    /// Somebody has to do it, because the disk is encrypted and that rules the other out.
    RuledOutByFileVault,
    /// Somebody has to do it, because the other is not turned on.
    ByHand,
}

pub fn judge(facts: &Facts<'_>) -> Report {
    let mut report = Report::default();
    if facts.desktops.is_empty() {
        return report;
    }
    let runners: Vec<_> = facts.desktops.iter().flat_map(|d| &d.runners).collect();
    let about: Vec<_> = runners
        .iter()
        .map(|name| About::Runner((**name).clone()))
        .collect();
    let names: Vec<_> = runners.iter().map(|name| name.as_str()).collect();
    let mut unknown = |rule, why: &str| {
        report.unchecked.push(Unchecked {
            rules: vec![rule],
            about: about.clone(),
            why: why.to_owned(),
        });
    };
    match &facts.asks_for_password {
        Ok(Some(true)) => report.findings.push(Finding {
            rule: "GUI-8",
            about: about.clone(),
            what: "macOS asks for an administrator's password before a UI test may drive a Mac app."
                .to_owned(),
            why: format!(
                "Nobody is there to type it, so such tests fail on {}.",
                some_of(&names)
            ),
            next: format!(
                "To have it not ask any more, run `{STOP_ASKING}`. That holds for the whole Mac, and \
                 lets any program there start UI automation without an administrator agreeing."
            ),
            command: Some(STOP_ASKING.to_owned()),
            accept: None,
        }),
        Ok(_) => {}
        Err(why) => unknown("GUI-8", why),
    }
    match &facts.sign_in {
        Ok(sign_in) => {
            let notes = facts.desktops.iter().map(|desktop| after(sign_in, desktop));
            report.notes.extend(notes);
        }
        Err(why) => unknown("GUI-7", why),
    }
    report
}

/// What a restart means for the runners on one desktop. It is nothing wrong.
fn after(sign_in: &SignIn, desktop: &Desktop<'_>) -> Note {
    let Desktop { user, runners } = desktop;
    let names: Vec<_> = runners.iter().map(|name| name.as_str()).collect();
    let runners_ = some_of(&names);
    let by_hand = |because: &str| {
        format!(
            "After a restart, somebody has to sign in as `{user}` before {runners_} can take jobs. macOS \
             does not do that by itself, because {because}."
        )
    };
    let text = match sign_in {
        SignIn::Automatic(who) if who == user => format!(
            "After a restart, macOS signs `{user}` in by itself, and {runners_} can take jobs again."
        ),
        SignIn::Automatic(who) => by_hand(&format!("it signs `{who}` in instead")),
        SignIn::RuledOutByFileVault => by_hand("FileVault is on, which rules automatic login out"),
        SignIn::ByHand => by_hand("automatic login is off"),
    };
    Note {
        rule: "GUI-7",
        about: runners
            .iter()
            .map(|name| About::Runner((*name).clone()))
            .collect(),
        text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(name: &RunnerName) -> Facts<'_> {
        Facts {
            desktops: vec![Desktop {
                user: "tester".to_owned(),
                runners: vec![name],
            }],
            asks_for_password: Ok(Some(false)),
            sign_in: Ok(SignIn::ByHand),
        }
    }

    #[test]
    fn gui_8_a_mac_that_asks_for_a_password_is_a_finding_and_one_that_cannot_is_not() {
        let name = RunnerName::parse("mac").unwrap();
        for (asks, expected) in [(Some(true), 1), (Some(false), 0), (None, 0)] {
            let report = judge(&Facts {
                asks_for_password: Ok(asks),
                ..facts(&name)
            });
            assert_eq!(report.findings.len(), expected, "{asks:?}");
            assert_eq!(report.unchecked, []);
        }
        let unknown = judge(&Facts {
            asks_for_password: Err("Nobody knows.".to_owned()),
            ..facts(&name)
        });
        assert_eq!(unknown.unchecked[0].rules, ["GUI-8"]);
    }

    #[test]
    fn gui_7_what_a_restart_means_is_a_note_and_no_finding() {
        let name = RunnerName::parse("mac").unwrap();
        for (sign_in, says) in [
            (
                SignIn::Automatic("tester".to_owned()),
                "by itself, and `mac`",
            ),
            (
                SignIn::Automatic("nick".to_owned()),
                "it signs `nick` in instead",
            ),
            (SignIn::RuledOutByFileVault, "FileVault is on"),
            (SignIn::ByHand, "automatic login is off"),
        ] {
            let report = judge(&Facts {
                sign_in: Ok(sign_in),
                ..facts(&name)
            });
            assert_eq!((report.findings, report.unchecked), (vec![], vec![]));
            assert!(report.notes[0].text.contains(says), "{:?}", report.notes);
        }
    }

    #[test]
    fn gui_7_gui_8_without_a_runner_with_a_desktop_nothing_is_said() {
        let report = judge(&Facts {
            desktops: vec![],
            asks_for_password: Ok(Some(true)),
            sign_in: Err("Nobody knows.".to_owned()),
        });
        assert_eq!(report, Report::default());
    }
}
