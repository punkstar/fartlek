//! Why a call failed, and how that is told to the caller (DMN-33).

use fartlek_api::daemon::v1::{Error, Reason};
use fartlek_core::Invalid;
use tonic::{Code, Status};

#[derive(Debug)]
pub enum Problem {
    Invalid(Invalid),
    /// Something else is changing the same thing: this operation, or the daemon's upkeep.
    Busy(Option<u64>),
    NoSuchOperation(u64),
    NoSuchRunner,
    Stopping,
    /// The client did not read what it asked for.
    FellBehind,
    Store(fartlek_store::Error),
    /// The daemon is wrong. This never says more, because it cannot know what is safe to say.
    Mistake,
}

impl From<Invalid> for Problem {
    fn from(invalid: Invalid) -> Self {
        Self::Invalid(invalid)
    }
}

impl From<fartlek_store::Error> for Problem {
    fn from(error: fartlek_store::Error) -> Self {
        Self::Store(error)
    }
}

impl Problem {
    /// `what` completes "Could not …".
    pub fn status(self, what: &str) -> Status {
        let mut field = "";
        let mut operation_id = 0;
        let (code, reason, why, next) = match self {
            Self::Invalid(invalid) => {
                field = invalid.field;
                (
                    Code::InvalidArgument,
                    Reason::InvalidField,
                    invalid.why,
                    invalid.next,
                )
            }
            Self::Busy(Some(id)) => {
                operation_id = id;
                (
                    Code::FailedPrecondition,
                    Reason::OperationInProgress,
                    format!("operation {id} is changing the same thing"),
                    format!(
                        "Follow it with `fartlek follow {id}`, and run the command again when \
                         it has finished."
                    ),
                )
            }
            Self::Busy(None) => (
                Code::FailedPrecondition,
                Reason::OperationInProgress,
                "the daemon is putting the same thing in order".to_owned(),
                "Run the command again in a moment.".to_owned(),
            ),
            Self::NoSuchOperation(id) => (
                Code::NotFound,
                Reason::NoSuchOperation,
                format!("there is no operation {id}"),
                "Check the number. A finished operation is deleted after 7 days.".to_owned(),
            ),
            Self::NoSuchRunner => (
                Code::NotFound,
                Reason::NoSuchRunner,
                "this machine has no runner with that name".to_owned(),
                "Run `fartlek ls` to see every runner.".to_owned(),
            ),
            Self::Stopping => (
                Code::Unavailable,
                Reason::DaemonStopping,
                "the daemon is stopping".to_owned(),
                "Run the command again when the daemon has started again.".to_owned(),
            ),
            Self::FellBehind => (
                Code::ResourceExhausted,
                Reason::FellBehind,
                "too many changes were waiting to be read".to_owned(),
                "Ask again, which starts with how things are now.".to_owned(),
            ),
            Self::Store(error) => {
                tracing::error!("{error}");
                (
                    Code::Internal,
                    Reason::Internal,
                    "the daemon could not use its database".to_owned(),
                    "Nothing was changed. The daemon's log says what went wrong.".to_owned(),
                )
            }
            Self::Mistake => (
                Code::Internal,
                Reason::Internal,
                "of a mistake in the daemon".to_owned(),
                "The daemon's log says more. Please report it at \
                 https://github.com/punkstar/fartlek/issues."
                    .to_owned(),
            ),
        };
        Error {
            reason: reason.into(),
            what: what.to_owned(),
            why,
            next,
            field: field.to_owned(),
            operation_id,
        }
        .into_status(code)
    }
}
