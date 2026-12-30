//! Running a program as an account, or under a bare user id.
//!
//! The process gives up root's rights between being made and becoming the program, and enters its
//! working directory after that. So root runs nothing that an account could have written, and follows no
//! path that leads through an account's directory.

use std::ffi::{CString, c_int};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use libc::gid_t;
use rustix::io::Errno;
use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, kill_process_group, waitid};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{ChildStderr, ChildStdout};
use tokio::time::timeout;

use super::accounts;
use crate::{Command, Error, MOST_OUTPUT, Output, Result, RunAs, User};

/// How many groups a process can be given at most (`NGROUPS_MAX`).
const MOST_GROUPS: usize = 16;

/// The system's group for nobody.
const NOBODY: &str = "nobody";

/// How long what a program printed is waited for once it has ended. Something it left running in a
/// session of its own may never close its output.
const LAST_WORDS: Duration = Duration::from_secs(1);

/// Whose rights a process gets.
struct Rights {
    uid: u32,
    gid: gid_t,
    groups: Vec<gid_t>,
}

/// A process and all that is in its group. The group has the number of the process, and nothing else can
/// get that number for as long as nobody has asked how the process ended.
struct Group {
    leader: Pid,
    /// Whether somebody has.
    is_gone: Mutex<bool>,
}

/// Kills the group if it is still there when this is dropped.
struct KillOnDrop(Arc<Group>);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let is_gone = self.0.is_gone.lock();
        if !*is_gone.unwrap_or_else(PoisonError::into_inner) {
            self.0.kill();
        }
    }
}

impl Group {
    fn kill(&self) {
        // It fails if nothing is left that could be killed.
        let _ = kill_process_group(self.leader, Signal::KILL);
    }

    /// Waits for the process, and kills what it left behind in its group.
    fn wait(&self, mut child: Child) -> io::Result<ExitStatus> {
        // It has ended, and still has its number.
        let look = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT;
        loop {
            match waitid(WaitId::Pid(self.leader), look) {
                Err(Errno::INTR) => {}
                Err(error) => return Err(error.into()),
                Ok(_) => break,
            }
        }
        let mut is_gone = self.is_gone.lock().unwrap_or_else(PoisonError::into_inner);
        self.kill();
        let status = child.wait()?;
        *is_gone = true;
        Ok(status)
    }
}

pub async fn run(command: Command) -> Result<Output> {
    command.check()?;
    let rights = rights(&command.user).await?;
    let failed = |error: io::Error| Error::Failed {
        what: format!("run {:?} as {}", command.program, command.user),
        why: error.to_string(),
    };
    let mut child = start(&command, rights).map_err(|error| match error.kind() {
        // Not the working directory, which says something else.
        io::ErrorKind::NotFound => Error::NoSuchProgram(command.program.clone()),
        _ => failed(error),
    })?;
    let leader = Pid::from_child(&child);
    let group = Arc::new(Group {
        leader,
        is_gone: Mutex::new(false),
    });
    let _kill = KillOnDrop(group.clone());
    let pipes = (child.stdout.take(), child.stderr.take());
    let (Some(stdout), Some(stderr)) = pipes else {
        return Err(failed(io::Error::other("it has no output")));
    };
    let stdout = ChildStdout::from_std(stdout).map_err(failed)?;
    let stderr = ChildStderr::from_std(stderr).map_err(failed)?;
    let (mut said, mut complained) = (vec![], vec![]);
    let status = {
        let reading =
            async { tokio::join!(read(stdout, &mut said), read(stderr, &mut complained)) };
        tokio::pin!(reading);
        let waiting = tokio::task::spawn_blocking(move || group.wait(child));
        tokio::pin!(waiting);
        let mut has_read = false;
        let ended = loop {
            tokio::select! {
                ended = &mut waiting => break ended,
                _ = &mut reading, if !has_read => has_read = true,
            }
        };
        if !has_read {
            let _ = timeout(LAST_WORDS, reading).await;
        }
        ended
    };
    let status = status.map_err(io::Error::other).and_then(|status| status);
    let status = status.map_err(failed)?;
    Ok(Output {
        code: status.signal().map_or(status.code(), |_| None),
        stdout: said,
        stderr: complained,
    })
}

