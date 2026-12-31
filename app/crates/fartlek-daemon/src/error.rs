use std::fmt;
use std::path::PathBuf;

use fartlek_core::storage::Unavailable;

/// Why the daemon did not start, or stopped by itself. Each says what failed, why, and what
/// to do next.
#[derive(Debug)]
pub enum Error {
    /// The daemon needs root, except in simulation mode (DMN-3).
    NotRoot,
    /// Another daemon is using this machine, or this simulation's directory (DMN-5).
    AlreadyRunning {
        /// The file or socket the other one holds.
        holds: PathBuf,
        pid: Option<u32>,
    },
    Platform(fartlek_platform::Error),
    Store(fartlek_store::Error),
    /// The storage root is not there now, which is no mistake of anybody's.
    StorageUnavailable(Unavailable),
    Failed {
        /// Completes "Could not …".
        what: String,
        why: String,
        /// One or more whole sentences.
        next: String,
    },
}

const TRY_AGAIN: &str = "Fix that, then start the daemon again.";

impl Error {
    pub(crate) fn failed(what: impl Into<String>, why: impl fmt::Display) -> Self {
        Self::Failed {
            what: what.into(),
            why: why.to_string(),
            next: TRY_AGAIN.to_owned(),
        }
    }
}

impl Error {
    /// The same, to complete "because …", and what to do in whole sentences.
    pub(crate) fn because(self) -> (String, String) {
        match self {
            Self::Failed { what, why, next } => {
                (format!("the daemon could not {what}: {why}"), next)
            }
            Self::StorageUnavailable(Unavailable { why, next }) => (why, next),
            error => {
                let why = error.to_string().trim_end_matches('.').to_owned();
                (why, "The daemon's log says what went wrong.".to_owned())
            }
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotRoot => f.write_str(
                "Could not start the daemon, because it was not started as root. It needs root \
                 to run each runner under its own account. Run `sudo fartlek daemon run`, or \
                 try Fartlek on a pretend machine with `fartlek daemon run --simulate`.",
            ),
            Self::AlreadyRunning { holds, pid } => {
                write!(
                    f,
                    "Could not start the daemon, because another one is already running"
                )?;
                match pid {
                    Some(pid) => write!(
                        f,
                        " as process {pid}. It holds {holds:?}. Use that one, or stop it with \
                         `kill {pid}` and start the daemon again."
                    ),
                    None => write!(
                        f,
                        ". It holds {holds:?}. Use that one, or stop it and start the daemon \
                         again."
                    ),
                }
            }
            Self::Platform(error @ fartlek_platform::Error::Failed { .. }) => {
                write!(f, "{error} {TRY_AGAIN}")
            }
            Self::Platform(error) => error.fmt(f),
            Self::Store(error @ fartlek_store::Error::Failed { .. }) => {
                write!(f, "{error} {TRY_AGAIN}")
            }
            Self::Store(error) => error.fmt(f),
            Self::StorageUnavailable(Unavailable { why, next }) => {
                write!(f, "Could not use the storage root, because {why}. {next}")
            }
            Self::Failed { what, why, next } => write!(f, "Could not {what}: {why}. {next}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<fartlek_platform::Error> for Error {
    fn from(error: fartlek_platform::Error) -> Self {
        Self::Platform(error)
    }
}

impl From<fartlek_store::Error> for Error {
    fn from(error: fartlek_store::Error) -> Self {
        Self::Store(error)
    }
}

impl From<Unavailable> for Error {
    fn from(unavailable: Unavailable) -> Self {
        Self::StorageUnavailable(unavailable)
    }
}
