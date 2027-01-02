//! Whether the storage root is somewhere where runners can work, also after a restart (STO-30 to STO-35).
//!
//! Each check is there whatever comes of it, so that whoever shows them can also show which ones are
//! fine. What nobody could find out is never one of those.

use super::{About, Finding, Report, Unchecked};
use crate::account::AccountName;
use crate::name::some_of;
use crate::package::MachineKind;
use crate::runner::RunnerName;
use crate::size::short_size;
use crate::storage::{Access, Ownership, StorageRoot, Unavailable, Volume, privacy};

/// Less than this is worth a finding (STO-34).
pub const LEAST_FREE: u64 = 20_000_000_000;

/// Every rule that something here is checked for.
pub const RULES: [&str; 7] = [
    "STO-30", "STO-31", "STO-32", "STO-33", "STO-34", "STO-35", "ACC-43",
];

/// Why nobody can find out anything about a storage root that is not there.
pub const NOT_THERE: &str = "The storage root is not there now.";

/// What somebody found out, or why nobody knows, in one whole sentence.
pub type Answer<T> = Result<T, String>;

/// What there is to know about the storage root.
#[derive(Clone, Debug)]
pub struct Facts<'a> {
    pub root: &'a StorageRoot,
    /// What the advice is for.
    pub machine: MachineKind,
    pub available: Result<(), Unavailable>,
    pub volume: Answer<Volume>,
    /// Whether its volume is mounted after a restart before anybody signs in.
    pub mounts_by_itself: Answer<bool>,
    /// Whether a person has to unlock its volume after a restart.
    pub needs_unlocking: Answer<bool>,
    /// In bytes.
    pub free: Answer<u64>,
    /// Whether the daemon can read and write there.
    pub daemon: Answer<Access>,
    /// The same for each account that has runners there.
    pub accounts: Vec<AccountAccess<'a>>,
}

/// Whether an account can read and write what is its own.
#[derive(Clone, Debug)]
pub struct AccountAccess<'a> {
    pub account: &'a AccountName,
    /// Its runners. Never empty.
    pub runners: Vec<&'a RunnerName>,
    pub access: Answer<Access>,
}

/// One check, and what came of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    /// The rule that asks for it, such as `STO-31`.
    pub rule: &'static str,
    /// What it looks at, in a few words.
    pub title: &'static str,
    /// What came of it, in a few words.
    pub answer: String,
    pub report: Report,
}

/// How a check ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Passed,
    Failed,
    /// Nobody knows, at least of a part of it.
    NotChecked,
}

impl Check {
    pub fn outcome(&self) -> Outcome {
        let Report {
            findings,
            unchecked,
            notes: _,
            accepted: _,
        } = &self.report;
        match (findings.is_empty(), unchecked.is_empty()) {
            (false, _) => Outcome::Failed,
            (true, false) => Outcome::NotChecked,
            (true, true) => Outcome::Passed,
        }
    }
}

/// Makes all the checks, in the order of the rules.
pub fn judge(facts: &Facts<'_>) -> Vec<Check> {
    vec![
        facts.is_there(),
        facts.keeps_ownership(),
        facts.mounts_by_itself(),
        facts.can_be_used(),
        facts.has_space(),
        facts.unlocks_by_itself(),
    ]
}

/// All that the checks found. What several of them could not find out for the same reason is said once.
pub fn report(checks: Vec<Check>) -> Report {
    let mut all = Report::default();
    for check in checks {
        all.add(check.report);
    }
    all
}

/// The beginning of a finding, which is about the storage root.
struct Wrong {
    what: String,
    why: String,
    next: String,
}

const NOBODY_THERE: &str = "Until then its runners are blocked, so a restart while nobody is there \
                            stops all jobs.";

impl<'a> Facts<'a> {
    /// All there is to know about one that is not there.
    pub fn unavailable(root: &'a StorageRoot, machine: MachineKind, why: Unavailable) -> Self {
        fn nothing<T>() -> Answer<T> {
            Err(NOT_THERE.to_owned())
        }
        Self {
            root,
            machine,
            available: Err(why),
            volume: nothing(),
            mounts_by_itself: nothing(),
            needs_unlocking: nothing(),
            free: nothing(),
            daemon: nothing(),
            accounts: vec![],
        }
    }
}

