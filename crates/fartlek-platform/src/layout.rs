use std::path::PathBuf;

use crate::Result;

/// Where Fartlek's own files go on this system. Nothing else spells these paths out
/// (DMN-11).
pub trait Layout: Send + Sync {
    /// Says where things go. It creates nothing.
    fn paths(&self) -> Result<Paths>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paths {
    /// Holds the store and the daemon's settings.
    pub state_dir: PathBuf,
    pub socket: PathBuf,
    /// `None` where the system keeps the daemon's log itself, as the journal does on Linux.
    pub daemon_log: Option<PathBuf>,
    /// The copy of this program that the daemon's service runs, wherever the program itself is
    /// (DMN-13). Its directory is for nothing else: [`DaemonService`](crate::DaemonService) makes and
    /// removes both.
    pub daemon_program: PathBuf,
}

impl Paths {
    /// Where runner data goes until someone chooses another place (STO-1).
    pub fn default_storage_root(&self) -> PathBuf {
        self.state_dir.join("data")
    }

    /// Where runners' services start, and where what they print themselves goes. Never on the storage
    /// root (STO-27).
    pub fn services(&self) -> PathBuf {
        self.state_dir.join("services")
    }
}
