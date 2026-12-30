//! The checks of storage (STO-30 to STO-35). What there is to know is gathered here, and
//! `fartlek_core::finding::storage` says what it means. It changes nothing on the machine.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use fartlek_core::account::AccountName;
use fartlek_core::finding::storage::{AccountAccess, Answer, Check, Facts, judge};
use fartlek_core::package::MachineKind;
use fartlek_core::runner::Runner;
use fartlek_core::storage::{Access, StorageRoot};
use fartlek_platform::{Error, Platform};
use tokio::time::timeout;

use super::Storage;
use crate::hub::Hub;

/// How long the system gets for each answer. A volume that is broken may never give one.
const PATIENCE: Duration = Duration::from_secs(5);

/// Checks storage.
#[derive(Clone)]
pub struct Checks {
    pub storage: Storage,
    pub platform: Platform,
    pub hub: Hub,
}

impl Checks {
    /// Makes all the checks now, in the order of the rules.
    pub async fn look(&self) -> fartlek_platform::Result<Vec<Check>> {
        let machine = self.platform.hardware.kind()?;
        let root = self.storage.root();
        let runners = self.hub.runners();
        let facts = match self.storage.check().await {
            Ok(()) => self.ask(&root, machine, &runners).await,
            // There is nothing to ask about.
            Err(unavailable) => Facts::unavailable(&root, machine, unavailable),
        };
        Ok(judge(&facts))
    }

    async fn ask<'a>(
        &self,
        root: &'a StorageRoot,
        machine: MachineKind,
        runners: &'a [Arc<Runner>],
    ) -> Facts<'a> {
        let (volumes, path) = (&self.platform.volumes, root.path());
        let volume = answer(volumes.holding(path)).await;
        Facts {
            root,
            machine,
            available: Ok(()),
            volume: volume.and_then(|volume| volume.ok_or_else(|| "It is gone.".to_owned())),
            mounts_by_itself: answer(volumes.mounts_by_itself(path)).await,
            needs_unlocking: answer(volumes.needs_unlocking(path)).await,
            free: answer(volumes.free_space(path)).await,
            daemon: answer(volumes.access(path, None)).await,
            accounts: self.accounts(runners).await,
        }
    }

    /// Whether each account that has runners can use what it has there.
    async fn accounts<'a>(&self, runners: &'a [Arc<Runner>]) -> Vec<AccountAccess<'a>> {
        let mut of_accounts: BTreeMap<&AccountName, Vec<&Runner>> = BTreeMap::new();
        for runner in runners.iter().filter(|runner| runner.uid.is_some()) {
            let account = runner.identity().account();
            of_accounts.entry(account).or_default().push(runner);
        }
        let mut found = vec![];
        for (account, runners) in of_accounts {
            if let Some(access) = self.access(account, &runners).await {
                found.push(AccountAccess {
                    account,
                    runners: runners.iter().map(|runner| runner.name()).collect(),
                    access,
                });
            }
        }
        found
    }

    /// Has an account try it in the directory of one of its runners. `None` if there is nothing to try.
    async fn access(&self, account: &AccountName, runners: &[&Runner]) -> Option<Answer<Access>> {
        let known = self.hub.account(account)?;
        let name = known.account.user.as_str();
        let user = match answer(self.platform.accounts.user(name)).await {
            // Without a user, its runners say so themselves (ACC-13).
            Ok(user) => user?,
            Err(why) => return Some(Err(why)),
        };
        // A directory that is somebody else's by now is ACC-45's.
        let own = runners.iter().find(|runner| runner.uid == Some(user.uid))?;
        let dir = self.storage.root().runner(own.name());
        let access = self.platform.volumes.access(&dir, Some(&user.name));
        Some(answer(access).await)
    }
}

/// What the system says, or why it does not, in a sentence.
pub(super) async fn answer<T>(
    asking: impl Future<Output = fartlek_platform::Result<T>>,
) -> Answer<T> {
    match timeout(PATIENCE, asking).await {
        Ok(Ok(answer)) => Ok(answer),
        Ok(Err(Error::NotImplemented { platform, .. })) => {
            Err(format!("Fartlek cannot find that out on {platform} yet."))
        }
        Ok(Err(error)) => {
            tracing::warn!("{error}");
            Err("The operating system did not say.".to_owned())
        }
        Err(_) => Err("The operating system did not answer.".to_owned()),
    }
}

#[cfg(test)]
mod tests;
