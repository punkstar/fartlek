//! Looking for what needs a person's attention (CLI-53). The facts are gathered here, and
//! `fartlek_core::finding` judges them.
//!
//! Root does not look inside a runner's directory or an account's home for any of it (RUN-47). Whom
//! a runner's directory was given to is in the runner's record, and who has which id is known by the
//! system. Of an administrator's home, only the directory itself is looked at.

use std::ffi::OsString;
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use std::{fs, io};

use fartlek_api::daemon::v1 as api;
use fartlek_api::daemon::v1::about::Kind;
use fartlek_core::account::AccountName;
use fartlek_core::finding::acceptance::{Acceptable, Acceptance, Accepted, acceptable_rule};
use fartlek_core::finding::accounts::{AccountHome, Facts, UserFound, judge};
use fartlek_core::finding::desktops::{self, Desktop};
use fartlek_core::finding::storage::Answer;
use fartlek_core::finding::{
    About, Finding, Home, Mode, Note, Report, Unchecked, linux, metrics, runners, storage,
};
use fartlek_core::operation::RequestedBy;
use fartlek_core::runner::Arch;
use fartlek_platform::Accounts;
use fartlek_store::Store;

use crate::accounts::rights;
use crate::hub::Hub;
use crate::linux::Linux;
use crate::metrics::Metrics;
use crate::problem::Problem;
use crate::storage::Checks;

/// How long the system gets to say what a directory is. One that is on another machine may never
/// answer.
const PATIENCE: Duration = Duration::from_secs(2);

/// Looks for findings.
pub struct Findings {
    storage: Checks,
    users: Arc<dyn Accounts>,
    hub: Hub,
    linux: Linux,
    metrics: Metrics,
    store: Store,
}

impl Findings {
    pub fn new(
        users: Arc<dyn Accounts>,
        hub: Hub,
        storage: Checks,
        linux: Linux,
        metrics: Metrics,
        store: Store,
    ) -> Self {
        Self {
            storage,
            users,
            hub,
            linux,
            metrics,
            store,
        }
    }

    /// Everything that there is to say about the machine now.
    pub async fn look(&self) -> Report {
        let mut report = self.accounts().await;
        report.add(self.storage().await);
        report.add(self.runners().await);
        report.add(self.desktops().await);
        report.add(self.linux());
        report.add(metrics::judge(self.metrics.facts()));
        match self.store.accepted().await {
            Ok(accepted) => report.set_aside(&accepted),
            // Then they need somebody again, which is better than to hide one.
            Err(error) => tracing::error!("{error}"),
        }
        report
    }

    /// Accepts what somebody saw (ACC-48 to ACC-50). Returns whether it was not accepted before.
    pub async fn accept(
        &self,
        seen: &Acceptable,
        by: RequestedBy,
        dry_run: bool,
    ) -> Result<bool, Problem> {
        if self.hub.account(seen.account()).is_none() {
            return Err(Problem::NoSuchAccount);
        }
        let report = self.accounts().await;
        let mut now = report.findings.into_iter().filter_map(|found| found.accept);
        let now = now.find(|now| now.is_like(seen));
        let now = now.ok_or(Problem::NoSuchFinding)?;
        if !seen.includes(&now) {
            return Err(Problem::FindingChanged);
        }
        let known = self.store.accepted().await?;
        if known.iter().any(|accepted| accepted.of.includes(&now)) {
            return Ok(false);
        }
        let acceptance = Acceptance {
            of: now,
            by,
            at: SystemTime::now(),
        };
        if !dry_run && !self.store.accept(&acceptance).await? {
            return Err(Problem::NoSuchAccount);
        }
        Ok(true)
    }

