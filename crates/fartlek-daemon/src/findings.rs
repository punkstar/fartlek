//! Looking for what needs a person's attention (CLI-53). The facts are gathered here, and
//! `fartlek_core::finding` judges them.
//!
//! Root does not look inside a runner's directory or an account's home for any of it (RUN-47). Whom
//! a runner's directory was given to is in the runner's record, and who has which id is known by the
//! system. Of an administrator's home, only the directory itself is looked at.

use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use fartlek_api::daemon::v1 as api;
use fartlek_api::daemon::v1::about::Kind;
use fartlek_core::finding::accounts::{Facts, UserFound, judge};
use fartlek_core::finding::storage::RULES;
use fartlek_core::finding::{About, Finding, Home, Mode, Report, Unchecked};
use fartlek_platform::Accounts;

use crate::accounts::rights;
use crate::hub::Hub;
use crate::storage::Checks;

/// How long the system gets to say what a directory is. One that is on another machine may never
/// answer.
const PATIENCE: Duration = Duration::from_secs(2);

/// Looks for findings.
pub struct Findings {
    storage: Checks,
    users: Arc<dyn Accounts>,
    hub: Hub,
}

impl Findings {
    pub fn new(users: Arc<dyn Accounts>, hub: Hub, storage: Checks) -> Self {
        Self {
            storage,
            users,
            hub,
        }
    }

    /// Everything that there is to say about the machine now.
    pub async fn look(&self) -> Report {
        let mut report = self.accounts().await;
        report.add(self.storage().await);
        report
    }

    /// STO-30 to STO-35, and what ACC-43 says about a storage volume.
    async fn storage(&self) -> Report {
        let mut report = Report::default();
        match self.storage.look().await {
            Ok(checks) => checks
                .into_iter()
                .for_each(|check| report.add(check.report)),
            Err(error) => {
                tracing::error!("{error}");
                report.unchecked.push(Unchecked {
                    rules: RULES.to_vec(),
                    about: vec![],
                    why: "The operating system did not say which kind of machine this is."
                        .to_owned(),
                });
            }
        }
        report
    }

    /// ACC-43 to ACC-46. The system is asked anew, and not what it said at the last look.
    async fn accounts(&self) -> Report {
        let administrators_homes = self.administrators_homes().await;
        let known = self.hub.accounts();
        let mut accounts = vec![];
        for known in &known {
            let account = &known.account;
            let found = match self.users.user(account.user.as_str()).await {
                Ok(Some(user)) => UserFound::Present {
                    uid: user.uid,
                    rights: rights(&user),
                },
                Ok(None) => UserFound::Missing,
                Err(error) => {
                    tracing::error!(account = %account.name, "{error}");
                    UserFound::Unknown
                }
            };
            accounts.push((account, found));
        }
        // Last, so that one that was repaired meanwhile is not taken for one that needs it.
        let runners = self.hub.runners();
        judge(&Facts {
            accounts,
            runners: runners.iter().map(|runner| &**runner).collect(),
            administrators_homes,
        })
    }

    async fn administrators_homes(&self) -> Option<Vec<Home>> {
        let administrators = self.users.administrators().await;
        let administrators = administrators
            .inspect_err(|error| tracing::error!("{error}"))
            .ok()?;
        let mut homes = vec![];
        for user in administrators {
            homes.push(Home {
                mode: mode(user.home.clone()).await,
                user: user.name,
                path: user.home,
            });
        }
        Some(homes)
    }
}

/// Who may do what with a directory.
async fn mode(dir: PathBuf) -> Mode {
    let look = tokio::task::spawn_blocking(move || match fs::symlink_metadata(dir) {
        Ok(found) if found.is_dir() => Mode::Is(found.permissions().mode() & 0o7777),
        // Root does not go where somebody else says.
        Ok(found) if found.is_symlink() => Mode::Unknown("it is a link".to_owned()),
        Ok(_) => Mode::Absent,
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            Mode::Absent
        }
        Err(error) => Mode::Unknown(format!("the operating system said: {error}")),
    });
    let looked = tokio::time::timeout(PATIENCE, look).await;
    let looked = looked.ok().and_then(Result::ok);
    looked.unwrap_or_else(|| Mode::Unknown("the operating system did not answer".to_owned()))
}

pub fn to_api(report: Report) -> api::ListFindingsResponse {
    let finding = |finding: Finding| api::Finding {
        rule: finding.rule.to_owned(),
        about: finding.about.into_iter().map(about).collect(),
        what: finding.what,
        why: finding.why,
        next: finding.next,
        command: finding.command.unwrap_or_default(),
    };
    let unchecked = |unchecked: Unchecked| api::Unchecked {
        rules: unchecked.rules.into_iter().map(str::to_owned).collect(),
        about: unchecked.about.into_iter().map(about).collect(),
        why: unchecked.why,
    };
    api::ListFindingsResponse {
        findings: report.findings.into_iter().map(finding).collect(),
        unchecked: report.unchecked.into_iter().map(unchecked).collect(),
    }
}

fn about(about: About) -> api::About {
    let kind = match about {
        About::Account(name) => Kind::Account(name.to_string()),
        About::Runner(name) => Kind::Runner(name.to_string()),
        About::User(name) => Kind::User(name),
        About::Storage(path) => Kind::StorageRoot(path.to_string_lossy().into_owned()),
    };
    api::About { kind: Some(kind) }
}

#[cfg(test)]
mod tests;
