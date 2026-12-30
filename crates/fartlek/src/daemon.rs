//! Reaching the daemon, and saying why when it cannot be reached (CLI-13).

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use fartlek_api::daemon::v1::daemon_service_client::DaemonServiceClient;
use fartlek_api::daemon::v1::{Error, GetInfoRequest, GetInfoResponse, Reason};
use fartlek_platform::{OperatingSystem, Platform};
use tonic::transport::Channel;
use tonic::{Code, Status};

use crate::failure::{Exit, Failure};
use crate::output::Output;

/// How long the daemon gets to answer its first call.
const PATIENCE: Duration = Duration::from_secs(5);

const CLIENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// A daemon that answers, and answers this user.
#[derive(Debug)]
pub struct Client {
    pub info: GetInfoResponse,
    /// Give a clone to a generated client's `new`.
    pub channel: Channel,
}

/// Connects to the daemon and asks it who it is. Every command that needs the daemon starts
/// here, so every one of them warns when the versions differ (DMN-61).
///
/// `chosen` is the socket the person named. Without one, it is this machine's own.
pub async fn connect(output: &Output, chosen: Option<&Path>) -> Result<Client, Failure> {
    let socket = Socket::resolve(chosen)?;
    let reason = if socket.chosen {
        "as `--socket` or `FARTLEK_SOCKET` says"
    } else {
        "where this machine's daemon listens"
    };
    output.detail(&format!(
        "Connecting to the daemon at {}, {reason}.",
        socket.path.display()
    ));

    let client = match tokio::time::timeout(PATIENCE, greet(&socket.path)).await {
        Ok(Ok(client)) => client,
        Ok(Err(problem)) => {
            let installed = match socket.chosen {
                true => Installed::Unknown,
                false => installed(&fartlek_platform::native()).await,
            };
            let case = case_for(problem, socket.chosen, installed);
            return Err(unreachable(&case, &socket.path, OperatingSystem::CURRENT));
        }
        Err(_) => {
            let why = format!("it did not answer within {} seconds", PATIENCE.as_secs());
            let case = Case::Other(why);
            return Err(unreachable(&case, &socket.path, OperatingSystem::CURRENT));
        }
    };

    let version = &client.info.version;
    output.detail(&format!("The daemon answered. Its version is {version}."));
    if version != CLIENT_VERSION {
        output.warn(&format!(
            "This is fartlek {CLIENT_VERSION}, but the daemon is {version}. \
             Run `sudo fartlek daemon restart` to bring the daemon up to date."
        ));
    }
    Ok(client)
}

/// Why the daemon says a call failed, if it says so.
pub fn reason(status: &Status) -> Option<Reason> {
    Error::from_status(status).map(|error| error.reason())
}

/// Turns the answer to a call that failed into a failure of the command (DMN-33).
///
/// `what` completes "Could not …". It is used when the daemon itself did not answer.
pub fn failure(what: &str, status: &Status) -> Failure {
    if let Some(error) = Error::from_status(status) {
        return failure_from(error);
    }
    let (exit, why, next) = match status.code() {
        Code::Unimplemented => (
            Exit::CommandFailed,
            "the daemon does not know how, because it is not the same version as this program"
                .to_owned(),
            "Bring it up to date with `sudo fartlek daemon restart`, then run the command again.",
        ),
        // The command got past its first call, so this is new.
        Code::PermissionDenied => (
            Exit::DaemonUnreachable,
            "the daemon does not let this user use it any more".to_owned(),
            "Run the command again. It will say who may.",
        ),
        code => (
            Exit::DaemonUnreachable,
            format!("the connection to the daemon was lost: {code}"),
            "Run the command again when the daemon is running.",
        ),
    };
    Failure {
        exit,
        what: what.to_owned(),
        why,
        next: next.to_owned(),
    }
}

