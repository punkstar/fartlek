//! What a Linux runner's service runs: one Linux machine after another (LNX-10 to LNX-14).
//!
//! Two kinds of process do that, both as the runner's own hidden user. The service's process,
//! [`run`], clears away the last machine, gets what the next one needs, and keeps its time. It has a
//! child for each machine, [`run_one`], which is the machine and its network. So nothing of a
//! machine outlives its process: not its memory, not a connection, and nothing that a guest may have
//! broken in the code that serves it.
//!
//! What the guest prints is data. It is written to the runner's log, and three kinds of line in it
//! set the machine's time limits. A guest that lies there can only end its own machine sooner.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

mod one;
mod preparing;
#[cfg(test)]
mod tests;
mod turns;

pub use one::run_one;
pub use preparing::{Keeper, Waiting, leaving};
pub use turns::run;

/// Tells the service's process where its [`Plan`] is. Nobody can set a variable of this name for a
/// runner.
pub const PLAN_IN: &str = "RUNNER_FARTLEK_MACHINE";

/// The file beside a runner's plan that is there while the jobs of others use the memory (LNX-8). Only root
/// can make it.
pub fn no_room(plan: &Path) -> PathBuf {
    plan.with_extension("no-room")
}

/// Has the variables for the jobs (RUN-33), as JSON. They may be secrets, and everybody can read the
/// plan. Like any other runner's, they hold from the service's next start on.
pub const ENV_IN: &str = "RUNNER_FARTLEK_JOB_ENV";

/// What the service needs to know. The daemon writes it, to a file that only root can change. It is read
/// again for each machine, so that a change holds from the next one on (LNX-3).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub cpus: u32,
    /// In bytes, like `disk`.
    pub memory: u64,
    pub disk: u64,
    /// In seconds.
    pub time_limit: u64,
    /// Where the images are. Root's.
    pub images: PathBuf,
    /// The socket that the key keeper listens on.
    pub keeper: PathBuf,
    /// A directory of the runner's user, for the disks.
    pub work: PathBuf,
    /// A file of the runner's user, in a directory of root's, that says why there is no machine. It is
    /// empty while there is one.
    pub waiting: PathBuf,
    /// Whether its jobs are for x64, for which the machine is given the translator (LNX-63). It is written
    /// only if they are, so that a service of an earlier version can go on to read all others.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub x64: bool,
}

/// How long things may take.
#[derive(Clone, Copy, Debug)]
struct Limits {
    /// From the machine's start until GitHub's runner listens.
    to_listen: Duration,
    /// How long it may wait for a job (LNX-14).
    to_wait: Duration,
    /// How long its job may run (LNX-13).
    to_work: Duration,
    /// From the job's end until the machine has ended.
    to_end: Duration,
    /// How long to wait before the next try, when there is no machine to be had. It doubles with each
    /// try, up to the second (LNX-35).
    to_retry: (Duration, Duration),
    /// How often to look whether there is memory for a job (LNX-8).
    to_look: Duration,
    /// How long to leave GitHub alone when it did not let a waiting machine go (LNX-9).
    to_ask_again: Duration,
    /// How much room there has to be beyond the whole disk, in bytes (LNX-26).
    spare: u64,
}

impl Limits {
    fn of(plan: &Plan) -> Self {
        Self {
            to_listen: Duration::from_secs(5 * 60),
            to_wait: Duration::from_secs(24 * 60 * 60),
            to_work: Duration::from_secs(plan.time_limit),
            to_end: Duration::from_secs(2 * 60),
            to_retry: (Duration::from_secs(10), Duration::from_secs(5 * 60)),
            to_look: Duration::from_secs(1),
            to_ask_again: Duration::from_secs(20),
            spare: 20 << 30,
        }
    }
}
