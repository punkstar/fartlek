//! What is on the machine and belongs to no runner (RUN-40, RUN-43).
//!
//! What a runner itself needs is found out in [`Services::need`](super::Services::need). Together
//! they are the reconciler of `specs/runners/lifecycle.tla`: `RecStart` is `Need::Start`, `RecLost`
//! is `Need::Repair`, and `RecStopStray` is here.
//!
//! The platform names only services with the prefix of Fartlek's runners, so any other cannot even be
//! seen from here. Of directories, this looks only at names, and only in the one directory of the
//! storage root that has the runners' own.

use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::{MutexGuard, PoisonError};
use std::{fs, io};

use fartlek_core::operation::Failure;
use fartlek_core::runner::{Rec, RunnerName};

use super::{Services, subject};
use crate::operations::Operations;

/// What the log says already, so that it is not said at every look.
#[derive(Default)]
pub struct Said {
    cannot_list: bool,
    orphans: HashSet<RunnerName>,
}

impl Services {
    /// Removes every service that no runner should have.
    pub(super) async fn remove_strays(&self, operations: &Operations) {
        let services = match self.0.platform.supervisor.list().await {
            Ok(services) => services,
            Err(error) => {
                if !std::mem::replace(&mut self.said().cannot_list, true) {
                    tracing::warn!("Could not look for services that belong to no runner: {error}");
                }
                return;
            }
        };
        self.said().cannot_list = false;
        for service in services {
            // Both kinds of names have the same rules.
            let Ok(name) = RunnerName::parse(service.as_str()) else {
                continue;
            };
            if let Err(failure) = self.remove_stray(operations, &name).await {
                let what = "A service that should not be there could not be removed.";
                self.complain(&name, what, &failure);
            }
        }
    }

    /// The model's `RecStopStray`. The service is one that was there a moment ago.
    async fn remove_stray(
        &self,
        operations: &Operations,
        name: &RunnerName,
    ) -> Result<(), Failure> {
        if !self.is_stray(name) {
            return Ok(());
        }
        // As in `look_at` (RUN-45). It also keeps a new runner from getting this name meanwhile.
        let Ok(_claim) = operations.claims().take(&subject(name), None) else {
            return Ok(());
        };
        if !self.is_stray(name) {
            return Ok(());
        }
        if self.0.runners.hub().runner(name.as_str()).is_some() {
            self.remove(name).await?;
        } else {
            self.remove_service(name).await?;
            self.watched().remove(name);
        }
        tracing::info!(runner = %name, "A service that should not be there was removed.");
        Ok(())
    }

    /// Whether a service by this name is one too many. A runner that is being added or removed is
    /// left to the operation that does it, or to the next one (RUN-66).
    fn is_stray(&self, name: &RunnerName) -> bool {
        let runner = self.0.runners.hub().runner(name.as_str());
        runner.is_none_or(|runner| matches!(runner.state().rec(), Rec::Stopped | Rec::Failed))
    }

    /// Says which directories belong to no runner. What is in one may be somebody's work, so it is
    /// left where it is.
    pub(super) async fn report_orphans(&self, operations: &Operations) {
        // Anything else at its path has nothing to do with these runners.
        if !self.0.storage.is_available() {
            return;
        }
        let dir = self.0.storage.root().runners();
        let listed = tokio::task::spawn_blocking(move || directories_in(&dir)).await;
        let Ok(Ok(listed)) = listed else {
            // Whatever needs the directory says what is wrong with it.
            return;
        };
        let has_runner = |name: &RunnerName| self.0.runners.hub().runner(name.as_str()).is_some();
        let orphans: HashSet<_> = listed
            .into_iter()
            .filter(|name| !has_runner(name))
            .collect();
        // One that has gone and comes back is said again.
        self.said().orphans.retain(|name| orphans.contains(name));
        for name in orphans {
            if self.said().orphans.contains(&name) {
                continue;
            }
            // Its runner may have been removed, or added, since the directory was listed.
            let Ok(_claim) = operations.claims().take(&subject(&name), None) else {
                continue;
            };
            let path = self.directory(&name);
            if has_runner(&name) || fs::symlink_metadata(&path).is_err() {
                continue;
            }
            tracing::warn!(
                directory = &*path.to_string_lossy(),
                "A directory belongs to no runner. It is left as it is."
            );
            self.said().orphans.insert(name);
        }
    }

    fn said(&self) -> MutexGuard<'_, Said> {
        self.0.said.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The names of the directories in this one that could be runners'.
fn directories_in(dir: &Path) -> io::Result<Vec<RunnerName>> {
    let entries = match fs::read_dir(dir) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(vec![]),
        entries => entries?,
    };
    let mut names = vec![];
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_str().and_then(|name| RunnerName::parse(name).ok());
        // A link is none.
        if entry.file_type()?.is_dir() {
            names.extend(name);
        }
    }
    Ok(names)
}

#[cfg(test)]
mod tests;