/// The exit code follows the reason. A reason that a newer daemon added is a plain failure,
/// and its sentences still say what happened.
pub fn failure_from(error: Error) -> Failure {
    let exit = match error.reason() {
        Reason::InvalidField => Exit::WrongCommandLine,
        Reason::NoSuchOperation
        | Reason::NoSuchRunner
        | Reason::NoSuchAccount
        | Reason::NoSuchUser => Exit::NoSuchThing,
        // The ones that a flag overrides: for a runner that still runs a job, that is `--now`.
        Reason::UserIsAdministrator | Reason::TimedOut | Reason::RunnerBusy => Exit::Refused,
        Reason::DaemonStopping => Exit::DaemonUnreachable,
        Reason::Unspecified
        | Reason::OperationInProgress
        | Reason::Internal
        | Reason::StepFailed
        | Reason::OutcomeUnknown
        | Reason::SecretLost
        | Reason::UnknownOperation
        | Reason::Replaced
        | Reason::RunnerChanged
        | Reason::FellBehind
        | Reason::AccountInUse
        | Reason::UserIsRoot
        | Reason::UserControlsDaemon
        | Reason::RunnerNotReady => Exit::CommandFailed,
    };
    Failure {
        exit,
        what: error.what,
        why: error.why,
        next: error.next,
    }
}

/// The daemon answered before, and does not answer now.
pub fn no_answer(what: &str, waited: Duration) -> Failure {
    Failure {
        exit: Exit::DaemonUnreachable,
        what: what.to_owned(),
        why: format!(
            "the daemon did not answer within {} seconds",
            waited.as_secs()
        ),
        next: "It may still do it. Look before you run the command again.".to_owned(),
    }
}

struct Socket {
    path: PathBuf,
    chosen: bool,
}

impl Socket {
    fn resolve(chosen: Option<&Path>) -> Result<Self, Failure> {
        if let Some(path) = chosen {
            return Ok(Self {
                path: path.to_owned(),
                chosen: true,
            });
        }
        match fartlek_platform::native().layout.paths() {
            Ok(paths) => Ok(Self {
                path: paths.socket,
                chosen: false,
            }),
            Err(error) => Err(Failure {
                exit: Exit::DaemonUnreachable,
                what: "reach the daemon".to_owned(),
                why: format!("its socket is not known: {}", sentence_part(&error)),
                next: "Name the daemon's socket with `--socket <path>`.".to_owned(),
            }),
        }
    }
}

/// An error's text without its full stop, to go inside a sentence.
fn sentence_part(error: &impl ToString) -> String {
    error.to_string().trim_end_matches('.').to_owned()
}

/// What went wrong before the daemon said who it is.
enum Problem {
    Connecting(std::io::Error),
    Asking(tonic::Status),
}

async fn greet(socket: &Path) -> Result<Client, Problem> {
    let channel = fartlek_api::connect(socket)
        .await
        .map_err(|error| Problem::Connecting(error.source))?;
    let info = DaemonServiceClient::new(channel.clone())
        .get_info(GetInfoRequest {})
        .await
        .map_err(Problem::Asking)?
        .into_inner();
    Ok(Client { info, channel })
}

/// Whether the operating system has the daemon as a service.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Installed {
    Yes,
    No,
    Unknown,
}

async fn installed(platform: &Platform) -> Installed {
    match platform.daemon_service.inspect().await {
        Ok(Some(_)) => Installed::Yes,
        Ok(None) => Installed::No,
        // The daemon cannot be reached either way, and that is what there is to say.
        Err(_) => Installed::Unknown,
    }
}

/// Why the daemon cannot be reached.
#[derive(Debug, PartialEq, Eq)]
enum Case {
    NotInstalled,
    NotRunning,
    /// There is no socket, and nothing can say whether the daemon was ever installed.
    NotRunningMaybeNotInstalled,
    /// Nothing answers on the socket the person named, which is not the service's.
    NothingAtChosenSocket,
    RefusesThisUser,
    /// Completes "because …".
    Other(String),
}

