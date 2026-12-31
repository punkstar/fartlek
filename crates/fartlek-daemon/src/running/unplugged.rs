//! What becomes of runners while the storage root is not there (STO-22 to STO-24, RUN-36).
//!
//! They are blocked, and nothing else about them changes. Whatever would say that such a runner is
//! broken, because its files are not there or because it keeps dying, looks first whether the storage
//! root is there. Once it is again, the reconciler starts them.

use fartlek_core::operation::Failure;
use fartlek_core::runner::{Blocked, Runner, RunnerName};

use super::{Need, Services, subject};
use crate::operations::Operations;

impl Services {
    /// Goes on looking whether the storage root is there. When it has gone or come back, every runner is
    /// looked at (STO-23, STO-24).
    pub fn keep_looking_at_storage(&self, operations: &Operations) {
        let (this, looking) = (self.clone(), operations.clone());
        self.0.storage.keep_looking(operations, move || {
            let (this, operations) = (this.clone(), looking.clone());
            async move { this.look(&operations).await }
        });
    }

    /// Has every runner say at once that it is blocked. Stopping what is left of each can take a
    /// while, and comes after that.
    pub(super) async fn block_all(&self, operations: &Operations) {
        for runner in self.0.runners.hub().runners() {
            let name = runner.name();
            if !matches!(
                self.need(name).await,
                Ok(Need::Block(Blocked::StorageUnavailable))
            ) {
                continue;
            }
            // As in `look_at` (RUN-45).
            let Ok(_claim) = operations.claims().take(&subject(name), None) else {
                continue;
            };
            if matches!(
                self.need(name).await,
                Ok(Need::Block(Blocked::StorageUnavailable))
            ) && let Err(failure) = self.say_blocked(name, Blocked::StorageUnavailable).await
            {
                self.complain(name, "A runner needs help.", &failure);
            }
        }
    }

    /// Makes sure that a runner waits for this, and has no service.
    pub(super) async fn block(&self, name: &RunnerName, by: Blocked) -> Result<(), Failure> {
        self.say_blocked(name, by).await?;
        self.remove(name).await
    }

    /// Records that a runner waits for this. The job that it ran is over (RUN-80).
    async fn say_blocked(&self, name: &RunnerName, by: Blocked) -> Result<(), Failure> {
        self.say_lost_job(name, by)?;
        self.0.listener.has_no_process(name).await;
        self.save(name, |runner, now| runner.blocked(by, now))
            .await?;
        tracing::info!(runner = %name, "A runner is blocked, because {}.", by.why());
        Ok(())
    }

    /// Whether the storage root has gone since the runner's service was made. If that has a process,
    /// what it had open is gone. One that never had a directory is only a record.
    pub(super) fn has_outlived(&self, runner: &Runner) -> bool {
        runner.uid.is_some() && runner.storage_losses != self.0.storage.losses()
    }

    pub(super) fn say_outlived(&self, name: &RunnerName) -> Result<(), Failure> {
        tracing::warn!(
            runner = %name,
            "The storage root had gone while a runner was running. It is back, and the runner is \
             stopped and started again, because the files that it had open are lost."
        );
        self.say_lost_job(name, Blocked::StorageUnavailable)
    }

    /// Says in the log which job is lost with what the runner waits for now (STO-24, GUI-11).
    pub(super) fn say_lost_job(&self, name: &RunnerName, by: Blocked) -> Result<(), Failure> {
        let runner = self.runner(name)?;
        let why = by.why();
        match runner.state().job() {
            Some(job) => tracing::warn!(runner = %name, job, "A job is lost, because {why}."),
            None if runner.state().is_unsure() => {
                tracing::warn!(runner = %name, "A job may be lost, because {why}.");
            }
            None => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
