//! What the daemon finds wrong with the machine, as commands show it.

use std::time::Duration;

use fartlek_api::daemon::v1::about::Kind;
use fartlek_api::daemon::v1::daemon_service_client::DaemonServiceClient;
use fartlek_api::daemon::v1::{About, ListFindingsRequest, ListFindingsResponse};
use serde::Serialize;
use tonic::{Code, Response};

use crate::accounts::answer_within;
use crate::daemon::Client;
use crate::failure::Failure;

/// How long the daemon gets to look at the machine. It waits for the system longer than for itself.
const PATIENCE: Duration = Duration::from_secs(30);

/// Everything that was found, and what could not be looked at. The fields are what `--json` prints,
/// so they are only ever added to (CLI-2).
#[derive(Default, Serialize)]
pub struct Findings {
    pub findings: Vec<Finding>,
    /// While there is one, that nothing was found means nothing.
    pub unchecked: Vec<Unchecked>,
}

#[derive(Serialize)]
pub struct Finding {
    /// The rule that it comes from, such as `ACC-44`.
    pub rule: String,
    pub about: Vec<Thing>,
    pub what: String,
    pub why: String,
    pub next: String,
    /// `null` if it takes several commands, or if something has to be chosen first.
    pub command: Option<String>,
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
    /// Whether it says that a runner waits for somebody, which `status` says for each runner itself.
    pub fn is_state_of_runner(&self) -> bool {
        self.rule == "RUN-5"
    }
}

impl Findings {
    /// A paragraph for each, which says what is wrong, why and what to do (CLI-10), and which rule it
    /// comes from (CLI-53). `status` has its own sentences for a runner that waits for somebody.
    pub fn paragraphs(&self) -> impl Iterator<Item = String> {
        let findings = self.findings.iter();
        let findings = findings.filter(|finding| !finding.is_state_of_runner());
        let findings = findings.map(|finding| {
            let Finding {
                rule,
                what,
                why,
                next,
                ..
            } = finding;
            format!("{rule}: {what} {why} {next}")
        });
        let unchecked = self.unchecked.iter().map(|unchecked| {
            let rules = unchecked.rules.join(", ");
            format!("{rules}: This could not be checked. {}", unchecked.why)
        });
        findings.chain(unchecked)
    }
}

/// Asks the daemon to look.
pub async fn list(client: &Client) -> Result<Findings, Failure> {
    let mut service =
        DaemonServiceClient::new(client.channel.clone()).max_decoding_message_size(usize::MAX);
    let call = async {
        match service.list_findings(ListFindingsRequest {}).await {
            // An older daemon looks for nothing (DMN-61).
            Err(status) if status.code() == Code::Unimplemented => {
                Ok(Response::new(ListFindingsResponse::default()))
            }
            answer => answer,
        }
    };
    let found = answer_within(PATIENCE, "look for what is wrong with this machine", call).await?;
    let things = |about: Vec<About>| about.into_iter().map(Thing::new).collect();
    let findings = found.findings.into_iter().map(|finding| Finding {
        rule: finding.rule,
        about: things(finding.about),
        what: finding.what,
        why: finding.why,
        next: finding.next,
        command: Some(finding.command).filter(|command| !command.is_empty()),
    });
    let unchecked = found.unchecked.into_iter().map(|unchecked| Unchecked {
        rules: unchecked.rules,
        about: things(unchecked.about),
        why: unchecked.why,
    });
    Ok(Findings {
        findings: findings.collect(),
        unchecked: unchecked.collect(),
    })
}
