//! What a person can say is fine as it is (ACC-48 to ACC-51).

use std::collections::BTreeSet;
use std::time::SystemTime;

use super::{Finding, Report};
use crate::account::AccountName;
use crate::name::some_of;
use crate::operation::RequestedBy;
use crate::{Invalid, duration_in_words};

/// The rules whose findings can be accepted (ACC-48). What they find works, and can be what somebody wants.
pub const ACCEPTABLE: [&str; 2] = ["ACC-28", "ACC-44"];

/// What somebody accepts who accepts a finding: what they saw, and no more (ACC-50).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Acceptable {
    /// One of [`ACCEPTABLE`].
    rule: &'static str,
    account: AccountName,
    /// The targets that share the account, or its home. GitHub does not tell capital letters apart, so targets
    /// are in small ones.
    covers: BTreeSet<String>,
}

impl Acceptable {
    /// What a finding that is made here can be accepted as.
    pub(super) fn new(
        rule: &'static str,
        account: &AccountName,
        covers: impl IntoIterator<Item = String>,
    ) -> Self {
        Self {
            rule,
            account: account.clone(),
            covers: covers.into_iter().collect(),
        }
    }

    pub fn parse(
        rule: &str,
        account: &str,
        covers: impl IntoIterator<Item = String>,
    ) -> Result<Self, Invalid> {
        Ok(Self {
            rule: acceptable_rule(rule)?,
            account: AccountName::parse(account)?,
            covers: covers.into_iter().collect(),
        })
    }

    pub fn rule(&self) -> &'static str {
        self.rule
    }

    pub fn account(&self) -> &AccountName {
        &self.account
    }

    pub fn covers(&self) -> &BTreeSet<String> {
        &self.covers
    }

    /// Whether they are about the same account for the same reason, whatever they cover.
    pub fn is_like(&self, other: &Self) -> bool {
        self.rule == other.rule && self.account == other.account
    }

    /// Whether who accepted this has accepted the other one too (ACC-50).
    pub fn includes(&self, other: &Self) -> bool {
        self.is_like(other) && self.covers.is_superset(&other.covers)
    }

    /// The command that accepts it (CLI-58).
    pub fn command(&self) -> String {
        format!("fartlek doctor accept {} {}", self.rule, self.account)
    }

    /// What a finding says about it at the end.
    pub(super) fn sentence(&self) -> String {
        format!(
            "If it is fine as it is, run `{}`, and this needs nobody any more.",
            self.command()
        )
    }
}

/// Finds out whether what a rule finds can be accepted (ACC-48).
pub fn acceptable_rule(rule: &str) -> Result<&'static str, Invalid> {
    let known = ACCEPTABLE.into_iter().find(|known| *known == rule);
    known.ok_or_else(|| Invalid {
        field: "rule",
        why: format!("what the rule {rule:?} finds cannot be accepted"),
        next: format!(
            "Only {} can be. `fartlek doctor` says what to do about anything else.",
            some_of(&ACCEPTABLE)
        ),
    })
}

/// That somebody accepted something.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Acceptance {
    pub of: Acceptable,
    pub by: RequestedBy,
    pub at: SystemTime,
}

/// A finding that needs nobody, because somebody accepted it (ACC-49).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Accepted {
    /// What to do is now how to take that back.
    pub finding: Finding,
    pub by: RequestedBy,
    pub at: SystemTime,
}

/// Who accepted something, and how long ago, in a sentence. Without `at`, nobody knows when.
pub fn accepted_by(name: &str, at: Option<SystemTime>, now: SystemTime) -> String {
    // A clock that was set back is no reason to say nothing.
    let ago = at.map(|at| now.duration_since(at).unwrap_or_default());
    let ago = ago.map(|ago| format!(" {} ago", duration_in_words(ago)));
    format!("`{name}` accepted this{}.", ago.unwrap_or_default())
}

impl Report {
    /// Sets aside the findings that were accepted.
    pub fn set_aside(&mut self, accepted: &[Acceptance]) {
        for finding in std::mem::take(&mut self.findings) {
            let by = finding.accept.as_ref().and_then(|now| {
                let mut accepted = accepted.iter();
                accepted.find(|accepted| accepted.of.includes(now))
            });
            match (by, &finding.accept) {
                (Some(Acceptance { by, at, .. }), Some(now)) => {
                    let undo = format!("{} --undo", now.command());
                    self.accepted.push(Accepted {
                        finding: Finding {
                            next: format!("To take that back, run `{undo}`."),
                            command: Some(undo),
                            ..finding
                        },
                        by: by.clone(),
                        at: *at,
                    });
                }
                _ => self.findings.push(finding),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shared(targets: &[&str]) -> Acceptable {
        let targets = targets.iter().map(|target| (*target).to_owned());
        Acceptable::parse("ACC-44", "ci", targets).unwrap()
    }

    #[test]
    fn acc_48_only_a_choice_can_be_accepted() {
        for rule in crate::finding::BY_THE_DAEMON {
            let is_choice = ["ACC-28", "ACC-44"].contains(&rule);
            assert_eq!(acceptable_rule(rule).is_ok(), is_choice, "{rule}");
        }
        let no = acceptable_rule("STO-34").unwrap_err();
        assert!(no.next.contains("`ACC-28` and `ACC-44`"), "{no:?}");
    }

    #[test]
    fn acc_50_accepting_covers_what_was_seen_and_less() {
        let seen = shared(&["acme/api", "acme/web", "acme"]);
        assert!(seen.includes(&seen));
        assert!(seen.includes(&shared(&["acme/api", "acme"])));
        assert!(!seen.includes(&shared(&["acme/api", "acme/other"])));
        let other = Acceptable::parse("ACC-44", "other", ["acme".to_owned()]).unwrap();
        let home = Acceptable::parse("ACC-28", "ci", ["acme".to_owned()]).unwrap();
        assert!(!seen.includes(&other) && !seen.includes(&home));
    }

    #[test]
    fn acc_49_what_was_accepted_is_set_aside_and_says_how_to_take_it_back() {
        let finding = |accept: Option<Acceptable>| Finding {
            rule: "ACC-44",
            about: vec![],
            what: "It is shared.".to_owned(),
            why: "So it is.".to_owned(),
            next: "Do something.".to_owned(),
            command: None,
            accept,
        };
        let accepted = Acceptance {
            of: shared(&["acme/api", "acme/web"]),
            by: RequestedBy {
                uid: 501,
                name: "nick".to_owned(),
            },
            at: SystemTime::UNIX_EPOCH,
        };
        let more = finding(Some(shared(&["acme/api", "acme/new"])));
        let mut report = Report {
            findings: vec![
                finding(None),
                finding(Some(shared(&["acme/api", "acme/web"]))),
                more.clone(),
            ],
            ..Report::default()
        };
        report.set_aside(&[accepted]);
        assert_eq!(report.findings, [finding(None), more]);
        let [aside] = &report.accepted[..] else {
            panic!("{report:?}");
        };
        let undo = "fartlek doctor accept ACC-44 ci --undo";
        assert_eq!(aside.finding.command.as_deref(), Some(undo));
        assert!(aside.finding.next.contains(undo));
        assert_eq!(aside.by.name, "nick");
    }
}
