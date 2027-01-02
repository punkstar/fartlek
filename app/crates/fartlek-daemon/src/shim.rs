//! The shim: what a runner's service runs (RUN-31).
//!
//! It runs as the runner's account. It starts GitHub's runner in the runner's directory as its child,
//! passes signals on to it, and ends when it ends, with the same code. The service manager does not
//! start the shim itself there, because it may not be allowed to go there (STO-27).
//!
//! # What it sends when it is told to stop
//!
//! SIGINT, whichever signal it got, and to its whole process group. GitHub's runner is several
//! processes: `run.sh` waits for `run-helper.sh`, and that waits for the listener. A shell that
//! waits does not pass anything on, and SIGTERM would end the shells and leave the listener
//! behind. SIGINT to all of them is what Ctrl-C does in a terminal, which is what the runner is
//! made for: the listener ends its session with GitHub and exits with 0, the worker leaves it to
//! the listener to cancel the job, and each shell ends after what it was waiting for. GitHub's
//! own service wrapper, `runsvc.sh`, turns SIGTERM into SIGINT for the same reason.
//!
//! `run.sh` can do the same by itself if `RUNNER_MANUALLY_TRAP_SIG` is set. The shim does not
//! use that, because every job would see the variable (RUN-33).
//!
//! The runner stays in the shim's process group. So if the shim is killed, the service manager
//! finds what it leaves behind.
//!
//! # What becomes of what the runner prints
//!
//! The shim reads it through a pipe and writes the runner's log (RUN-70). No daemon is needed for
//! that, and none can lose anything by stopping.

use std::env;
use std::ffi::OsString;
use std::io::{self, ErrorKind};
use std::os::fd::OwnedFd;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::{Duration, SystemTime};

use fartlek_core::runner::log::{LOG_IN, RUNNER_IN};
use fartlek_core::runner::{LISTED_IN, RunnerName};
use fartlek_platform::ProcessIds;
use rustix::io::Errno;
use rustix::process::{Signal, getpgrp, getpid, kill_current_process_group, setpgid};
use tokio::net::unix::pipe::Receiver;
use tokio::process::{Child, Command};
use tokio::signal::unix::{SignalKind, signal};
use tokio::time::Instant;

use crate::logs::Writer;
use crate::programs::RUN;

/// How much is read of what the runner prints before it is written down.
const AT_ONCE: usize = 64 * 1024;

/// How long a line may be without its end before the beginning is written down.
const PAUSE: Duration = Duration::from_millis(500);

/// More than any system keeps in a pipe. What comes after the runner's end, and after this much, is
/// from something that it left behind and that does not stop printing.
const LAST_WORDS: usize = 1024 * 1024;

/// Why the runner was not started.
#[derive(Debug, PartialEq, Eq)]
pub struct NotStarted {
    /// Completes "because …".
    pub why: String,
    /// Whole sentences.
    pub next: String,
}