fn start(command: &Command, rights: Rights) -> io::Result<Child> {
    let working_dir = CString::new(command.working_dir.as_os_str().as_bytes())?;
    let mut process = std::process::Command::new(&command.program);
    process
        .args(&command.args)
        .env_clear()
        .envs(command.env.iter())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let become_the_account = move || {
        let count = c_int::try_from(rights.groups.len()).unwrap_or(0);
        // SAFETY: `count` is how many groups there are, and `working_dir` ends with a zero. The groups
        // go first and the user last, because after that it may change neither.
        let entered = unsafe {
            if libc::setgroups(count, rights.groups.as_ptr()) != 0
                || libc::setgid(rights.gid) != 0
                || libc::setuid(rights.uid) != 0
            {
                return Err(io::Error::last_os_error());
            }
            libc::umask(0o022);
            libc::chdir(working_dir.as_ptr())
        };
        if entered == 0 {
            return Ok(());
        }
        // Only what is said about the program may say that there is none.
        match io::Error::last_os_error() {
            error if error.raw_os_error() == Some(libc::ENOENT) => {
                Err(io::Error::from_raw_os_error(libc::ENOTDIR))
            }
            error => Err(error),
        }
    };
    // SAFETY: this runs in the new process, where only what is safe in a signal handler may be called.
    // It makes system calls and nothing else. What it needs was made before, and no error it returns
    // takes memory.
    unsafe { process.pre_exec(become_the_account) };
    process.spawn()
}

/// Keeps the end of it, up to [`MOST_OUTPUT`].
async fn read(mut from: impl AsyncRead + Unpin, kept: &mut Vec<u8>) {
    let mut buffer = vec![0; 8 * 1024];
    // A pipe that breaks has said all it will.
    while let Ok(count @ 1..) = from.read(&mut buffer).await {
        kept.extend_from_slice(&buffer[..count]);
        let too_many = kept.len().saturating_sub(MOST_OUTPUT);
        kept.drain(..too_many);
    }
}

async fn rights(user: &RunAs) -> Result<Rights> {
    match user {
        RunAs::User(name) => {
            let asked = name.clone();
            let user = accounts::ask(move || accounts::user(&asked)).await?;
            let user = user.ok_or_else(|| Error::NoSuchUser(name.clone()))?;
            if user.is_root() {
                return Err(Error::RunsAsRoot(user.name));
            }
            let (uid, gid) = (user.uid, user.gid);
            let groups = accounts::ask(move || groups(&user)).await?;
            Ok(Rights { uid, gid, groups })
        }
        RunAs::Id(0) => Err(Error::RunsAsRoot(user.to_string())),
        RunAs::Id(uid) => {
            let gid = accounts::ask(|| accounts::group_id(NOBODY)).await?;
            Ok(Rights {
                uid: *uid,
                gid,
                groups: vec![gid],
            })
        }
    }
}

/// The groups that a process of this user gets, its primary one first. A process cannot be in more
/// than [`MOST_GROUPS`]. A user who is in more gets fewer rights by it, and never more.
fn groups(user: &User) -> io::Result<Vec<gid_t>> {
    let name = CString::new(user.name.as_str())?;
    let mut size = 64;
    loop {
        let mut groups: Vec<c_int> = vec![0; size];
        let mut count = c_int::try_from(size).map_err(io::Error::other)?;
        // SAFETY: `name` ends with a zero, and `count` says how many `groups` has room for.
        let fitted = unsafe {
            libc::getgrouplist(
                name.as_ptr(),
                user.gid.cast_signed(),
                groups.as_mut_ptr(),
                &raw mut count,
            )
        };
        if fitted == -1 && size < 4096 {
            size *= 4;
            continue;
        }
        groups.truncate(usize::try_from(count).unwrap_or_default());
        let others = groups.into_iter().map(c_int::cast_unsigned);
        let mut all = vec![user.gid];
        for gid in others {
            if !all.contains(&gid) {
                all.push(gid);
            }
        }
        all.truncate(MOST_GROUPS);
        return Ok(all);
    }
}
