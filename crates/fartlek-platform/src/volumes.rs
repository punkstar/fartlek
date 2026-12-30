use std::path::Path;

use async_trait::async_trait;
use fartlek_core::storage::Volume;
use tokio::sync::watch;

use crate::Result;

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
