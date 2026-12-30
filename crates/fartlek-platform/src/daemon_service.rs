use std::path::{Path, PathBuf};

use async_trait::async_trait;

use crate::Result;

/// The label of the daemon's own service on macOS (DMN-2). It is never one of a runner's service,
/// so nothing that goes through the [`Supervisor`](crate::Supervisor) sees or touches it.
pub const DAEMON_SERVICE: &str = "tech.nickjones.fartlek.daemon";

/// The daemon's own service, which the operating system starts at boot (DMN-2).
///
/// The `fartlek daemon` commands use this, because they have to work when no daemon does. The
/// daemon itself does not.
///
/// Nothing here starts, stops or removes a runner's service (DMN-6).
#[async_trait]
pub trait DaemonService: Send + Sync {
    /// Whether whoever runs this program may change the service. That is only root (CLI-52).
    fn caller_is_root(&self) -> bool;

    /// Looks for a way in which somebody other than root could put another program in this one's
    /// place: by changing the file, or any directory on the way to it. Returns the first such path.
    ///
    /// The path has to be absolute, with no links in it.
    async fn changeable_by_others(&self, program: &Path) -> Result<Option<PathBuf>>;

    /// Makes sure that the service is there, that it runs `<program> daemon run` as root, now and
    /// at every boot, and that it has been started.
    ///
    /// One that runs this program already is not disturbed. One that runs another is stopped and
    /// replaced. Whatever interrupted an earlier call, this finishes it.
    async fn install(&self, program: &Path) -> Result<()>;

    /// Stops the daemon, waits until it has gone, and starts it again. One that is not running is
    /// only started. Without a service this is [`Error::DaemonNotInstalled`].
    ///
    /// The daemon is asked to end with SIGTERM, and is killed only after
    /// [`STOP_GRACE`](crate::STOP_GRACE), so that calls in progress can finish (DMN-1).
    ///
    /// [`Error::DaemonNotInstalled`]: crate::Error::DaemonNotInstalled
    async fn restart(&self) -> Result<()>;

    /// Stops the daemon as [`restart`](Self::restart) does, and removes the service. Without a
    /// service this changes nothing, apart from what an earlier call left unfinished.
    async fn remove(&self) -> Result<()>;

    /// Looks at the service, which anybody may do. `None` means that there is none.
    async fn inspect(&self) -> Result<Option<DaemonServiceStatus>>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DaemonServiceStatus {
    /// The program it runs.
    pub program: PathBuf,
    /// Whether its process lives. That does not mean that the daemon answers yet.
    pub running: bool,
}
