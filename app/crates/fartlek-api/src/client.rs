use std::error::Error;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use tonic::transport::{Channel, Endpoint};

/// Connects to the daemon's socket. Give the channel to a generated client's `new`.
///
/// The channel connects again by itself when the daemon has been restarted.
pub async fn connect(socket: &Path) -> Result<Channel, ConnectError> {
    let failed = |source| ConnectError {
        socket: socket.to_owned(),
        source,
    };
    // tonic takes the path as text, and tells an absolute one from a host's name.
    let path = std::path::absolute(socket).map_err(failed)?;
    let path = path.to_str().ok_or_else(|| {
        failed(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the path is not valid UTF-8",
        ))
    })?;
    let endpoint = Endpoint::from_shared(format!("unix://{path}"))
        .map_err(|error| failed(cause_of(&error)))?;
    endpoint
        .connect()
        .await
        .map_err(|error| failed(cause_of(&error)))
}

/// The daemon's socket could not be connected to.
///
/// The source's kind tells the cases apart: `NotFound` means there is no socket,
/// `ConnectionRefused` that no daemon listens on it, and `PermissionDenied` that this user
/// may not open it.
#[derive(Debug)]
pub struct ConnectError {
    pub socket: PathBuf,
    pub source: io::Error,
}

impl fmt::Display for ConnectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Could not connect to Fartlek's daemon at {:?}: {}.",
            self.socket, self.source
        )
    }
}

impl Error for ConnectError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.source)
    }
}

/// Finds the operating system's own error inside tonic's.
fn cause_of(error: &tonic::transport::Error) -> io::Error {
    let mut next: Option<&(dyn Error + 'static)> = Some(error);
    while let Some(error) = next {
        if let Some(found) = error.downcast_ref::<io::Error>() {
            return match found.raw_os_error() {
                Some(code) => io::Error::from_raw_os_error(code),
                None => io::Error::new(found.kind(), found.to_string()),
            };
        }
        next = error.source();
    }
    io::Error::other(error.to_string())
}