fn case_for(problem: Problem, chosen: bool, installed: Installed) -> Case {
    let error = match problem {
        Problem::Asking(status) if status.code() == Code::PermissionDenied => {
            return Case::RefusesThisUser;
        }
        Problem::Asking(status) => {
            let code = status.code();
            return Case::Other(format!("it answered with an error: {code}"));
        }
        Problem::Connecting(error) => error,
    };
    match (error.kind(), installed) {
        (ErrorKind::PermissionDenied, _) => Case::RefusesThisUser,
        (ErrorKind::NotFound | ErrorKind::ConnectionRefused, _) if chosen => {
            Case::NothingAtChosenSocket
        }
        (ErrorKind::NotFound | ErrorKind::ConnectionRefused, Installed::No) => Case::NotInstalled,
        (ErrorKind::NotFound, Installed::Unknown) => Case::NotRunningMaybeNotInstalled,
        // A socket that nobody listens on was left by a daemon that died.
        (ErrorKind::NotFound | ErrorKind::ConnectionRefused, _) => Case::NotRunning,
        _ => Case::Other(format!("connecting to it failed: {error}")),
    }
}

fn unreachable(case: &Case, socket: &Path, system: OperatingSystem) -> Failure {
    let socket = socket.display();
    let (why, next) = match case {
        Case::NotInstalled => (
            "it is not installed".to_owned(),
            "Install it with `sudo fartlek daemon install`.".to_owned(),
        ),
        Case::NotRunning => (
            format!("it is not running: nothing answers at {socket}"),
            "Start it with `sudo fartlek daemon restart`.".to_owned(),
        ),
        Case::NotRunningMaybeNotInstalled => (
            format!("it is not running: there is no socket at {socket}"),
            "Start it with `sudo fartlek daemon restart`, or, if it was never installed, \
             install it with `sudo fartlek daemon install`."
                .to_owned(),
        ),
        Case::NothingAtChosenSocket => (
            format!("it is not running: nothing answers at {socket}"),
            "That socket was named with `--socket` or `FARTLEK_SOCKET`. Leave both out to \
             reach this machine's own daemon, or start a pretend one with \
             `fartlek daemon run --simulate`."
                .to_owned(),
        ),
        Case::RefusesThisUser => match system.join_control_group() {
            Some(join) => (
                format!(
                    "it refused this user: only members of the `{}` group may use it",
                    system.control_group()
                ),
                format!("Join the group with `{join}`, then sign in again."),
            ),
            // The group is the administrators' own. Nobody is told to join that (CLI-14).
            None => (
                "it refused this user: only administrators of this Mac can use Fartlek".to_owned(),
                "Sign in as an administrator, or ask one to do this.".to_owned(),
            ),
        },
        Case::Other(why) => (
            why.clone(),
            format!(
                "Check that {socket} is the daemon's socket. If it is, run \
                 `sudo fartlek daemon restart`."
            ),
        ),
    };
    Failure {
        exit: Exit::DaemonUnreachable,
        what: "reach the daemon".to_owned(),
        why,
        next,
    }
}

#[cfg(test)]
mod tests {
    use fartlek_platform::fake::{Call, FakePlatform};

    use super::*;

    fn connecting(kind: ErrorKind) -> Problem {
        Problem::Connecting(kind.into())
    }

    #[test]
    fn cli_13_each_case_is_told_apart() {
        use ErrorKind::{ConnectionRefused, NotFound, PermissionDenied};
        let service = |kind, installed| case_for(connecting(kind), false, installed);

        for kind in [NotFound, ConnectionRefused] {
            assert_eq!(service(kind, Installed::No), Case::NotInstalled);
            assert_eq!(service(kind, Installed::Yes), Case::NotRunning);
            for installed in [Installed::Yes, Installed::No, Installed::Unknown] {
                let case = case_for(connecting(kind), true, installed);
                assert_eq!(case, Case::NothingAtChosenSocket);
            }
        }
        assert_eq!(
            service(NotFound, Installed::Unknown),
            Case::NotRunningMaybeNotInstalled
        );
        assert_eq!(
            service(ConnectionRefused, Installed::Unknown),
            Case::NotRunning
        );
        for chosen in [true, false] {
            let refused = connecting(PermissionDenied);
            let case = case_for(refused, chosen, Installed::Yes);
            assert_eq!(case, Case::RefusesThisUser);
            let refused = Problem::Asking(tonic::Status::permission_denied(""));
            let case = case_for(refused, chosen, Installed::Yes);
            assert_eq!(case, Case::RefusesThisUser);
        }
    }

