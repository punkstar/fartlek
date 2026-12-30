use std::path::Path;

use async_trait::async_trait;

use crate::Result;

/// The one thing root does with a directory that will be an account's: it creates the directory
/// itself and gives it away, and in the end takes the empty directory away again. What is in it
/// is the account's business, and only processes that run as the account touch that (RUN-14).
///
/// A path's parent has to be a directory that only root can change. Then nobody can put a link
/// or something else in the path's place.
#[async_trait]
pub trait Directories: Send + Sync {
    /// Makes sure that there is a directory here that belongs to this user and that nobody else
    /// can enter or look into. Its parent has to exist.
    ///
    /// One that belongs to the user already is left as it is, whatever is in it. An empty one
    /// that is still root's was left by a call that was interrupted, and is given away now.
    /// Anything else that is here is refused, and so is giving a directory to root.
    async fn give(&self, path: &Path, user: &str) -> Result<()>;

    /// Removes the directory itself if it is empty. Returns whether it is gone, which it also is
    /// if it was never there.
    async fn remove_empty(&self, path: &Path) -> Result<bool>;
}
