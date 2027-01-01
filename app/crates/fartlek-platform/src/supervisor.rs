use std::ffi::OsString;
use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;
use std::time::Duration;

use async_trait::async_trait;

use crate::error::require_absolute;
use crate::{Environment, Error, Result};

/// How long the service manager waits before it starts a dead service again (RUN-35).
pub const RESTART_DELAY: Duration = Duration::from_secs(10);

/// How long a service has to end once asked to, before it is killed (RUN-53).
pub const STOP_GRACE: Duration = Duration::from_secs(30);

/// The operating system's service manager, narrowed to the services of Fartlek's runners.
///
/// A service is named by its runner. Each implementation turns that into the system's own
/// label, with Fartlek's prefix, so a service that is not Fartlek's cannot be listed or
/// touched through here (RUN-43).
///
/// Except in [`list`](Self::list) and [`create`](Self::create), a service that does not
/// exist is [`Error::NoSuchService`].
#[async_trait]
pub trait Supervisor: Send + Sync {
    /// Creates a service, stopped. A service that exists already is
    /// [`Error::ServiceExists`] and is left as it was. It is refused if the user is root.
    async fn create(&self, service: ServiceSpec) -> Result<()>;

    /// Starts a service, now and at every boot until it is stopped, with nobody signed in.
    /// Whenever it ends without having been asked to, with whatever code, it is started again
    /// after [`RESTART_DELAY`]. Starting a started service changes nothing.
    ///
    /// Its process leads a process group of its own. What is left of that group when the process
    /// ends is killed. The process does not depend on the daemon, which may end at any time and
    /// finds the service again when it comes back (DMN-6).
    ///
    /// This does not say whether the program could be started. If it could not, that is a death
    /// like any other.
    async fn start(&self, name: &ServiceName) -> Result<()>;

    /// Asks a service to end, with SIGTERM to its process. Kills it and its process group after
    /// [`STOP_GRACE`], and returns once it is gone. Stopping a stopped service changes nothing.
    async fn stop(&self, name: &ServiceName) -> Result<()>;

    /// Removes a service, stopping it first as [`stop`](Self::stop) does.
    async fn remove(&self, name: &ServiceName) -> Result<()>;

    /// Looks at one service. `None` means it does not exist.
    async fn inspect(&self, name: &ServiceName) -> Result<Option<ServiceStatus>>;

    /// Names every service of Fartlek's runners, ordered by name.
    async fn list(&self) -> Result<Vec<ServiceName>>;
}

/// The name of the runner a service belongs to. It becomes part of a label and of a file
/// name, so only names that are safe in both can be made.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ServiceName(String);

impl ServiceName {
    pub const MAX_LENGTH: usize = 63;

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for ServiceName {
    type Err = Error;

    fn from_str(name: &str) -> Result<Self> {
        let plain = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit();
        let good = name.len() <= Self::MAX_LENGTH
            && name.bytes().next().is_some_and(plain)
            && name.bytes().all(|c| plain(c) || b"._-".contains(&c));
        if good {
            Ok(Self(name.to_owned()))
        } else {
            Err(Error::BadServiceName(name.to_owned()))
        }
    }
}

impl fmt::Display for ServiceName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// What a service runs. Every path is absolute.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceSpec {
    pub name: ServiceName,
    /// The user to run as.
    pub user: String,
    /// That user's id, if it runs in their session, where there is a desktop (GUI-10). It can be started
    /// only while they are signed in, and is stopped when they sign out. `None` if it needs no desktop
    /// and starts at boot.
    pub session: Option<u32>,
    pub program: PathBuf,
    /// Visible to every user of the machine. Never a secret.
    pub args: Vec<OsString>,
    /// All of the service's environment, apart from what the service manager insists on
    /// adding.
    pub env: Environment,
    /// The service manager goes there before it runs the program. On a Mac it may not go to an external
    /// volume, whatever the program may, and the same holds for `output` (STO-27).
    pub working_dir: PathBuf,
    /// The file that everything the service itself prints is added to. A runner's service prints
    /// only what keeps it from writing the runner's log, which it writes itself (RUN-70). It is there
    /// already and belongs to the user, because launchd opens it with no more rights than the user has.
    pub output: PathBuf,
}

impl ServiceSpec {
    pub(crate) fn check(&self) -> Result<()> {
        require_absolute(&self.program)?;
        require_absolute(&self.working_dir)?;
        require_absolute(&self.output)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ServiceStatus {
    pub state: ServiceState,
    /// How many times its process has been started since the service was last started.
    /// Each one after the first follows a death, which is how deaths are counted (RUN-35).
    pub runs: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceState {
    Stopped,
    Running,
    /// It died, and will be started again once [`RESTART_DELAY`] has passed.
    Restarting,
}
