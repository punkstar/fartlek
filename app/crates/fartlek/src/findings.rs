//! What is wrong with the machine, as commands show it.

use std::time::{Duration, SystemTime};

use fartlek_api::daemon::v1::about::Kind;
use fartlek_api::daemon::v1::daemon_service_client::DaemonServiceClient;
use fartlek_api::daemon::v1::{self as api, About, Acceptable, ListFindingsRequest};
use fartlek_core::finding::acceptance::accepted_by;
use serde::Serialize;
use tonic::{Code, Response};

use crate::accounts::answer_within;
use crate::daemon::Client;
use crate::failure::Failure;
use crate::output::Output;

/// How long the daemon gets to look at the machine. It waits for the system longer than for itself.
const PATIENCE: Duration = Duration::from_secs(30);

/// Everything that was found, and what could not be looked at. The fields are what `--json` prints,
/// so they are only ever added to (CLI-2).
#[derive(Default, Serialize)]
pub struct Findings {
    pub findings: Vec<Finding>,
    /// While there is one, that nothing was found means nothing.
    pub unchecked: Vec<Unchecked>,
    /// What is good to know. With nothing but these, all is well.
    pub notes: Vec<Note>,
    /// What somebody accepted (ACC-49). With nothing but these, all is well too.
    pub accepted: Vec<Accepted>,
}

#[derive(Serialize)]
pub struct Finding {
    /// The rule that it comes from, such as `ACC-44`.
    pub rule: String,
    /// Empty if it is the whole machine, or who is signed in to GitHub.
    pub about: Vec<Thing>,
    pub what: String,
    pub why: String,
    pub next: String,
    /// `null` if it takes several commands, or if something has to be chosen first.
    pub command: Option<String>,
    /// What the daemon wants to hear from somebody who accepts it. `None` if nobody can.
    #[serde(skip)]
    pub acceptable: Option<Acceptable>,
}

/// A finding that needs nobody. Its `next` and `command` say how to take that back.
#[derive(Serialize)]
pub struct Accepted {
    #[serde(flatten)]
    pub finding: Finding,
    /// The name of the user who did.
    pub accepted_by: String,
    /// `null` if nobody knows.
    pub accepted_at: Option<String>,
    #[serde(skip)]
    pub at: Option<SystemTime>,
}

#[derive(Serialize)]
pub struct Note {
    pub rule: String,
    pub about: Vec<Thing>,
    pub text: String,
}

#[derive(Serialize)]
pub struct Unchecked {
    pub rules: Vec<String>,
    /// Empty if it is the whole machine.
    pub about: Vec<Thing>,
    pub why: String,
}

#[derive(Serialize)]
pub struct Thing {
    /// `account`, `runner`, `user`, `storage-root`, `directory`, or `unknown` if only a newer Fartlek
    /// knows.
    pub kind: &'static str,
    /// `null` if the kind is unknown.
    pub name: Option<String>,
}

impl Thing {
    fn new(about: About) -> Self {
        let (kind, name) = match about.kind {
            Some(Kind::Account(name)) => ("account", Some(name)),
            Some(Kind::Runner(name)) => ("runner", Some(name)),
            Some(Kind::User(name)) => ("user", Some(name)),
            Some(Kind::StorageRoot(path)) => ("storage-root", Some(path)),
            Some(Kind::Directory(path)) => ("directory", Some(path)),
            None => ("unknown", None),
        };
        Self { kind, name }
    }
}

impl Finding {
    /// One that only a client can make, about the machine as a whole. All but `rule` are whole
    /// sentences.
    pub fn new(rule: &str, what: &str, why: &str, next: &str, command: Option<String>) -> Self {
        Self {
            rule: rule.to_owned(),
            about: vec![],
            what: what.to_owned(),
            why: why.to_owned(),
            next: next.to_owned(),
            command,
            acceptable: None,
        }
    }

    fn of_api(finding: api::Finding) -> Self {
        Self {
            rule: finding.rule,
            about: things(finding.about),
            what: finding.what,
            why: finding.why,
            next: finding.next,
            command: Some(finding.command).filter(|command| !command.is_empty()),
            acceptable: finding.acceptable,
        }
    }

    fn sentences(&self) -> String {
        format!("{} {} {}", self.what, self.why, self.next)
    }

    /// Whether it comes from this rule and is first of all about this account.
    pub fn is_about(&self, rule: &str, account: &str) -> bool {
        let first = self.about.first();
        let name = first.filter(|thing| thing.kind == "account");
        self.rule == rule && name.and_then(|thing| thing.name.as_deref()) == Some(account)
    }

