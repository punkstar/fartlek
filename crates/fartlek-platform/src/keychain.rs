use std::fmt;
use std::path::PathBuf;

use fartlek_core::Secret;

use crate::Result;

/// Keeps one GitHub token for the person who runs this program (GH-3).
pub trait Keychain: Send + Sync {
    /// Where the token is kept, or would be. An error means that this system cannot keep one.
    fn place(&self) -> Result<Place>;

    /// The saved token, if there is one. A token that others could read or change is an error.
    fn load(&self) -> Result<Option<Secret>>;

    /// Saves a token in place of the one before. If it fails, the one before is still there.
    fn save(&self, token: &Secret) -> Result<()>;

    /// Deletes the token and nothing else. Says whether there was one.
    fn delete(&self) -> Result<bool>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// The operating system's own.
    Keychain,
    /// A file that only the user can read.
    File(PathBuf),
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Keychain => f.write_str("the keychain"),
            Self::File(path) => write!(f, "the file {}", path.display()),
        }
    }
}