impl Facts<'_> {
    fn about(&self) -> Vec<About> {
        vec![About::Storage(self.root.path().to_owned())]
    }

    fn finding(&self, rule: &'static str, wrong: Wrong) -> Finding {
        let Wrong { what, why, next } = wrong;
        Finding {
            rule,
            about: self.about(),
            what,
            why,
            next,
            command: None,
            accept: None,
        }
    }

    /// The volume, in a sentence.
    fn volume(&self) -> String {
        match &self.volume {
            Ok(volume) => format!("The volume with the storage root, {:?},", volume.mounted_at),
            Err(_) => format!("The volume with the storage root {:?}", self.root.path()),
        }
    }

    /// A check with one question. `judge` makes a few words of the answer, and says what is wrong if
    /// something is. If the storage root is not there, or if nobody knows, that is no answer.
    fn check<T>(
        &self,
        rules: &[&'static str],
        title: &'static str,
        answer: &Answer<T>,
        judge: impl FnOnce(&T) -> (String, Option<Wrong>),
    ) -> Check {
        let rule = rules[0];
        let mut report = Report::default();
        let answer = match answer.as_ref().map(judge) {
            Ok((words, wrong)) => {
                let wrong = wrong.map(|wrong| self.finding(rule, wrong));
                report.findings.extend(wrong);
                words
            }
            Err(why) => {
                report.unchecked.push(Unchecked {
                    rules: rules.to_vec(),
                    about: self.about(),
                    why: why.clone(),
                });
                NOT_CHECKED.to_owned()
            }
        };
        Check {
            rule,
            title,
            answer,
            report,
        }
    }

    /// STO-30.
    fn is_there(&self) -> Check {
        let rule = "STO-30";
        let wrong = self.available.clone().err().map(|unavailable| {
            let Unavailable { why, next } = unavailable;
            self.finding(
                rule,
                Wrong {
                    what: sentence(&why),
                    why: "Everything that runners have is there, so none can run.".to_owned(),
                    next,
                },
            )
        });
        Check {
            rule,
            title: "Is there",
            answer: yes_or_no(wrong.is_none()),
            report: Report {
                findings: wrong.into_iter().collect(),
                unchecked: vec![],
                ..Report::default()
            },
        }
    }

    /// STO-31, and what ACC-43 says about a storage volume.
    fn keeps_ownership(&self) -> Check {
        let rules = ["STO-31", "ACC-43"];
        self.check(&rules, "Keeps ownership", &self.volume, |volume| {
            let ownership = volume.ownership();
            let (how, next) = match ownership {
                Ownership::Kept => return (yes_or_no(true), None),
                Ownership::Ignored => (
                    "is mounted so that the system pays no attention to whose a file is".to_owned(),
                    format!(
                        "{} Until it is done, run only jobs that may see each other's files.",
                        volume.turn_ownership_on(self.machine)
                    ),
                ),
                Ownership::NoneOnThisFilesystem => (
                    format!(
                        "has the filesystem {}, which does not keep whose a file is",
                        volume.filesystem
                    ),
                    "Fartlek cannot move runners to another volume yet. So remove them, and the \
                     accounts that Fartlek made, choose a directory on another volume with \
                     `fartlek storage init <path>`, and add everything again."
                        .to_owned(),
                ),
            };
            let wrong = Wrong {
                what: format!("{} {how}.", self.volume()),
                why:
                    "Every account can read and change the files of every other, so nothing keeps \
                      the jobs of one apart from those of another."
                        .to_owned(),
                next,
            };
            (yes_or_no(false), Some(wrong))
        })
    }

    /// STO-32.
    fn mounts_by_itself(&self) -> Check {
        let title = "Mounts before anyone signs in";
        self.check(&["STO-32"], title, &self.mounts_by_itself, |mounts| {
            let wrong = (!mounts).then(|| Wrong {
                what: format!(
                    "{} is not mounted after a restart until somebody signs in.",
                    self.volume()
                ),
                why: NOBODY_THERE.to_owned(),
                next: format!(
                    "{} Until then, sign in after each restart, and the runners start by \
                     themselves.",
                    mount_without_signing_in(self.machine)
                ),
            });
            (yes_or_no(*mounts), wrong)
        })
    }

    /// STO-33.
    fn can_be_used(&self) -> Check {
        let title = "Can be read and written";
        let mut check = self.check(&["STO-33"], title, &self.daemon, |access| {
            let who = "The daemon";
            let so = "It can neither add runners nor look after the ones there are.";
            (
                yes_or_no(*access == Access::Works),
                refused(who, so, access),
            )
        });
        for AccountAccess {
            account,
            runners,
            access,
        } in &self.accounts
        {
            let mut about = vec![About::Account((*account).clone())];
            about.extend(runners.iter().map(|name| About::Runner((*name).clone())));
            match access {
                Ok(access) => {
                    let names: Vec<_> = runners.iter().map(|name| name.as_str()).collect();
                    let who = format!("The account `{account}`");
                    let so = format!("Jobs of {} cannot work.", some_of(&names));
                    let wrong = refused(&who, &so, access);
                    check.report.findings.extend(wrong.map(|wrong| Finding {
                        about,
                        ..self.finding(check.rule, wrong)
                    }));
                }
                Err(why) => check.report.unchecked.push(Unchecked {
                    rules: vec![check.rule],
                    about,
                    why: format!(
                        "Nobody knows whether the account `{account}` can read and write in the \
                         storage root. {why}"
                    ),
                }),
            }
        }
        check.answer = match check.outcome() {
            Outcome::Passed => yes_or_no(true),
            Outcome::Failed => yes_or_no(false),
            Outcome::NotChecked => NOT_CHECKED.to_owned(),
        };
        check
    }

    /// STO-34.
    fn has_space(&self) -> Check {
        self.check(&["STO-34"], "Free space", &self.free, |free| {
            let size = short_size(*free);
            let wrong = (*free < LEAST_FREE).then(|| Wrong {
                what: format!("{} has only {size} free.", self.volume()),
                why: format!(
                    "Jobs fail when it is full. Below {} there is little room for one that needs \
                     much.",
                    short_size(LEAST_FREE)
                ),
                next: "Delete what is not needed on that volume. A runner that is not needed any \
                       more goes with `fartlek rm <name>`, together with all that its jobs left."
                    .to_owned(),
            });
            (size, wrong)
        })
    }

    /// STO-35.
    fn unlocks_by_itself(&self) -> Check {
        let title = "Unlocks without a person";
        self.check(&["STO-35"], title, &self.needs_unlocking, |needs| {
            let wrong = needs.then(|| Wrong {
                what: format!(
                    "{} is encrypted, and a person has to unlock it after a restart.",
                    self.volume()
                ),
                why: NOBODY_THERE.to_owned(),
                next: format!(
                    "Unlock it after each restart, and the runners start by themselves. {}",
                    self.unlock_without_a_person()
                ),
            });
            (yes_or_no(!needs), wrong)
        })
    }

    /// Nobody knows a way for a disk that is not the Mac's own (spike S-2, question 8).
    fn unlock_without_a_person(&self) -> &'static str {
        let is_own = |volume: &Volume| {
            let at = &volume.mounted_at;
            is_mac(self.machine) && (at.parent().is_none() || at.starts_with("/System/Volumes"))
        };
        if self.volume.as_ref().is_ok_and(is_own) {
            "To restart this Mac without that, run `sudo fdesetup authrestart`. It asks for a \
             password, and the disk is unlocked by itself this once."
        } else {
            "A volume that is not encrypted needs nobody, and there can be one beside this on the \
             same disk. Once there are no runners and no accounts that Fartlek made, choose a \
             directory there with `fartlek storage init <path>`."
        }
    }
}