    /// Whether it says that a runner waits for somebody, which `status` says for each runner itself.
    pub fn is_state_of_runner(&self) -> bool {
        self.rule == "RUN-5"
    }
}

impl Accepted {
    fn of_api(accepted: api::AcceptedFinding) -> Self {
        Self {
            finding: Finding::of_api(accepted.finding.unwrap_or_default()),
            accepted_by: accepted.accepted_by.unwrap_or_default().name,
            accepted_at: accepted.accepted_at.map(|time| time.to_string()),
            at: accepted
                .accepted_at
                .and_then(|time| SystemTime::try_from(time).ok()),
        }
    }

    /// Who accepted it, and how long ago, in a sentence.
    pub fn by_whom(&self, now: SystemTime) -> String {
        accepted_by(&self.accepted_by, self.at, now)
    }
}

fn things(about: Vec<About>) -> Vec<Thing> {
    about.into_iter().map(Thing::new).collect()
}

impl Findings {
    pub fn add(&mut self, more: Self) {
        self.findings.extend(more.findings);
        self.unchecked.extend(more.unchecked);
        self.notes.extend(more.notes);
        self.accepted.extend(more.accepted);
    }

    /// Whether all is well. What could not be checked is not known to be.
    pub fn are_none(&self) -> bool {
        self.findings.is_empty() && self.unchecked.is_empty()
    }

    /// How many there are, to go inside a sentence. `None` if there are none.
    pub fn in_short(&self) -> Option<String> {
        in_short(self.findings.len(), self.unchecked.len())
    }

    /// The same without the runners that wait for somebody.
    pub fn in_short_without_runners(&self) -> Option<String> {
        let findings = self.findings.iter();
        let others = findings.filter(|finding| !finding.is_state_of_runner());
        in_short(others.count(), self.unchecked.len())
    }

    /// A paragraph for each, which says what is wrong, why and what to do (CLI-10), and which rule it
    /// comes from (CLI-53).
    pub fn paragraphs(&self) -> impl Iterator<Item = String> {
        let findings = self.findings.iter();
        let findings = findings.map(|finding| format!("{}: {}", finding.rule, finding.sentences()));
        let unchecked = self.unchecked.iter().map(|unchecked| {
            let rules = unchecked.rules.join(", ");
            format!("{rules}: This could not be checked. {}", unchecked.why)
        });
        findings.chain(unchecked)
    }
}

/// Warns of what stands in the way of UI tests on this machine (GUI-8). `add --gui` does that once it is
/// done, when the daemon knows that there is a runner that needs it.
pub async fn warn_of_ui_tests(output: &Output, client: &Client) -> Result<(), Failure> {
    let found = list(client).await?;
    let found = found.into_iter().flat_map(|found| found.findings);
    for finding in found.filter(|finding| finding.rule == "GUI-8") {
        output.warn(&finding.sentences());
    }
    Ok(())
}

fn in_short(findings: usize, unchecked: usize) -> Option<String> {
    let found = match findings {
        0 => None,
        1 => Some("1 thing needs attention".to_owned()),
        count => Some(format!("{count} things need attention")),
    };
    match (found, unchecked) {
        (found, 0) => found,
        (Some(found), count) => Some(format!("{found}, and {count} could not be checked")),
        (None, 1) => Some("1 thing could not be checked".to_owned()),
        (None, count) => Some(format!("{count} things could not be checked")),
    }
}

/// Asks the daemon to look. `None` if it is an older one, which cannot (DMN-61).
pub async fn list(client: &Client) -> Result<Option<Findings>, Failure> {
    let mut service =
        DaemonServiceClient::new(client.channel.clone()).max_decoding_message_size(usize::MAX);
    let call = async {
        match service.list_findings(ListFindingsRequest {}).await {
            Err(status) if status.code() == Code::Unimplemented => Ok(Response::new(None)),
            answer => answer.map(|answer| Response::new(Some(answer.into_inner()))),
        }
    };
    let found = answer_within(PATIENCE, "look for what is wrong with this machine", call).await?;
    let Some(found) = found else {
        return Ok(None);
    };
    let findings = found.findings.into_iter().map(Finding::of_api);
    let accepted = found.accepted.into_iter().map(Accepted::of_api);
    let unchecked = found.unchecked.into_iter().map(|unchecked| Unchecked {
        rules: unchecked.rules,
        about: things(unchecked.about),
        why: unchecked.why,
    });
    let notes = found.notes.into_iter().map(|note| Note {
        rule: note.rule,
        about: things(note.about),
        text: note.text,
    });
    Ok(Some(Findings {
        accepted: accepted.collect(),
        notes: notes.collect(),
        findings: findings.collect(),
        unchecked: unchecked.collect(),
    }))
}
