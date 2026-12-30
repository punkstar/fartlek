use std::fmt;
use std::path::PathBuf;

pub type Result<T> = std::result::Result<T, Error>;

/// Why the store could not do what it was asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// A newer Fartlek wrote this store. It has not been changed (DMN-71).
    NewerSchema {
        path: PathBuf,
        found: u32,
        /// The newest schema this build knows.
        known: u32,
    },
    /// SQLite or the file system refused or broke.
    Failed {
        /// Completes "Could not …".
        what: String,
        why: String,
    },
}

impl Error {
    pub(crate) fn failed(what: impl Into<String>, why: impl fmt::Display) -> Self {
        Self::Failed {
            what: what.into(),
            why: why.to_string(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NewerSchema { path, found, known } => write!(
                f,
                "Could not open Fartlek's database at {path:?}, because a newer version of \
                 Fartlek wrote it: its format is number {found}, and this version knows \
                 formats up to {known}. Nothing in it was changed. Install the newest version of \
                 Fartlek, then run `sudo fartlek daemon install`."
            ),
            Self::Failed { what, why } => write!(f, "Could not {what}: {why}."),
        }
    }
}

impl std::error::Error for Error {}