/// Runs GitHub's runner to its end. Returns the code that this process has to exit with.
pub fn run(name: &str) -> Result<u8, NotStarted> {
    let name = RunnerName::parse(name).map_err(|invalid| NotStarted {
        why: invalid.why,
        next: invalid.next,
    })?;
    refuse_root(ProcessIds::current())?;
    let env = runner_environment(&name, env::vars_os())?;
    let mut log = open_log(&name)?;
    let failed = |error: io::Error| NotStarted {
        why: format!("GitHub's runner could not be started: {error}"),
        next: format!(
            "If its files are damaged, run `fartlek repair {name}`. It is started again by itself."
        ),
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(failed)?;
    let ended = runtime.block_on(run_to_the_end(env, &mut log));
    ended.map(exit_code).map_err(|error| {
        let NotStarted { why, next } = failed(error);
        // What this says itself goes to the service manager, where a person does not look first.
        let said = format!("Could not run the runner `{name}`, because {why}. {next}\n");
        log.take(said.as_bytes(), SystemTime::now());
        NotStarted { why, next }
    })
}

/// A runner does not run without a log: nobody could tell what it does.
fn open_log(name: &RunnerName) -> Result<Writer, NotStarted> {
    let dir = env::var_os(LOG_IN).unwrap_or_default();
    Writer::open(Path::new(&dir)).map_err(|error| NotStarted {
        why: format!("its log in {dir:?} cannot be written: {error}"),
        next: format!(
            "Stop it and start it again with `fartlek start {name}`, which puts the log in order."
        ),
    })
}

/// Everything the runner starts has the shim's rights, so those are never root's.
fn refuse_root(ids: ProcessIds) -> Result<(), NotStarted> {
    if !ids.is_root() {
        return Ok(());
    }
    Err(NotStarted {
        why: "jobs would run as root, which Fartlek never allows".to_owned(),
        next: "Do not run this yourself. `fartlek start <name>` starts a runner as its account."
            .to_owned(),
    })
}

/// Of this process's environment, what the daemon meant for the runner. The rest is the service
/// manager's.
fn runner_environment(
    name: &RunnerName,
    all: impl Iterator<Item = (OsString, OsString)>,
) -> Result<Vec<(OsString, OsString)>, NotStarted> {
    let all: Vec<_> = all.collect();
    let listed = all.iter().find(|(name, _)| name == LISTED_IN);
    let listed = listed.and_then(|(_, names)| names.to_str());
    let listed: Vec<_> = listed
        .ok_or_else(|| NotStarted {
            why: "only a runner's service can run this".to_owned(),
            next: format!("Start the runner with `fartlek start {name}`."),
        })?
        .split(',')
        .collect();
    let ours =
        |(name, _): &(OsString, OsString)| name.to_str().is_some_and(|n| listed.contains(&n));
    Ok(all
        .iter()
        .filter(|variable| ours(variable))
        .cloned()
        .collect())
}

async fn run_to_the_end(
    env: Vec<(OsString, OsString)>,
    log: &mut Writer,
) -> io::Result<ExitStatus> {
    // Whoever is in its group gets its signals, so it has to be a group of its own. A service
    // manager has seen to that already.
    if getpgrp() != getpid() {
        setpgid(None, None)?;
    }
    // Before there is a child, so that no signal is lost.
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    let mut hang_up = signal(SignalKind::hangup())?;
    let mut quit = signal(SignalKind::quit())?;

    let (mut printed, mut child) = start(env)?;
    let mut buffer = vec![0; AT_ONCE];
    let mut stopping = false;
    // When the beginning of a line has waited long enough for its end.
    let mut due = None;
    loop {
        if log.holds() {
            due.get_or_insert_with(|| Instant::now() + PAUSE);
        } else {
            due = None;
        }
        tokio::select! {
            ended = Child::wait(&mut child) => {
                drain(printed.as_ref(), &mut buffer, log);
                log.finish(SystemTime::now());
                return ended;
            }
            () = readable(printed.as_ref()) => {
                if let Some(length) = read(&mut printed, &mut buffer) {
                    log.take(&buffer[..length], SystemTime::now());
                }
                continue;
            }
            () = tokio::time::sleep_until(due.unwrap_or_else(Instant::now)), if due.is_some() => {
                log.pause(SystemTime::now());
                continue;
            }
            _ = terminate.recv() => {}
            _ = hang_up.recv() => {}
            _ = quit.recv() => {}
            // It is in the group too, so the first one that it sends comes back.
            _ = interrupt.recv() => if stopping { continue },
        }
        stopping = true;
        kill_current_process_group(Signal::INT)?;
    }
}

/// Starts the runner. Also returns the end of the pipe that all it prints comes out of, in the order
/// in which it was printed.
fn start(env: Vec<(OsString, OsString)>) -> io::Result<(Option<Receiver>, Child)> {
    let (printed, prints) = io::pipe()?;
    // An older daemon's service does not say where, and starts there itself.
    let dir = match env::var_os(RUNNER_IN) {
        Some(dir) => PathBuf::from(dir),
        None => env::current_dir()?,
    };
    let child = Command::new(dir.join(RUN))
        .current_dir(dir)
        .env_clear()
        .envs(env)
        .stdin(Stdio::null())
        .stdout(prints.try_clone()?)
        .stderr(prints)
        .spawn()?;
    let printed = Receiver::from_owned_fd(OwnedFd::from(printed))?;
    Ok((Some(printed), child))
}

/// Waits until there is something to read, or for ever if there never will be.
async fn readable(printed: Option<&Receiver>) {
    match printed {
        // If waiting does not work, reading says why.
        Some(printed) => _ = printed.readable().await,
        None => std::future::pending().await,
    }
}

/// Reads what is there. `None` if that is nothing. Once nobody can print any more, `printed` is
/// `None` too.
fn read(printed: &mut Option<Receiver>, buffer: &mut [u8]) -> Option<usize> {
    loop {
        match printed.as_ref()?.try_read(buffer) {
            Ok(length) if length > 0 => return Some(length),
            Err(error) if error.kind() == ErrorKind::WouldBlock => return None,
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Ok(_) | Err(_) => *printed = None,
        }
    }
}

/// Writes down what the runner printed before it ended, and waits for nothing more, because what it
/// left behind may print for ever.
///
/// It asks the system itself, and not [`Receiver::try_read`]. That says that nothing is there until
/// Tokio has heard of it, and on macOS Tokio can hear first that the runner has ended.
fn drain(printed: Option<&Receiver>, buffer: &mut [u8], log: &mut Writer) {
    let Some(printed) = printed else { return };
    let mut left = LAST_WORDS;
    while left > 0 {
        // This does not wait, because a `Receiver` never blocks.
        match rustix::io::read(printed, &mut *buffer) {
            Ok(length) if length > 0 => {
                log.take(&buffer[..length], SystemTime::now());
                left = left.saturating_sub(length);
            }
            Err(Errno::INTR) => {}
            Ok(_) | Err(_) => return,
        }
    }
}

/// The same code. A process that a signal ended has none, and gets the one that shells give it.
fn exit_code(ended: ExitStatus) -> u8 {
    let code = ended.code().or(ended.signal().map(|signal| 128 + signal));
    // A code is never more than a byte.
    code.and_then(|code| u8::try_from(code).ok()).unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Write;

    use fartlek_core::runner::log::file_names;

    use super::*;

    /// Nothing is awaited between the printing and the reading, so Tokio cannot have heard of it. That
    /// is how it can be on a Mac when the runner has ended.
    #[tokio::test]
    async fn run_70_the_last_words_are_written_down_before_tokio_has_heard_of_them() {
        let dir = tempfile::tempdir().unwrap();
        for file in file_names() {
            fs::write(dir.path().join(file), "").unwrap();
        }
        let mut log = Writer::open(dir.path()).unwrap();
        let (printed, mut prints) = io::pipe().unwrap();
        let printed = Receiver::from_owned_fd(OwnedFd::from(printed)).unwrap();
        // It stays open, as when a job left something behind. Nobody waits for that.
        prints
            .write_all(b"Exiting...\nExiting runner...\n")
            .unwrap();
        // So small that one read does not get it all.
        drain(Some(&printed), &mut [0; 8], &mut log);
        log.finish(SystemTime::now());
        let logged = file_names().map(|file| fs::read_to_string(dir.path().join(file)).unwrap());
        let logged: String = logged.collect();
        assert!(logged.contains("Exiting...\n"), "{logged}");
        assert!(logged.ends_with("Exiting runner...\n"), "{logged}");
    }

    #[test]
    fn run_31_it_refuses_to_be_root() {
        let ids = |uid| ProcessIds { uid, gid: 0 };
        let refused = refuse_root(ids(0)).unwrap_err();
        assert!(refused.why.contains("root"), "{refused:?}");
        assert_eq!(refuse_root(ids(501)), Ok(()));
    }

    #[test]
    fn run_33_only_what_the_daemon_listed_is_passed_on() {
        let web = RunnerName::parse("web").unwrap();
        let given = |env: &[(&str, &str)]| {
            let env = env.iter().map(|(name, value)| (name.into(), value.into()));
            runner_environment(&web, env.collect::<Vec<_>>().into_iter())
        };
        let passed_on = given(&[
            ("XPC_SERVICE_NAME", "web"),
            ("A", "1"),
            ("PATH", "/bin"),
            (LISTED_IN, "A,PATH,ABSENT"),
        ]);
        let expected = [("A", "1"), ("PATH", "/bin")];
        let expected = expected.map(|(name, value)| (name.into(), value.into()));
        assert_eq!(passed_on, Ok(expected.to_vec()));
        let by_hand = given(&[("PATH", "/bin")]).unwrap_err();
        assert!(by_hand.next.contains("`fartlek start web`"), "{by_hand:?}");
    }

    #[test]
    fn run_31_it_ends_with_the_runner_s_code() {
        let ended = |status| exit_code(ExitStatus::from_raw(status));
        assert_eq!(ended(0), 0);
        assert_eq!(ended(7 << 8), 7);
        assert_eq!(ended(9), 137, "it was killed");
    }
}
