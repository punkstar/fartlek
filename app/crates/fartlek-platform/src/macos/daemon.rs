//! The daemon's own service, and the copy of the program that it runs.
//!
//! Its property list says which version the copy is, under a name that launchd passes over. It says so
//! only once the copy is that version for certain.

use std::fs::{self, DirBuilder, Permissions};
use std::io::{self, ErrorKind};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use super::launchctl::{self, Domain, property_list_of};
use super::services;
use crate::daemon_log::DaemonLog;
use crate::installed_copy::InstalledCopy;
use crate::launchd::{Value, property_list};
use crate::{DAEMON_SERVICE, DaemonServiceStatus, Error, Paths, RESTART_DELAY, Result, STOP_GRACE};

const VERSION: &str = "FartlekVersion";

/// Anybody may look at the service, and there is no secret in it.
const MODE: u32 = 0o644;

const LOG_DIR_MODE: u32 = 0o755;

const WRITABLE_BY_OTHERS: u32 = 0o022;

/// What an access control list can allow that changes a file, what is in a directory, or who may do that.
const CHANGES: [&str; 10] = [
    "write",
    "append",
    "add_file",
    "add_subdirectory",
    "delete",
    "delete_child",
    "writeattr",
    "writeextattr",
    "writesecurity",
    "chown",
];

fn failed(verb: &str) -> impl FnOnce(io::Error) -> Error {
    let what = format!("{verb} the daemon's service");
    move |error| Error::Failed {
        what,
        why: error.to_string(),
    }
}

/// Goes from the program up to the root.
pub async fn changeable_by_others(path: &Path) -> io::Result<Option<PathBuf>> {
    for part in path.ancestors() {
        let found = match fs::symlink_metadata(part) {
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            found => found?,
        };
        // The mode of a link says nothing, and it leads somewhere that was not looked at.
        let changeable = found.uid() != 0
            || found.is_symlink()
            || found.mode() & WRITABLE_BY_OTHERS != 0
            || is_opened_by_a_list(part).await?;
        if changeable {
            return Ok(Some(part.to_owned()));
        }
    }
    Ok(None)
}

/// Whether an access control list lets somebody change it, whatever its mode says.
async fn is_opened_by_a_list(path: &Path) -> io::Result<bool> {
    let Some(text) = path.to_str() else {
        return Err(io::Error::other(format!("{path:?} is not text")));
    };
    let (code, said) = launchctl::run("/bin/ls", &["-lden", text]).await?;
    if code != Some(0) {
        return Err(io::Error::other(format!(
            "nobody knows who can change {path:?}"
        )));
    }
    Ok(allows_a_change(&said))
}

/// Reads the entries after the line about the file itself, such as `0: group:staff allow write,delete`.
fn allows_a_change(listed: &str) -> bool {
    let rights = listed
        .lines()
        .skip(1)
        .filter_map(|entry| entry.split_once(" allow "));
    rights
        .flat_map(|(_, rights)| rights.split(','))
        .any(|right| CHANGES.contains(&right.trim()))
}

pub async fn install(paths: &Paths, program: &Path, version: &str) -> Result<()> {
    let list = property_list_of(DAEMON_SERVICE);
    let copy = InstalledCopy::at(paths.daemon_program.clone());
    let install = async {
        for place in [&paths.daemon_program, &list] {
            if let Some(path) = changeable_by_others(place).await? {
                let why = format!("others than root can change {path:?}");
                return Err(io::Error::other(why));
            }
        }
        // All of this can fail without disturbing a daemon that runs.
        let prepared = copy.prepare(program)?;
        if let Some(dir) = paths.daemon_log.as_deref().and_then(Path::parent) {
            make_log_directory(dir)?;
        }
        launchctl::write(&list, &describe(paths, None)?, MODE)?;
        launchctl::unload(Domain::System, DAEMON_SERVICE).await?;
        prepared.put_in_place()?;
        launchctl::write(&list, &describe(paths, Some(version))?, MODE)?;
        launchctl::load(Domain::System, DAEMON_SERVICE, &list).await
    };
    install.await.map_err(failed("install"))
}

