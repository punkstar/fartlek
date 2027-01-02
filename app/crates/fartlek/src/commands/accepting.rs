//! `fartlek doctor accept` (CLI-58)

use std::path::Path;
use std::time::Duration;

use clap::Args;
use fartlek_api::daemon::v1::daemon_service_client::DaemonServiceClient;
use fartlek_api::daemon::v1::{AcceptFindingRequest, Acceptable, TakeBackAcceptanceRequest};
use fartlek_core::finding::acceptance::acceptable_rule;
use serde::Serialize;

use crate::accounts::{self, answer_within};
use crate::ask::DryRunArgs;
use crate::daemon::{self, Client};
use crate::failure::{Exit, Failure};
use crate::findings;
use crate::output::{Output, ResultArgs};

/// How long the daemon gets. It looks at the machine once more.
const PATIENCE: Duration = Duration::from_secs(30);

#[derive(Args)]
pub struct AcceptArgs {
    /// The rule that the warning names, such as ACC-44.
    rule: String,

    /// The account that it is about.
    account: String,

    /// Take it back, so that the warning needs somebody again.
    #[arg(long)]
    undo: bool,

    #[command(flatten)]
    dry_run: DryRunArgs,

    #[command(flatten)]
    result: ResultArgs,
}

/// What it prints. The fields are only ever added to (CLI-2).
#[derive(Serialize)]
struct Done<'a> {
    rule: &'a str,
    account: &'a str,
    /// Whether it is accepted now, or would be.
    accepted: bool,
    /// Whether that is not how it was.
    changed: bool,
    /// Whether nothing was changed, because that was asked for.
    dry_run: bool,
}

pub async fn run(output: &Output, socket: Option<&Path>, args: &AcceptArgs) -> Result<(), Failure> {
    let account = &*args.account;
    let what = match args.undo {
        false => format!("accept {} for the account `{account}`", args.rule),
        true => format!(
            "take back that {} was accepted for the account `{account}`",
            args.rule
        ),
    };
    // It is a rule like any other, only not one for this. So it is no mistake in the command line.
    let rule = acceptable_rule(&args.rule.to_ascii_uppercase()).map_err(|invalid| Failure {
        exit: Exit::CommandFailed,
        what: what.clone(),
        why: invalid.why,
        next: invalid.next,
    })?;
    let client = daemon::connect(output, socket).await?;
    let known = accounts::list(&client).await?;
    if !known.iter().any(|known| known.name == account) {
        let known = known.iter().map(|known| &*known.name);
        return Err(Failure::no_such(
            "account",
            account,
            known,
            "fartlek account ls",
        ));
    }

    let (changed, text) = match args.undo {
        true => {
            let changed = take_back(&client, &what, rule, account, args.dry_run.dry_run).await?;
            let text = match (changed, args.dry_run.dry_run) {
                (false, _) => format!(
                    "{rule} was not accepted for the account `{account}`. Nothing was changed."
                ),
                (true, true) => format!(
                    "This would take back that {rule} was accepted for the account `{account}`. \
                     Nothing was changed."
                ),
                (true, false) => format!(
                    "{rule} is not accepted for the account `{account}` any more. For as long as it \
                     is so, `fartlek doctor` says again that it needs attention."
                ),
            };
            (changed, text)
        }
        false => {
            let found = findings::list(&client).await?.unwrap_or_default();
            let accepted = found.accepted.iter().map(|accepted| &accepted.finding);
            let all = found.findings.iter().chain(accepted);
            let mut all = all.filter_map(|finding| Some((finding, finding.acceptable.as_ref()?)));
            let is_meant = |seen: &Acceptable| seen.rule == rule && seen.account == account;
            let Some((finding, seen)) = all.find(|(_, seen)| is_meant(seen)) else {
                if found
                    .findings
                    .iter()
                    .any(|finding| finding.is_about(rule, account))
                {
                    return Err(Failure {
                        exit: Exit::CommandFailed,
                        what,
                        why: "the daemon is an older one, which cannot accept anything".to_owned(),
                        next: "Run `sudo fartlek daemon install`, which installs this version."
                            .to_owned(),
                    });
                }
                return Err(Failure {
                    exit: Exit::NoSuchThing,
                    what,
                    why: "there is no such finding about that account now".to_owned(),
                    next: "Run `fartlek doctor` to see what there is.".to_owned(),
                });
            };
            let changed = accept(&client, &what, seen, args.dry_run.dry_run).await?;
            let text = match (changed, args.dry_run.dry_run) {
                (false, _) => format!(
                    "{rule} is accepted for the account `{account}` already. Nothing was changed."
                ),
                (true, true) => {
                    format!(
                        "This would accept {rule}: {} Nothing was changed.",
                        finding.what
                    )
                }
                (true, false) => format!(
                    "{rule} is accepted: {} It needs nobody, until there is more to it than that. To \
                     take that back, run `fartlek doctor accept {rule} {account} --undo`.",
                    finding.what
                ),
            };
            (changed, text)
        }
    };
    let done = Done {
        rule,
        account,
        accepted: !args.undo,
        changed,
        dry_run: args.dry_run.dry_run,
    };
    output.outcome(&args.result, &done, &text)
}

/// Accepts what was seen. Returns whether it was not accepted before.
pub async fn accept(
    client: &Client,
    what: &str,
    seen: &Acceptable,
    dry_run: bool,
) -> Result<bool, Failure> {
    let request = AcceptFindingRequest {
        acceptable: Some(seen.clone()),
        dry_run,
    };
    let mut service = DaemonServiceClient::new(client.channel.clone());
    let answer = answer_within(PATIENCE, what, service.accept_finding(request));
    Ok(answer.await?.changed)
}

/// Returns whether it was accepted before.
pub async fn take_back(
    client: &Client,
    what: &str,
    rule: &str,
    account: &str,
    dry_run: bool,
) -> Result<bool, Failure> {
    let request = TakeBackAcceptanceRequest {
        rule: rule.to_owned(),
        account: account.to_owned(),
        dry_run,
    };
    let mut service = DaemonServiceClient::new(client.channel.clone());
    let answer = answer_within(PATIENCE, what, service.take_back_acceptance(request));
    Ok(answer.await?.changed)
}
