use std::path::Path;

use async_trait::async_trait;
use fartlek_core::storage::{Access, Volume};
use tokio::sync::watch;

use crate::error::require_absolute;
use crate::{Error, Result};

/// The volumes that directories are on. Whether one can hold the storage root is not for this to say:
/// that is [`Volume::check`].
#[async_trait]
pub trait Volumes: Send + Sync {
    /// Finds out which volume this path is on: which filesystem that is, whether it honours ownership,
    /// whether it is on another machine, and what it is known by. `None` means that there is nothing at
    /// this path. It changes nothing.
    ///
    /// The path has to be absolute. If a link leads there, the volume is the one that it leads to.
    async fn holding(&self, path: &Path) -> Result<Option<Volume>>;

    /// How many bytes can still be written to the volume that this path is on.
    async fn free_space(&self, path: &Path) -> Result<u64>;

    /// Whether the volume that this path is on is mounted after a restart before anybody signs in.
    async fn mounts_by_itself(&self, path: &Path) -> Result<bool>;

    /// Whether a person has to unlock the volume that this path is on after a restart, because it is
    /// encrypted.
    async fn needs_unlocking(&self, path: &Path) -> Result<bool>;

    /// Finds out, by trying, whether somebody can read and write in this directory, which is theirs:
    /// the user with this name, or without one the daemon itself. The user tries it in the way that a
    /// runner's service would. It leaves nothing behind.
    async fn access(&self, dir: &Path, user: Option<&str>) -> Result<Access>;

    /// Tells from now on when something is mounted or unmounted. It does not say what: whoever asks
    /// looks again at what matters to them.
    fn changes(&self) -> Result<MountChanges>;
}

/// The mounts that changed since the last time somebody asked. None is missed: those that come while
/// nobody waits are told the next time, all at once.
pub struct MountChanges(watch::Receiver<()>);

impl MountChanges {
    /// Whatever is sent says that mounts have changed.
    pub fn new(changes: watch::Receiver<()>) -> Self {
        Self(changes)
    }

    /// Returns once there was a change. If there will never be one again, it waits for ever.
    pub async fn next(&mut self) {
        if self.0.changed().await.is_err() {
            std::future::pending().await
        }
    }
}

/// Asks the system how many bytes can still be written where this path is, by somebody who is not root.
/// Both real platforms do it like this.
pub(crate) async fn measure_free_space(path: &Path) -> Result<u64> {
    require_absolute(path)?;
    let at = path.to_owned();
    // A volume that is going away may never answer, and this must not keep anybody else from working.
    let asked = tokio::task::spawn_blocking(move || free_bytes(&at)).await;
    let why = match asked {
        Ok(Ok(free)) => return Ok(free),
        Ok(Err(error)) => error.to_string(),
        Err(error) => error.to_string(),
    };
    Err(Error::Failed {
        what: format!("find out how much space is free at {path:?}"),
        why,
    })
}

/// `statvfs` counts blocks in 32 bits on a Mac, which a large volume has more of.
#[cfg(target_os = "macos")]
fn free_bytes(path: &Path) -> rustix::io::Result<u64> {
    let volume = rustix::fs::statfs(path)?;
    Ok(volume.f_bavail.saturating_mul(volume.f_bsize.into()))
}

#[cfg(not(target_os = "macos"))]
fn free_bytes(path: &Path) -> rustix::io::Result<u64> {
    let volume = rustix::fs::statvfs(path)?;
    Ok(volume.f_bavail.saturating_mul(volume.f_frsize))
}
