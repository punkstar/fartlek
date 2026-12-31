//! Waiting for a runner's job to end, so that the runner can be stopped (RUN-50 to RUN-52).
//!
//! A drain is a step of an operation, and changes nothing but the state that is shown. So it can
//! be begun again by the next daemon, and it can be given up at any moment.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use fartlek_core::runner::RunnerName;
use tokio::sync::watch;
use tokio::time::Instant;

/// How often a drain looks whether the job has ended.
pub const DRAIN_LOOKS_EVERY: Duration = Duration::from_millis(200);

/// How often it also looks whether the runner has a process. Asking the service manager is more
/// work.
const LOOK_AT_SERVICE_EVERY: Duration = Duration::from_secs(5);

/// The runners that are being drained. Clones are the same ones.
#[derive(Clone, Default)]
pub struct Drains(Arc<Mutex<HashMap<RunnerName, watch::Sender<bool>>>>);

/// One runner that is being drained, until this is dropped. The operation that does it has a claim
/// on the runner, so there is only one.
pub struct Drain {
    drains: Drains,
    name: RunnerName,
    replaced: watch::Receiver<bool>,
    next_look_at_service: Instant,
}

impl Drains {
    pub fn begin(&self, name: &RunnerName) -> Drain {
        let (replace, replaced) = watch::channel(false);
        self.all().insert(name.clone(), replace);
        Drain {
            drains: self.clone(),
            name: name.clone(),
            replaced,
            next_look_at_service: Instant::now(),
        }
    }

    pub fn has(&self, name: &RunnerName) -> bool {
        self.all().contains_key(name)
    }

    /// Ends a drain, because somebody asked for what cannot wait. Returns whether there was one.
    pub fn replace(&self, name: &RunnerName) -> bool {
        let all = self.all();
        let drain = all.get(name);
        drain.is_some_and(|drain| drain.send(true).is_ok())
    }

    fn all(&self) -> MutexGuard<'_, HashMap<RunnerName, watch::Sender<bool>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drain {
    /// Whether it is time to look at the service. The first time, it is.
    pub fn looks_at_service(&mut self) -> bool {
        let now = Instant::now();
        let is_time = now >= self.next_look_at_service;
        if is_time {
            self.next_look_at_service = now + LOOK_AT_SERVICE_EVERY;
        }
        is_time
    }

    /// Waits a moment. Returns whether the drain goes on.
    pub async fn goes_on(&mut self, rest: Duration) -> bool {
        let wait = rest.min(DRAIN_LOOKS_EVERY);
        let replaced = self.replaced.wait_for(|replaced| *replaced);
        tokio::time::timeout(wait, replaced).await.is_err()
    }
}

impl Drop for Drain {
    fn drop(&mut self) {
        self.drains.all().remove(&self.name);
    }
}

#[cfg(test)]
mod tests;
