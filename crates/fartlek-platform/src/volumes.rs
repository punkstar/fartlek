use std::path::Path;

use async_trait::async_trait;
use fartlek_core::storage::Volume;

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
}
