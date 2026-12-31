use std::fmt;
use std::path::{Path, PathBuf};

use crate::ServiceName;

pub type Result<T> = std::result::Result<T, Error>;

/// Why the operating system could not do what it was asked.
///
/// No variant carries an environment or a program's output, so an error can be logged
/// without leaking a token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// This platform cannot do this yet.
    NotImplemented {
        platform: &'static str,
        /// Completes "cannot … yet".
        what: &'static str,
    },
    NoSuchUser(String),
    /// There is a user with this name already, and Fartlek did not make it.
    UserExists(String),
    /// Something was about to run as root on an account's behalf. Accounts are never root.
    RunsAsRoot(String),
    NoSuchProgram(PathBuf),
    /// A path that must be absolute is not.
    NotAbsolute(PathBuf),
    /// Not usable as a service's name.
    BadServiceName(String),
    NoSuchService(ServiceName),
    ServiceExists(ServiceName),
    /// The daemon has no service of its own.
    DaemonNotInstalled,
    /// The operating system refused or broke.
    Failed {
        /// Completes "Could not …".
        what: String,
        why: String,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotImplemented { platform, what } => write!(
                f,
                "Fartlek cannot {what} on {platform} yet: that part is not implemented. \
                 To try Fartlek on a pretend machine, use `fartlek daemon run --simulate`."
            ),
            Self::NoSuchUser(user) => write!(f, "This machine has no user named {user:?}."),
            Self::UserExists(user) => write!(
                f,
                "This machine already has a user named {user:?}, and Fartlek did not make it."
            ),
            Self::RunsAsRoot(user) => write!(
                f,
                "Refused to run anything as {user:?}, because that user is root. \
                 Runners need an account that is not root."
            ),
            Self::NoSuchProgram(path) => write!(f, "There is no program at {path:?}."),
            Self::NotAbsolute(path) => write!(f, "The path {path:?} is not absolute."),
            Self::BadServiceName(name) => write!(
                f,
                "{name:?} cannot name a service. A name has lower-case letters, digits, \
                 `.`, `_` and `-`, starts with a letter or digit, and has at most \
                 {} characters.",
                ServiceName::MAX_LENGTH
            ),
            Self::NoSuchService(name) => write!(f, "There is no service for {name}."),
            Self::ServiceExists(name) => write!(f, "There is already a service for {name}."),
            Self::DaemonNotInstalled => f.write_str("The daemon is not installed."),
            Self::Failed { what, why } => write!(f, "Could not {what}: {why}."),
        }
    }
}

impl std::error::Error for Error {}

pub(crate) fn require_absolute(path: &Path) -> Result<()> {
    if path.is_absolute() {
        Ok(())
    } else {
        Err(Error::NotAbsolute(path.to_owned()))
    }
}