    /// Takes back that it was accepted. Returns whether it was.
    pub async fn take_back(
        &self,
        rule: &str,
        account: &str,
        dry_run: bool,
    ) -> Result<bool, Problem> {
        let rule = acceptable_rule(rule)?;
        let account = AccountName::parse(account)?;
        if self.hub.account(&account).is_none() {
            return Err(Problem::NoSuchAccount);
        }
        if dry_run {
            let known = self.store.accepted().await?;
            let mut known = known.iter().map(|accepted| &accepted.of);
            return Ok(known.any(|of| of.rule() == rule && *of.account() == account));
        }
        Ok(self.store.take_back_acceptance(rule, &account).await?)
    }

    /// RUN-5, RUN-46 and RUN-82.
    async fn runners(&self) -> Report {
        let storage = &self.storage.storage;
        let root = storage.root();
        let directory = root.runners();
        let listed = match storage.check().await {
            Ok(()) => names_of_directories(directory.clone()).await,
            Err(_) => Err(storage::NOT_THERE.to_owned()),
        };
        // After the directories were listed: a new runner has its record before its directory.
        let runners = self.hub.runners();
        let strangers = match listed {
            Ok(mut names) => {
                let is_runner = |name: &OsString| {
                    let mut runners = runners.iter();
                    runners.any(|runner| *name == *runner.name().as_str())
                };
                names.retain(|name| !is_runner(name));
                // One that was removed meanwhile lost its directory first, and then its record.
                still_there(directory, names).await
            }
            Err(why) => Err(why),
        };
        runners::judge(&runners::Facts {
            runners: runners.iter().map(|runner| &**runner).collect(),
            now: SystemTime::now(),
            root: &root,
            strangers,
        })
    }

    /// LNX-45.
    fn linux(&self) -> Report {
        let all = self.hub.runners();
        let mut report = Report::default();
        for arch in Arch::ALL {
            let Some(images) = self.linux.images(arch) else {
                continue;
            };
            let runners = all.iter();
            let runners = runners.filter(|runner| runner.identity().arch() == Some(arch));
            report.add(linux::judge(&linux::Facts {
                arch,
                runners: runners.map(|runner| runner.name()).collect(),
                image: images.current(),
                trouble: images.trouble(),
                now: SystemTime::now(),
            }));
        }
        report
    }

    /// GUI-7 and GUI-8. The machine is asked only if there is a runner that needs it.
    async fn desktops(&self) -> Report {
        let runners = self.hub.runners();
        let mut desktops: Vec<Desktop<'_>> = vec![];
        for runner in runners.iter().filter(|runner| runner.identity().gui()) {
            let Some(known) = self.hub.account(runner.identity().account()) else {
                continue;
            };
            let user = known.account.user.as_str();
            match desktops.iter_mut().find(|desktop| desktop.user == user) {
                Some(desktop) => desktop.runners.push(runner.name()),
                None => desktops.push(Desktop {
                    user: user.to_owned(),
                    runners: vec![runner.name()],
                }),
            }
        }
        if desktops.is_empty() {
            return Report::default();
        }
        let sessions = &self.storage.platform.sessions;
        let unknown = |error| {
            tracing::error!("{error}");
            format!("The operating system did not say, because: {error}.")
        };
        desktops::judge(&desktops::Facts {
            desktops,
            asks_for_password: sessions.asks_before_ui_tests().await.map_err(unknown),
            sign_in: sessions.after_a_restart().await.map_err(unknown),
        })
    }

    /// STO-30 to STO-35, and what ACC-43 says about a storage volume.
    async fn storage(&self) -> Report {
        match self.storage.look().await {
            Ok(checks) => storage::report(checks),
            Err(error) => {
                tracing::error!("{error}");
                let unchecked = Unchecked {
                    rules: storage::RULES.to_vec(),
                    about: vec![],
                    why: "The operating system did not say which kind of machine this is."
                        .to_owned(),
                };
                Report {
                    unchecked: vec![unchecked],
                    ..Report::default()
                }
            }
        }
    }

