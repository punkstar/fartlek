//! The directories the daemon keeps its files in, and the lock that makes it the only one.

use std::fs::{self, DirBuilder, File, OpenOptions, Permissions, TryLockError};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

use fartlek_platform::{Paths, ProcessIds};

use crate::Error;

/// Others may see the names of what is in it and pass through, because GitHub's runner lists every
/// directory above its own (DMN-12). The files themselves are closed to them.
const STATE_DIR_MODE: u32 = 0o755;

/// Others may look, and the socket's own mode says who may connect.
const SOCKET_DIR_MODE: u32 = 0o755;

pub const LOCK: &str = "daemon.lock";

pub const WRITABLE_BY_OTHERS: u32 = 0o022;

/// Creates the directories for the daemon's files, or makes sure that the ones already there
/// can be trusted.
pub fn prepare_directories(paths: &Paths) -> Result<(), Error> {
    if let Some(parent) = paths.state_dir.parent() {
        require_trusted(parent)?;
    }
    own_directory(&paths.state_dir, STATE_DIR_MODE)?;

    if let Some(socket_dir) = paths.socket.parent() {
        if create(socket_dir, SOCKET_DIR_MODE)? {
            set_mode(socket_dir, SOCKET_DIR_MODE)?;
        }
        require_trusted(socket_dir)?;
    }
    Ok(())
}

/// Makes sure that this is a directory of the daemon's own, with this mode. Its parent has to
/// be one that can be trusted.
pub fn own_directory(path: &Path, mode: u32) -> Result<(), Error> {
    create(path, mode)?;
    // Not `metadata`, which would follow a link to somewhere else.
    let found = fs::symlink_metadata(path)
        .map_err(|error| Error::failed(format!("look at {path:?}"), error))?;
    let why = if !found.is_dir() {
        "it is not a directory"
    } else if found.uid() != ProcessIds::current().uid {
        "it belongs to another user, who could have changed what is in it"
    } else {
        return set_mode(path, mode);
    };
    Err(Error::Failed {
        what: format!("keep Fartlek's files in {path:?}"),
        why: why.to_owned(),
        next: format!(
            "Look at it with `ls -ld {path:?}`, move it away, then start the daemon again."
        ),
    })
}

/// As root, refuses a directory in which somebody else could put a file or a link in place
/// of the daemon's.
fn require_trusted(dir: &Path) -> Result<(), Error> {
    if !ProcessIds::current().is_root() {
        return Ok(());
    }
    let found =
        fs::metadata(dir).map_err(|error| Error::failed(format!("look at {dir:?}"), error))?;
    if found.uid() == 0 && found.mode() & WRITABLE_BY_OTHERS == 0 {
        return Ok(());
    }
    Err(Error::Failed {
        what: format!("use {dir:?} as root"),
        why: "users other than root can change what is in it".to_owned(),
        next: format!(
            "Look at it with `ls -ld {dir:?}`. It must belong to root and be writable only by \
             root."
        ),
    })
}

/// Creates one directory. Returns whether it was missing.
fn create(path: &Path, mode: u32) -> Result<bool, Error> {
    match DirBuilder::new().mode(mode).create(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(Error::failed(format!("create {path:?}"), error)),
    }
}

/// Sets a mode exactly. A mode given when creating something is narrowed by the umask.
fn set_mode(path: &Path, mode: u32) -> Result<(), Error> {
    fs::set_permissions(path, Permissions::from_mode(mode))
        .map_err(|error| Error::failed(format!("set the permissions of {path:?}"), error))
}

/// Held for as long as this is the daemon. The operating system lets go of it when the
/// process ends, however it ends.
pub struct Lock {
    _file: File,
}

impl Lock {
    /// Makes this the only daemon that uses the state directory (DMN-5).
    pub fn take(state_dir: &Path) -> Result<Self, Error> {
        let path = state_dir.join(LOCK);
        let failed = |error: io::Error| Error::failed(format!("lock {path:?}"), error);
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&path)
            .map_err(failed)?;
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                return Err(Error::AlreadyRunning {
                    pid: read_pid(&mut file),
                    holds: path,
                });
            }
            Err(TryLockError::Error(error)) => return Err(failed(error)),
        }
        // Only so that a second daemon can say which process has it. The lock is what counts.
        file.set_len(0)
            .and_then(|()| write!(file, "{}", std::process::id()))
            .map_err(failed)?;
        Ok(Self { _file: file })
    }
}

/// `None` if the other daemon has not written its id yet.
fn read_pid(file: &mut File) -> Option<u32> {
    let mut text = String::new();
    file.take(16).read_to_string(&mut text).ok()?;
    text.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;

    fn mode(path: &Path) -> u32 {
        fs::symlink_metadata(path).unwrap().mode() & 0o7777
    }

    fn paths(dir: &Path) -> Paths {
        Paths {
            state_dir: dir.join("state"),
            socket: dir.join("run/daemon.sock"),
            daemon_log: None,
            daemon_program: dir.join("program/fartlek"),
        }
    }

    #[test]
    fn dmn_12_the_state_directory_lets_others_look_and_pass_through_and_nothing_more() {
        let dir = tempfile::tempdir().unwrap();
        let paths = paths(dir.path());

        prepare_directories(&paths).unwrap();
        assert_eq!(mode(&paths.state_dir), 0o755);
        assert_eq!(
            fs::metadata(&paths.state_dir).unwrap().uid(),
            ProcessIds::current().uid
        );

        // One that was loosened, or closed so that no account could pass, is put right.
        for wrong in [0o777, 0o700, 0o711] {
            set_mode(&paths.state_dir, wrong).unwrap();
            prepare_directories(&paths).unwrap();
            assert_eq!(mode(&paths.state_dir), 0o755);
        }
        assert_eq!(mode(&dir.path().join("run")), 0o755);
    }

    #[test]
    fn dmn_12_a_link_or_a_file_in_place_of_the_state_directory_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let elsewhere = dir.path().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        set_mode(&elsewhere, 0o700).unwrap();
        let link: PathBuf = dir.path().join("link");
        symlink(&elsewhere, &link).unwrap();
        let file = dir.path().join("file");
        fs::write(&file, "").unwrap();

        for path in [link, file] {
            let message = own_directory(&path, STATE_DIR_MODE)
                .unwrap_err()
                .to_string();
            assert!(message.contains("it is not a directory"), "{message}");
        }
        assert_eq!(mode(&elsewhere), 0o700);
    }

    #[test]
    fn dmn_12_the_lock_is_readable_only_by_its_owner() {
        let dir = tempfile::tempdir().unwrap();
        let _lock = Lock::take(dir.path()).unwrap();
        assert_eq!(mode(&dir.path().join(LOCK)), 0o600);
    }

    #[test]
    fn dmn_5_the_lock_is_held_by_one_daemon_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let first = Lock::take(dir.path()).unwrap();

        let Err(Error::AlreadyRunning { pid, .. }) = Lock::take(dir.path()) else {
            panic!("the second daemon was let in");
        };
        assert_eq!(pid, Some(std::process::id()));

        drop(first);
        Lock::take(dir.path()).unwrap();
    }
}
