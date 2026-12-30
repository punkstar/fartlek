use std::path::Path;

use async_trait::async_trait;

use crate::{Result, User};

/// What root does with a directory that will be an account's: it creates the directory itself and
/// gives it away, and in the end takes the empty directory away again. What is in it is the
/// account's business, and only processes that run as the account touch that (RUN-14).
///
/// Of a log, root keeps the directory and gives away the files (RUN-70).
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
    ///
    /// It goes to the user's id and group, as they are here. So a caller that has kept the id knows
    /// whose the directory is, also when the user does not exist any more (RUN-98).
    async fn give(&self, path: &Path, user: &User) -> Result<()>;

    /// Makes sure that there is a file here that this user can read and write, and that nobody else
    /// can open. As its parent is one that only root can change, the user can neither delete it
    /// nor put anything in its place.
    ///
    /// What is in a file that is there already stays, whoever it belonged to. Anything that is
    /// not a file is refused, and so is giving a file to root. A link is never followed.
    async fn give_file(&self, path: &Path, user: &str) -> Result<()>;

    /// Removes the directory itself if it is empty. Returns whether it is gone, which it also is
    /// if it was never there.
    async fn remove_empty(&self, path: &Path) -> Result<bool>;
}
