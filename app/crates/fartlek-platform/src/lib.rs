//! The platform seam: the only code that calls operating-system facilities for accounts,
//! services, mounts, sessions and saved secrets.
//!
//! The daemon holds a [`Platform`] and never asks which one it is. [`native`] gives the
//! one for this machine. [`fake::FakePlatform`] gives a pretend machine, which is what
//! simulation mode and most tests run against.
//!
//! The [`Keychain`] is not part of a [`Platform`]. It is for the person at the keyboard, whose
//! client gets it from [`keychain`]. The daemon keeps no GitHub credential (D-007), so it is not
//! given a place for one.
//!
//! What a trait's documentation promises holds for every implementation, so the daemon can
//! be proven against the fake.

use std::sync::Arc;

mod accounts;
mod daemon_log;
mod daemon_service;
mod directories;
mod error;
mod exec;
mod hardware;
mod installed_copy;
mod keychain;
#[cfg(any(target_os = "macos", test))]
mod launchd;
mod layout;
mod machines;
mod process;
mod sessions;
mod supervisor;
mod token_file;
mod volumes;

pub mod fake;
#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
pub mod macos;

pub use accounts::{Accounts, Group, ManagedUser, ManagedUsers, User};
pub use daemon_log::DaemonLog;
pub use daemon_service::{DAEMON_SERVICE, DaemonService, DaemonServiceStatus};
pub use directories::Directories;
pub use error::{Error, Result};
pub use exec::{Command, Environment, Exec, MOST_OUTPUT, Output, RunAs};
pub use hardware::Hardware;
pub use keychain::{Keychain, Place};
pub use layout::{Layout, Paths};
pub use machines::{MachineSpec, Machines, own_addresses};
pub use process::{OperatingSystem, ProcessIds};
pub use sessions::Sessions;
pub use supervisor::{
    RESTART_DELAY, STOP_GRACE, ServiceName, ServiceSpec, ServiceState, ServiceStatus, Supervisor,
};

pub use volumes::{MountChanges, Volumes};

/// Everything that is asked of an operating system: all but the last by the daemon, and the last by
/// the commands that manage the daemon. Cloning it is cheap.
#[derive(Clone)]
pub struct Platform {
    pub layout: Arc<dyn Layout>,
    pub hardware: Arc<dyn Hardware>,
    pub accounts: Arc<dyn Accounts>,
    pub managed_users: Arc<dyn ManagedUsers>,
    pub directories: Arc<dyn Directories>,
    pub exec: Arc<dyn Exec>,
    pub supervisor: Arc<dyn Supervisor>,
    pub volumes: Arc<dyn Volumes>,
    pub sessions: Arc<dyn Sessions>,
    pub daemon_service: Arc<dyn DaemonService>,
    pub machines: Arc<dyn Machines>,
}

impl Platform {
    /// Uses one value for every part of the seam.
    fn from_one<P>(platform: P) -> Self
    where
        P: Layout
            + Hardware
            + Accounts
            + ManagedUsers
            + Directories
            + Exec
            + Supervisor
            + Volumes
            + Sessions
            + DaemonService
            + Machines
            + 'static,
    {
        let platform = Arc::new(platform);
        Self {
            layout: platform.clone(),
            hardware: platform.clone(),
            accounts: platform.clone(),
            managed_users: platform.clone(),
            directories: platform.clone(),
            exec: platform.clone(),
            supervisor: platform.clone(),
            volumes: platform.clone(),
            sessions: platform.clone(),
            daemon_service: platform.clone(),
            machines: platform,
        }
    }
}

/// The platform of the machine this was built for.
#[cfg(target_os = "macos")]
pub fn native() -> Platform {
    Platform::from_one(macos::MacOs)
}

/// The platform of the machine this was built for.
#[cfg(target_os = "linux")]
pub fn native() -> Platform {
    Platform::from_one(linux::Linux)
}

/// Where this machine keeps secrets for the person who runs this program.
#[cfg(target_os = "macos")]
pub fn keychain() -> impl Keychain {
    macos::MacOs
}

/// Where this machine keeps secrets for the person who runs this program.
#[cfg(target_os = "linux")]
pub fn keychain() -> impl Keychain {
    linux::Linux
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
compile_error!("Fartlek supports macOS and Linux only (D-002).");