    #[tokio::test]
    async fn cli_13_the_platform_says_whether_the_daemon_is_installed() {
        let dir = tempfile::tempdir().unwrap();
        let fake = FakePlatform::new(dir.path()).unwrap();
        let platform = fake.platform();
        assert_eq!(installed(&platform).await, Installed::No);
        let program = Path::new("/usr/local/bin/fartlek");
        platform.daemon_service.install(program).await.unwrap();
        assert_eq!(installed(&platform).await, Installed::Yes);
        fake.fail_next(Call::InspectDaemon);
        assert_eq!(installed(&platform).await, Installed::Unknown);
    }

    #[test]
    fn cli_14_who_is_refused_is_told_what_fits_the_system() {
        let refused = |system| {
            let socket = Path::new("/path/to/daemon.sock");
            unreachable(&Case::RefusesThisUser, socket, system)
        };
        let mac = refused(OperatingSystem::MacOs);
        assert!(mac.why.contains("only administrators of this Mac"));
        for suggested in ["`", "sudo", "group"] {
            let Failure { why, next, .. } = &mac;
            assert!(!format!("{why} {next}").contains(suggested), "{mac:?}");
        }
        let linux = refused(OperatingSystem::Linux);
        assert!(linux.next.contains("`sudo usermod -aG fartlek $USER`"));
    }

    #[test]
    fn dmn_33_the_exit_code_follows_the_reason_and_not_the_words() {
        let exit = |reason: i32| {
            let error = Error {
                reason,
                what: "do it".to_owned(),
                why: "there is no such thing, invalid, stopping".to_owned(),
                ..Default::default()
            };
            let failure = failure("something else", &error.into_status(Code::Unknown));
            assert_eq!(failure.what, "do it");
            failure.exit
        };
        assert_eq!(exit(Reason::InvalidField.into()), Exit::WrongCommandLine);
        assert_eq!(exit(Reason::NoSuchOperation.into()), Exit::NoSuchThing);
        assert_eq!(exit(Reason::DaemonStopping.into()), Exit::DaemonUnreachable);
        assert_eq!(exit(Reason::UserIsAdministrator.into()), Exit::Refused);
        assert_eq!(exit(Reason::TimedOut.into()), Exit::Refused);
        assert_eq!(exit(Reason::UserIsRoot.into()), Exit::CommandFailed);
        assert_eq!(exit(Reason::SecretLost.into()), Exit::CommandFailed);
        assert_eq!(exit(9_999), Exit::CommandFailed, "from a newer daemon");
    }

    #[test]
    fn cli_13_each_case_says_what_to_run() {
        let cases = [
            Case::NotInstalled,
            Case::NotRunning,
            Case::NotRunningMaybeNotInstalled,
            Case::NothingAtChosenSocket,
            Case::RefusesThisUser,
            Case::Other("it did not answer".to_owned()),
        ];
        let mut page = String::new();
        for system in [OperatingSystem::MacOs, OperatingSystem::Linux] {
            for case in &cases {
                let failure = unreachable(case, Path::new("/path/to/daemon.sock"), system);
                assert_eq!(failure.exit, Exit::DaemonUnreachable);
                let Failure { why, next, .. } = failure;
                page += &format!("{system:?}, {case:?}\n  because {why}.\n  {next}\n\n");
            }
        }
        insta::assert_snapshot!(page);
    }
}
