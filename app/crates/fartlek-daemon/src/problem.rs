//! Why a call failed, and how that is told to the caller (DMN-33).

use fartlek_api::daemon::v1::{Error, Reason};
use fartlek_core::Invalid;
use fartlek_core::account::{AccountName, Refusal, Refused, UserName, in_use};
use fartlek_core::runner::{RemovalRefused, RepairRefused, RunnerName};
use fartlek_core::storage::{self, Unavailable, Unsuitable};
use tonic::{Code, Status};

use crate::accounts::Unusable;
use crate::hub::Hub;

#[derive(Debug)]
pub enum Problem {
    Invalid(Invalid),
    /// Something else is changing the same thing: this operation, or the daemon's upkeep.
    Busy(Option<u64>),
    NoSuchOperation(u64),
    NoSuchRunner,
    /// The runner is not registered, or is being removed.
    NotReady {
        why: String,
        next: String,
    },
    /// The runner runs a job.
    RunnerBusy {
        why: String,
        next: String,
    },
    /// The runner was registered again since the caller looked.
    RunnerChanged,
    NoSuchAccount,
    /// The account is half created or half deleted.
    AccountNotReady {
        why: String,
        next: String,
    },
    /// The account is managed, and what was asked for is for one that is not, or the other way
    /// round.
    OtherAccountKind {
        why: String,
        next: String,
    },
    /// The operating system has this user already, and Fartlek did not make it.
    UserExists(UserName),
    /// These runners use the account.
    AccountInUse(Vec<RunnerName>),
    /// The operating system has no such user.
    NoSuchUser(UserName),
    /// The user of an account does not exist any more.
    UserGone(UserName),
    /// The user may not be an account.
    Refused(Refusal),
    /// The volume cannot hold the storage root.
    UnsuitableVolume(Unsuitable),
    /// These have their files in the storage root, so it cannot become another.
    StorageInUse {
        runners: Vec<RunnerName>,
        accounts: Vec<AccountName>,
    },
    /// The storage root is not there now.
    StorageUnavailable(Unavailable),
    /// Files were to be left where they are because their volume is lost, and it is there. This is the
    /// command that deletes them too.
    StorageAvailable(String),
    /// The daemon cannot listen at an address.
    AddressUnavailable {
        why: String,
        next: String,
    },
    /// There is nothing of this kind to accept (ACC-48).
    NoSuchFinding,
    /// There is more to a finding than the caller saw (ACC-50).
    FindingChanged,
    /// A directory of the daemon's own could not be made or used.
    Files(crate::Error),
    Stopping,
    /// The client did not read what it asked for.
    FellBehind,
    Store(fartlek_store::Error),
    Platform(fartlek_platform::Error),
    /// A runner's log could not be read.
    Log(std::io::Error),
    /// The daemon is wrong. This never says more, because it cannot know what is safe to say.
    Mistake,
}

impl From<Unusable> for Problem {
    fn from(unusable: Unusable) -> Self {
        match unusable {
            Unusable::NoSuchAccount => Self::NoSuchAccount,
            Unusable::NotReady { why, next } => Self::AccountNotReady { why, next },
            Unusable::UserGone(user) => Self::UserGone(user),
            Unusable::Refused(refusal) => Self::Refused(refusal),
            Unusable::Platform(error) => Self::Platform(error),
        }
    }
}

impl From<RemovalRefused> for Problem {
    fn from(refused: RemovalRefused) -> Self {
        match refused {
            RemovalRefused::Busy { why, next } => Self::RunnerBusy { why, next },
            RemovalRefused::RegisteredAgain => Self::RunnerChanged,
        }
    }
}

impl From<RepairRefused> for Problem {
    fn from(refused: RepairRefused) -> Self {
        match refused {
            RepairRefused::NotReady { why, next } => Self::NotReady { why, next },
            RepairRefused::Busy { why, next } => Self::RunnerBusy { why, next },
        }
    }
}