/// launchd makes the log's file, and not the directory that it is in.
fn make_log_directory(dir: &Path) -> io::Result<()> {
    match DirBuilder::new().mode(LOG_DIR_MODE).create(dir) {
        // The mode was narrowed by the umask.
        Ok(()) => return fs::set_permissions(dir, Permissions::from_mode(LOG_DIR_MODE)),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    let found = fs::symlink_metadata(dir)?;
    if !found.is_dir() || found.uid() != 0 || found.mode() & WRITABLE_BY_OTHERS != 0 {
        let why = format!("{dir:?} is not a directory that only root can change");
        return Err(io::Error::other(why));
    }
    Ok(())
}

pub async fn restart() -> Result<()> {
    let list = property_list_of(DAEMON_SERVICE);
    if !is_there(&list).map_err(failed("restart"))? {
        return Err(Error::DaemonNotInstalled);
    }
    let restart = async {
        launchctl::unload(Domain::System, DAEMON_SERVICE).await?;
        launchctl::load(Domain::System, DAEMON_SERVICE, &list).await
    };
    restart.await.map_err(failed("restart"))
}

/// The property list stays, so launchd starts it at the next boot.
pub async fn stop() -> Result<()> {
    let stopped = launchctl::unload(Domain::System, DAEMON_SERVICE).await;
    stopped.map_err(failed("stop"))
}

pub async fn remove(paths: &Paths) -> Result<()> {
    let list = property_list_of(DAEMON_SERVICE);
    let removed = async {
        launchctl::unload(Domain::System, DAEMON_SERVICE).await?;
        launchctl::delete(&list)
    };
    removed.await.map_err(failed("remove"))?;
    // Last, so that there is never a service without its program.
    let deleted = async {
        if let Some(path) = changeable_by_others(&paths.daemon_program).await? {
            let why = format!("others than root can change {path:?}, so nothing was deleted there");
            return Err(io::Error::other(why));
        }
        // Nothing is in it, because this is not done while a runner has a service (DMN-14).
        let _ = fs::remove_dir(services::IN_SESSIONS);
        InstalledCopy::at(paths.daemon_program.clone()).remove()?;
        match &paths.daemon_log {
            Some(log) => delete_log(log),
            None => Ok(()),
        }
    };
    deleted.await.map_err(failed("delete the program of"))
}

/// The older files of it go with it (DMN-82), and its directory too, unless somebody keeps something there.
fn delete_log(log: &Path) -> io::Result<()> {
    let unless_missing = |done: io::Result<()>| match done {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        done => done,
    };
    unless_missing(fs::remove_file(log))?;
    DaemonLog::at(log.to_owned()).delete_older()?;
    match log.parent().map(fs::remove_dir) {
        Some(Err(error)) if error.kind() == ErrorKind::DirectoryNotEmpty => Ok(()),
        Some(removed) => unless_missing(removed),
        None => Ok(()),
    }
}

pub async fn inspect() -> Result<Option<DaemonServiceStatus>> {
    inspected().await.map_err(failed("look at"))
}

async fn inspected() -> io::Result<Option<DaemonServiceStatus>> {
    let list = property_list_of(DAEMON_SERVICE);
    if !is_there(&list)? {
        return Ok(None);
    }
    let program = read(&list, "ProgramArguments.0").await?;
    let program = program
        .ok_or_else(|| io::Error::other(format!("{list:?} does not say which program it runs")))?;
    let loaded = launchctl::look(Domain::System, DAEMON_SERVICE).await?;
    Ok(Some(DaemonServiceStatus {
        program: program.into(),
        version: read(&list, VERSION).await?,
        running: loaded.is_some_and(|loaded| loaded.is_running),
    }))
}

fn is_there(path: &Path) -> io::Result<bool> {
    path.try_exists()
}

/// One text of a property list, if it is in there. The file may have been written by something else.
async fn read(list: &Path, key: &str) -> io::Result<Option<String>> {
    let Some(path) = list.to_str() else {
        return Ok(None);
    };
    let args = ["-extract", key, "raw", "-expect", "string", "-o", "-", path];
    let (code, said) = launchctl::run("/usr/bin/plutil", &args).await?;
    Ok((code == Some(0)).then(|| said.trim_end_matches('\n').to_owned()))
}

fn describe(paths: &Paths, version: Option<&str>) -> io::Result<String> {
    let text = |path: &Path| match path.to_str() {
        Some(text) => Ok(text.to_owned()),
        None => Err(io::Error::other(format!("{path:?} is not text"))),
    };
    let program = text(&paths.daemon_program)?;
    let arguments = vec![program, "daemon".to_owned(), "run".to_owned()];
    let mut entries = vec![
        ("Label", Value::Text(DAEMON_SERVICE.to_owned())),
        ("ProgramArguments", Value::List(arguments)),
        ("RunAtLoad", Value::Yes),
        ("KeepAlive", Value::Yes),
        ("ThrottleInterval", Value::Number(RESTART_DELAY.as_secs())),
        ("ExitTimeOut", Value::Number(STOP_GRACE.as_secs())),
        // Without it, launchd holds back a program that nobody is looking at.
        ("ProcessType", Value::Text("Interactive".to_owned())),
    ];
    if let Some(log) = &paths.daemon_log {
        entries.push(("StandardOutPath", Value::Text(text(log)?)));
        entries.push(("StandardErrorPath", Value::Text(text(log)?)));
    }
    if let Some(version) = version {
        entries.push((VERSION, Value::Text(version.to_owned())));
    }
    property_list(&entries).map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dmn_13_an_access_control_list_that_lets_somebody_change_a_directory_is_seen() {
        let file = "drwxr-xr-x+ 5 0  0  160 30 Dec 17:17 /Library/a allow write";
        let list = |entry: &str| format!("{file}\n {entry}\n");
        assert!(!allows_a_change(&list("0: group:everyone deny delete")));
        assert!(!allows_a_change(&list("0: user:ci allow read,execute")));
        assert!(allows_a_change(&list("0: user:ci allow read,write")));
        assert!(allows_a_change(&list(
            "0: user:ci inherited allow add_file"
        )));
        assert!(!allows_a_change(file));
    }
}
