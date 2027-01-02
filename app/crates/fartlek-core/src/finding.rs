//! What is wrong with a machine, as `fartlek doctor` tells it (CLI-53).
//!
//! The daemon gathers facts, and the functions here judge them. Each part of Fartlek has its own: the
//! ones about accounts are in [`accounts`], those about storage in [`storage`], those about runners in
//! [`runners`], what runners with a desktop need in [`desktops`], the one about Linux runners in [`linux`], and the one
//! about metrics in [`metrics`]. What a rule needs and nobody could find out is no reason
//! to say that all is well, so it is reported too, as [`Unchecked`].

use std::path::PathBuf;

use self::acceptance::{Acceptable, Accepted};
use crate::account::AccountName;
use crate::runner::RunnerName;

pub mod acceptance;
pub mod accounts;
pub mod desktops;
pub mod linux;
pub mod metrics;
pub mod runners;
pub mod storage;

/// The rules that only the daemon can check, in the order in which it does.
pub const BY_THE_DAEMON: [&str; 18] = [
    "ACC-28", "ACC-43", "ACC-44", "ACC-45", "ACC-46", "STO-30", "STO-31", "STO-32", "STO-33",
    "STO-34", "STO-35", "RUN-5", "RUN-46", "RUN-82", "GUI-7", "GUI-8", "LNX-45", "MET-5",
];

/// Something that needs a person's attention. Nothing about it is stored: it is there for as long as
/// the machine is like this.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    /// The rule that it comes from, such as `ACC-44`.
    pub rule: &'static str,
    /// What it is about, the most important first.
    pub about: Vec<About>,
    /// What is wrong, in one sentence.
    pub what: String,
    /// Why that matters. Whole sentences.
    pub why: String,
    /// What to do. Whole sentences, which name every command that is needed (CLI-10).
    pub next: String,
    /// The command alone, if it is one command and nothing has to be filled in.
    pub command: Option<String>,
    /// What somebody accepts who says that this is fine as it is. `None` if nobody can (ACC-48).
    pub accept: Option<Acceptable>,
}

/// One thing that a finding is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum About {
    Account(AccountName),
    Runner(RunnerName),
    /// A user of the operating system, by the system's name. It need not be an account's.
    User(String),
    /// The storage root, by its path.
    Storage(PathBuf),
    /// Another directory, by its path.
    Directory(PathBuf),
}

/// Something that could not be found out. Until it is, that there is no finding means nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unchecked {
    /// The rules that could not be checked.
    pub rules: Vec<&'static str>,
    /// What they could not be checked for. Empty if that is the whole machine.
    pub about: Vec<About>,
    /// One whole sentence.
    pub why: String,
}

/// Something that is good to know, and that nobody has to do anything about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    /// The rule that it comes from, such as `GUI-7`.
    pub rule: &'static str,
    /// What it is about, the most important first.
    pub about: Vec<About>,
    /// Whole sentences.
    pub text: String,
}

/// What came of looking at a machine, or at a part of it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub findings: Vec<Finding>,
    pub unchecked: Vec<Unchecked>,
    /// With nothing but these, all is well.
    pub notes: Vec<Note>,
    /// What would be a finding, and was accepted (ACC-49). With nothing but these, all is well too.
    pub accepted: Vec<Accepted>,
}

impl Report {
    /// Adds what came of looking at another part of the machine. What could not be found out about the
    /// same thing for the same reason is said once.
    pub fn add(&mut self, more: Self) {
        self.findings.extend(more.findings);
        self.notes.extend(more.notes);
        self.accepted.extend(more.accepted);
        for unchecked in more.unchecked {
            let mut known = self.unchecked.iter_mut();
            let same =
                known.find(|known| known.about == unchecked.about && known.why == unchecked.why);
            match same {
                Some(same) => same.rules.extend(unchecked.rules),
                None => self.unchecked.push(unchecked),
            }
        }
    }
}

/// Who may do what with a directory, as far as it could be found out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    /// The permission bits.
    Is(u32),
    /// There is no such directory.
    Absent,
    /// Why nobody knows, to complete "because …".
    Unknown(String),
}

/// A user's home.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Home {
    /// The system's name for the user.
    pub user: String,
    pub path: PathBuf,
    pub mode: Mode,
}
