use std::fmt;

pub type Result<T> = std::result::Result<T, Error>;

/// Why a call to GitHub did not give an answer that can be used. None of these carries a
/// token (GH-7).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// GitHub answered, and the answer is no.
    Refused {
        status: u16,
    },
    /// GitHub answered that something is wrong on its side.
    Broken {
        status: u16,
    },
    TookTooLong,
    /// There was no answer, or one that makes no sense.
    Failed(String),
}

/// Completes "because …".
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused { status } => write!(f, "GitHub refused, with status {status}"),
            Self::Broken { status } => write!(f, "GitHub is having trouble: status {status}"),
            Self::TookTooLong => f.write_str("GitHub took too long to answer"),
            Self::Failed(why) => write!(f, "GitHub could not be asked: {why}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<reqwest::Error> for Error {
    fn from(error: reqwest::Error) -> Self {
        if error.is_timeout() {
            return Self::TookTooLong;
        }
        // reqwest's own text leaves out the reason, which is further in.
        let mut cause: &dyn std::error::Error = &error;
        while let Some(next) = cause.source() {
            cause = next;
        }
        Self::Failed(cause.to_string())
    }
}