fn is_mac(machine: MachineKind) -> bool {
    matches!(machine, MachineKind::MacArm64 | MachineKind::MacX64)
}

/// What has a volume mounted before anybody signs in. On a Mac, spike S-2 did it like this.
fn mount_without_signing_in(machine: MachineKind) -> &'static str {
    if is_mac(machine) {
        "Run `sudo defaults write /Library/Preferences/SystemConfiguration/autodiskmount \
         AutomountDisksWithoutUserLogin -bool true`. From the next restart on, this Mac then mounts \
         every external disk before anybody signs in."
    } else {
        "Have the system mount it when it starts, with a line in `/etc/fstab`."
    }
}

const NOT_CHECKED: &str = "not checked";

/// Makes a sentence of what completes "because …".
fn sentence(why: &str) -> String {
    let mut rest = why.chars();
    let first = rest.next().into_iter().flat_map(char::to_uppercase);
    first.chain(rest).chain(['.']).collect()
}

fn yes_or_no(yes: bool) -> String {
    (if yes { "yes" } else { "no" }).to_owned()
}

/// What is wrong when `who` cannot read and write, and `so` is what comes of that.
fn refused(who: &str, so: &str, access: &Access) -> Option<Wrong> {
    let (how, next) = match access {
        Access::Works => return None,
        Access::RefusedByPrivacy => (
            "The operating system's privacy protection refuses it, whatever the files themselves \
             allow."
                .to_owned(),
            privacy::allow(),
        ),
        Access::Refused(said) => (
            format!("The operating system said: {}.", said.trim_end_matches('.')),
            "Make sure that the volume is not mounted read-only and has no damage.".to_owned(),
        ),
    };
    Some(Wrong {
        what: format!("{who} cannot read and write in the storage root."),
        why: format!("{how} {so}"),
        next,
    })
}

#[cfg(test)]
mod tests;