impl From<Unavailable> for Problem {
    fn from(unavailable: Unavailable) -> Self {
        Self::StorageUnavailable(Unavailable {
            why: unavailable.why,
            next: format!("{} Once it is, run the command again.", unavailable.next),
        })
    }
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

impl From<fartlek_platform::Error> for Problem {
    fn from(error: fartlek_platform::Error) -> Self {
        Self::Platform(error)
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
            Self::NotReady { why, next } => {
                (Code::FailedPrecondition, Reason::RunnerNotReady, why, next)
            }
            Self::RunnerBusy { why, next } => {
                (Code::FailedPrecondition, Reason::RunnerBusy, why, next)
            }
            Self::RunnerChanged => (
                Code::FailedPrecondition,
                Reason::RunnerChanged,
                "it was registered with GitHub again in the meantime".to_owned(),
                "Run the command again, which looks at it anew.".to_owned(),
            ),
            Self::NoSuchAccount => (
                Code::NotFound,
                Reason::NoSuchAccount,
                "this machine has no account with that name".to_owned(),
                "Run `fartlek account ls` to see every account, or create one with \
                 `fartlek account create <name>`."
                    .to_owned(),
            ),
            Self::AccountNotReady { why, next } => {
                (Code::FailedPrecondition, Reason::AccountNotReady, why, next)
            }
            Self::OtherAccountKind { why, next } => {
                let code = Code::FailedPrecondition;
                (code, Reason::OtherAccountKind, why, next)
            }
            Self::UserExists(user) => (
                Code::FailedPrecondition,
                Reason::UserExists,
                format!(
                    "this machine already has a user called `{user}`, and Fartlek did not make it"
                ),
                format!(
                    "Choose another name for the account. If the user is to be an account as it \
                     is, run `fartlek account adopt <name> --user {user}`."
                ),
            ),
            Self::AccountInUse(runners) => {
                let (why, next) = in_use(&runners);
                (Code::FailedPrecondition, Reason::AccountInUse, why, next)
            }
            Self::NoSuchUser(user) => (
                Code::NotFound,
                Reason::NoSuchUser,
                format!("this machine has no user called `{user}`"),
                "Check the name. Adopting never creates a user. To have one made, run \
                 `fartlek account create <name>`."
                    .to_owned(),
            ),
            Self::UserGone(user) => {
                let (why, next) = user_gone(&user);
                (Code::NotFound, Reason::NoSuchUser, why, next)
            }
            Self::Refused(Refusal { reason, why, next }) => {
                let reason = match reason {
                    Refused::Root => Reason::UserIsRoot,
                    Refused::Administrator => Reason::UserIsAdministrator,
                    Refused::ControlsDaemon => Reason::UserControlsDaemon,
                };
                (Code::FailedPrecondition, reason, why, next)
            }
            Self::UnsuitableVolume(Unsuitable { why, next }) => {
                let code = Code::FailedPrecondition;
                (code, Reason::UnsuitableVolume, why, next)
            }
            Self::StorageInUse { runners, accounts } => {
                let (why, next) = storage::in_use(&runners, &accounts);
                (Code::FailedPrecondition, Reason::StorageInUse, why, next)
            }
            Self::StorageUnavailable(Unavailable { why, next }) => {
                let code = Code::FailedPrecondition;
                (code, Reason::StorageUnavailable, why, next)
            }
            Self::StorageAvailable(command) => (
                Code::FailedPrecondition,
                Reason::StorageAvailable,
                "Fartlek's storage root is there, so nothing has to be left behind".to_owned(),
                format!("Run `{command}`, which deletes the files too."),
            ),
            Self::AddressUnavailable { why, next } => {
                let code = Code::FailedPrecondition;
                (code, Reason::AddressUnavailable, why, next)
            }
            Self::NoSuchFinding => (
                Code::NotFound,
                Reason::NoSuchFinding,
                "there is no such finding about that account now".to_owned(),
                "Run `fartlek doctor` to see what there is.".to_owned(),
            ),
            Self::FindingChanged => (
                Code::FailedPrecondition,
                Reason::FindingChanged,
                "there is more to it now than you saw".to_owned(),
                "Run `fartlek doctor`, which looks again, and accept it if it is still fine."
                    .to_owned(),
            ),
            Self::Files(error) => {
                tracing::error!("{error}");
                let (why, next) = error.because();
                (Code::Internal, Reason::Internal, why, next)
            }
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
            Self::Platform(error) => {
                tracing::error!("{error}");
                let why = match error {
                    fartlek_platform::Error::Failed { what, why } => {
                        format!("the daemon could not {what}: {}", why.trim_end_matches('.'))
                    }
                    _ => "the operating system did not answer the daemon".to_owned(),
                };
                let next = "Nothing was changed. Try again. If it goes on, `fartlek doctor` says \
                            what is wrong with this machine.";
                (Code::Internal, Reason::Internal, why, next.to_owned())
            }
            Self::Log(error) => {
                tracing::error!("Could not {what}: {error}.");
                (
                    Code::Internal,
                    Reason::Internal,
                    "the daemon could not read the log's files".to_owned(),
                    "The daemon's log says what went wrong.".to_owned(),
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

impl Problem {
    /// The same for what has a way out if the volume never comes back, which `if_lost` says in whole
    /// sentences (STO-26).
    pub fn or_if_lost(self, if_lost: &str) -> Self {
        match self {
            Self::StorageUnavailable(Unavailable { why, next }) => {
                let next = format!("{next} {if_lost}");
                Self::StorageUnavailable(Unavailable { why, next })
            }
            other => other,
        }
    }

    /// What to say when a runner cannot be added because its account is not ready.
    pub fn account_not_ready(hub: &Hub, account: &AccountName) -> Self {
        let known = hub.account(account);
        match known.map(|known| known.account.check_ready()) {
            Some(Err((why, next))) => Self::AccountNotReady { why, next },
            // It has changed since.
            _ => Self::Busy(None),
        }
    }
}

/// What to say when an account's user does not exist any more: why, and what to do.
pub fn user_gone(user: &UserName) -> (String, String) {
    (
        format!("the account's user `{user}` does not exist any more"),
        "Create that user again, or use another account. `fartlek account ls` shows them all."
            .to_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_10_what_the_system_refused_is_said() {
        let problem = Problem::Platform(fartlek_platform::Error::Failed {
            what: "find out who is signed in".to_owned(),
            why: "`launchctl print` said: no.".to_owned(),
        });
        let status = problem.status("add the runner `mac`");
        assert_eq!(
            status.message(),
            "Could not add the runner `mac`, because the daemon could not find out who is signed in: \
             `launchctl print` said: no. Nothing was changed. Try again. If it goes on, `fartlek doctor` \
             says what is wrong with this machine."
        );
    }
}
