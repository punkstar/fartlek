//! The shim: what a runner's service runs (RUN-31).
//!
//! It runs as the runner's account, in the runner's directory. It starts GitHub's runner there
//! as its child, passes signals on to it, and ends when it ends, with the same code.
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

use std::env;
use std::ffi::OsString;
use std::io;
use std::os::unix::process::ExitStatusExt;
use std::process::{ExitStatus, Stdio};

use fartlek_core::runner::{LISTED_IN, RunnerName};
use fartlek_platform::ProcessIds;
use rustix::process::{Signal, getpgrp, getpid, kill_current_process_group, setpgid};
use tokio::process::{Child, Command};
use tokio::signal::unix::{SignalKind, signal};

use crate::programs::RUN;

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
    let ended = runtime.block_on(run_to_the_end(env));
    ended.map(exit_code).map_err(failed)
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

async fn run_to_the_end(env: Vec<(OsString, OsString)>) -> io::Result<ExitStatus> {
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

    let program = env::current_dir()?.join(RUN);
    let mut child = Command::new(program)
        .env_clear()
        .envs(env)
        .stdin(Stdio::null())
        .spawn()?;
    let mut stopping = false;
    loop {
        tokio::select! {
            ended = Child::wait(&mut child) => return ended,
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

/// The same code. A process that a signal ended has none, and gets the one that shells give it.
fn exit_code(ended: ExitStatus) -> u8 {
    let code = ended.code().or(ended.signal().map(|signal| 128 + signal));
    // A code is never more than a byte.
    code.and_then(|code| u8::try_from(code).ok()).unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;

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
