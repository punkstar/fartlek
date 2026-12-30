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
}

impl Paths {
    /// Where runner data goes until someone chooses another place (STO-1).
    pub fn default_storage_root(&self) -> PathBuf {
        self.state_dir.join("data")
    }
}