    /// ACC-28, and ACC-43 to ACC-46. The system is asked anew, and not what it said at the last look.
    async fn accounts(&self) -> Report {
        let administrators_homes = self.administrators_homes().await;
        let known = self.hub.accounts();
        let storage = &self.storage.storage;
        let storage_is_there = storage.check().await.is_ok();
        let (mut accounts, mut homes) = (vec![], vec![]);
        for known in &known {
            let account = &known.account;
            let found = match self.users.user(account.user.as_str()).await {
                Ok(Some(user)) => {
                    let (uid, rights) = (user.uid, rights(&user));
                    // The home of a managed one is in the storage root.
                    if account.managed().is_none() && storage_is_there {
                        homes.push(AccountHome {
                            account,
                            is_on_storage_volume: storage.shares_volume_with(&user.home).await,
                            path: user.home,
                        });
                    }
                    UserFound::Present { uid, rights }
                }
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
        let mut report = Report::default();
        let existing = |name: &AccountName| {
            let mut known = known.iter();
            known.any(|known| known.account.name == *name && known.account.managed().is_none())
        };
        if !storage_is_there
            && runners
                .iter()
                .any(|runner| existing(runner.identity().account()))
        {
            // Of all homes at once, and in the words that the checks of storage have for it.
            report.unchecked.push(Unchecked {
                rules: vec!["ACC-28"],
                about: vec![About::Storage(storage.root().path().to_owned())],
                why: storage::NOT_THERE.to_owned(),
            });
        }
        report.add(judge(&Facts {
            accounts,
            runners: runners.iter().map(|runner| &**runner).collect(),
            administrators_homes,
            homes,
        }));
        report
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

/// The names of the directories in this one, whatever they are called. A link is none. A
/// machine that never had a runner has no such directory.
async fn names_of_directories(dir: PathBuf) -> Answer<Vec<OsString>> {
    let list = move || {
        let entries = match fs::read_dir(dir) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(vec![]),
            entries => entries?,
        };
        let mut names = vec![];
        for entry in entries {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                names.push(entry.file_name());
            }
        }
        Ok(names)
    };
    from_the_system(list).await
}

/// Those of these directories in this one that are there now.
async fn still_there(dir: PathBuf, mut names: Vec<OsString>) -> Answer<Vec<OsString>> {
    let look = move || {
        names.retain(|name| fs::symlink_metadata(dir.join(name)).is_ok());
        Ok(names)
    };
    from_the_system(look).await
}

/// What the system says of the runners' directories, or why nobody knows, in a sentence.
async fn from_the_system<T: Send + 'static>(
    look: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> Answer<T> {
    let look = tokio::task::spawn_blocking(look);
    let looked = tokio::time::timeout(PATIENCE, look).await;
    match looked.ok().and_then(Result::ok) {
        Some(Ok(answer)) => Ok(answer),
        Some(Err(error)) => Err(format!("The operating system said: {error}.")),
        None => Err("The operating system did not answer.".to_owned()),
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
        acceptable: finding.accept.map(|accept| api::Acceptable {
            rule: accept.rule().to_owned(),
            account: accept.account().to_string(),
            covers: accept.covers().iter().cloned().collect(),
        }),
    };
    let accepted = |accepted: Accepted| api::AcceptedFinding {
        finding: Some(finding(accepted.finding)),
        accepted_by: Some(api::RequestedBy {
            uid: accepted.by.uid,
            name: accepted.by.name,
        }),
        accepted_at: Some(accepted.at.into()),
    };
    let unchecked = |unchecked: Unchecked| api::Unchecked {
        rules: unchecked.rules.into_iter().map(str::to_owned).collect(),
        about: unchecked.about.into_iter().map(about).collect(),
        why: unchecked.why,
    };
    let note = |note: Note| api::Note {
        rule: note.rule.to_owned(),
        about: note.about.into_iter().map(about).collect(),
        text: note.text,
    };
    api::ListFindingsResponse {
        accepted: report.accepted.into_iter().map(accepted).collect(),
        notes: report.notes.into_iter().map(note).collect(),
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
        About::Directory(path) => Kind::Directory(path.to_string_lossy().into_owned()),
    };
    api::About { kind: Some(kind) }
}

#[cfg(test)]
mod tests;
