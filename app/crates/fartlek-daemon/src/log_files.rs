//! Keeps the daemon's own log from filling the disk (DMN-82).

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use fartlek_platform::{DaemonLog, Paths};

use crate::operations::Operations;

/// How large a file gets, give or take what is written until the next look.
const LARGEST: u64 = 10_000_000;

const LOOK_EVERY: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub struct LogFiles {
    /// `None` where the system keeps the log itself.
    log: Option<Arc<DaemonLog>>,
    /// Whether the last look failed, which is said once.
    failed: Arc<AtomicBool>,
}

impl LogFiles {
    pub fn of(paths: &Paths) -> Self {
        Self {
            log: paths.daemon_log.clone().map(DaemonLog::at).map(Arc::new),
            failed: Arc::default(),
        }
    }

    /// Begins a new file if the one that is being written is too large.
    pub fn look(&self) {
        if let Some(log) = &self.log {
            self.say(log, log.rotate(LARGEST));
        }
    }

    pub fn keep_looking(self, operations: &Operations) {
        operations.every(LOOK_EVERY, move || {
            let files = self.clone();
            async move { files.look() }
        });
    }

    fn say(&self, log: &DaemonLog, rotated: io::Result<bool>) {
        let had_failed = self.failed.swap(rotated.is_err(), Ordering::Relaxed);
        match rotated {
            Ok(true) => tracing::info!("The daemon's log goes on in a new file."),
            Ok(false) => {}
            Err(_) if had_failed => {}
            Err(why) => tracing::warn!(
                "Could not begin a new file for the daemon's log, because of this: {why}. The log goes on \
                 in the file it has, and the daemon tries again every minute. Look at the directory of {}.",
                log.path().display()
            ),
        }
    }
}
