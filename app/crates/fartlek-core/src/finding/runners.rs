//! What is wrong with runners: one that waits for a person (RUN-5), one whose output means nothing to
//! Fartlek (RUN-82), and a directory that belongs to no runner (RUN-46).

use std::ffi::OsString;
use std::path::Path;
use std::time::{Duration, SystemTime};

use super::storage::Answer;
use super::{About, Finding, Report, Unchecked};
use crate::name::quoted;
use crate::runner::{Blocked, Output, Runner, State};
use crate::storage::StorageRoot;

/// How long a runner that was started gets until something of its output is recognised. It first
/// prints who it is, and connects to GitHub (RUN-82).
pub const SETTLES_WITHIN: Duration = Duration::from_secs(2 * 60);

/// How long the removal of a runner may take. One that takes longer has failed, and is finished by
/// running it again (RUN-66).
pub const REMOVED_WITHIN: Duration = Duration::from_secs(10 * 60);

/// What there is to know about runners.
#[derive(Clone, Debug)]
pub struct Facts<'a> {
    pub runners: Vec<&'a Runner>,
    pub now: SystemTime,
    pub root: &'a StorageRoot,
    /// The names of the directories among the runners' own that belong to none.
    pub strangers: Answer<Vec<OsString>>,
}

/// Judges all of it. What each runner has comes first.
pub fn judge(facts: &Facts<'_>) -> Report {
    let mut report = Report::default();
    for runner in &facts.runners {
        let for_so_long = facts.now.duration_since(runner.since()).unwrap_or_default();
        let found = waits_for_somebody(runner, for_so_long);
        report
            .findings
            .extend(found.or_else(|| says_nothing_known(runner, for_so_long)));
    }
    match &facts.strangers {
        Ok(names) => {
            let mut names: Vec<_> = names.iter().collect();
            names.sort();
            let strangers = names
                .iter()
                .map(|name| stranger(&facts.root.runners().join(name)));
            report.findings.extend(strangers);
        }
        Err(why) => report.unchecked.push(Unchecked {
            rules: vec!["RUN-46"],
            about: vec![About::Storage(facts.root.path().to_owned())],
            why: why.clone(),
        }),
    }
    report
}

/// RUN-5: a runner that goes no further by itself. One that only waits for the storage root is not
/// worth a finding of its own, because the storage root is one already (STO-30).
fn waits_for_somebody(runner: &Runner, for_so_long: Duration) -> Option<Finding> {
    let name = runner.name();
    let state = runner.state();
    let (what, why) = match state {
        State::Failed { why, .. } => (
            format!("The runner `{name}` has failed, because {why}."),
            "It takes no jobs until somebody does something about that.",
        ),
        State::Blocked(Blocked::StorageUnavailable) => return None,
        State::Blocked(blocked) => (
            format!(
                "The runner `{name}` is blocked, because {}.",
                runner.why().unwrap_or(blocked.why())
            ),
            "It takes no jobs until that has changed.",
        ),
        State::Removing if for_so_long >= REMOVED_WITHIN => (
            format!("The runner `{name}` was being removed, and that did not come to its end."),
            "What is left of it is of no use, and its name cannot be used again.",
        ),
        _ => return None,
    };
    let way_out = state.way_out(name);
    Some(Finding {
        rule: match state {
            State::Removing => "RUN-66",
            _ => "RUN-5",
        },
        about: vec![About::Runner(name.clone())],
        what,
        why: why.to_owned(),
        next: way_out.advice,
        command: Some(way_out.command),
        accept: None,
    })
}

/// RUN-82.
fn says_nothing_known(runner: &Runner, for_so_long: Duration) -> Option<Finding> {
    let strange =
        runner.is_live() && runner.output == Output::Unrecognised && for_so_long >= SETTLES_WITHIN;
    let name = runner.name();
    let logs = format!("fartlek logs {name}");
    strange.then(|| Finding {
        rule: "RUN-82",
        about: vec![About::Runner(name.clone())],
        what: format!(
            "The runner `{name}` prints things, and nothing of it is what Fartlek knows from \
             GitHub's runner."
        ),
        why: "So nobody can tell whether it is ready or runs a job, and its jobs are not in the \
              history. It may work all the same."
            .to_owned(),
        next: format!(
            "Look at what it prints with `{logs}`. If it cannot reach GitHub, it says so there. If \
             it runs jobs, GitHub has changed what its runner prints, and a newer Fartlek may know \
             that."
        ),
        command: Some(logs),
        accept: None,
    })
}

/// RUN-46.
fn stranger(path: &Path) -> Finding {
    // A name that is no text cannot be typed as it is shown.
    let delete = path.to_str().map(|path| {
        let delete = format!("sudo rm -r {}", quoted(path));
        format!("If nobody needs it, delete it with `{delete}`.")
    });
    let delete = delete.unwrap_or_else(|| "If nobody needs it, delete it as root.".to_owned());
    Finding {
        rule: "RUN-46",
        about: vec![About::Directory(path.to_owned())],
        what: format!("The directory {path:?} is among those of the runners, and belongs to none."),
        why:
            "It takes up space, and no runner can have its name. Fartlek never deletes it, because \
              there may be somebody's work in it."
                .to_owned(),
        next: format!("Look at what is in it, and move what you want to keep. {delete}"),
        // Somebody has to look first.
        command: None,
        accept: None,
    }
}

#[cfg(test)]
mod tests;
