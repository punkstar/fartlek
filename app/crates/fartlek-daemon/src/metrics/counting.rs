//! Counting the jobs of runners for as long as the daemon runs (MET-22, MET-24).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use fartlek_core::metrics::Counts;
use fartlek_core::runner::{Job, RunnerName};

/// What was counted of each runner. Clones are the same.
#[derive(Clone, Default)]
pub struct Counting(Arc<Mutex<HashMap<RunnerName, Counts>>>);

impl Counting {
    /// What was counted. All of it is 0 for a runner that has said nothing yet.
    pub fn of(&self, name: &RunnerName) -> Counts {
        self.lock().get(name).cloned().unwrap_or_default()
    }

    pub fn has_begun(&self, name: &RunnerName) -> bool {
        self.lock().contains_key(name)
    }

    /// Begins to count. `runs` says whether the runner ran a job when it was last heard.
    pub fn begin(&self, name: &RunnerName, runs: bool) {
        self.lock().insert(name.clone(), Counts::from_here(runs));
    }

    /// Takes in what came of listening to a runner, once it is stored.
    pub fn heard(&self, name: &RunnerName, ended: &[Job], runs: bool) {
        if let Some(counts) = self.lock().get_mut(name) {
            counts.heard(ended, runs);
        }
    }

    /// Another runner with the same name begins at 0.
    pub fn forget(&self, name: &RunnerName) {
        self.lock().remove(name);
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<RunnerName, Counts>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
