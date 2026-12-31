//! Runners' services, which launchd runs.
//!
//! A service is a property list in the directory that launchd reads at boot. One that is stopped has a
//! name there that launchd passes over. So whether a runner starts at boot is one name in one directory,
//! which changes in one step, and [`list`] has to read only that.
//!
//! One that needs a desktop is not started at boot, but by the daemon, each time its user has signed in. So
//! its property list is in a directory of Fartlek's own, which launchd does not read by itself (GUI-10).
//! Its name says whose session it is for, and it stays when that session ends.
//!
//! Only root may read a property list, because a runner's environment is in it.

use std::ffi::OsString;
use std::fs::{self, DirBuilder, Permissions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

use super::daemon::changeable_by_others;
use super::launchctl::{self, AT_BOOT, Domain, property_list_of};
use crate::launchd::{Loaded, Value, property_list};
use crate::{
    Error, RESTART_DELAY, Result, STOP_GRACE, ServiceName, ServiceSpec, ServiceState, ServiceStatus,
};

const PREFIX: &str = "tech.nickjones.fartlek.runner.";
const STARTED: &str = ".plist";
const STOPPED: &str = ".plist.stopped";

/// Beside the program that the daemon's service runs. Only root can change it and every directory above.
pub const IN_SESSIONS: &str = "/Library/Application Support/Fartlek/sessions";

/// For one in a session, both names are the same.
struct Files {
    domain: Domain,
    label: String,
    started: PathBuf,
    stopped: PathBuf,
}

impl Files {
    /// Those of a service that is there, or of one that starts at boot.
    fn of(name: &ServiceName) -> io::Result<Self> {
        let mut in_sessions = launchctl::files(Path::new(IN_SESSIONS))?.into_iter();
        let session = in_sessions.find_map(|file| {
            let (runner, uid) = in_session(&file)?;
            (runner == *name).then_some(uid)
        });
        Ok(Self::new(name, session))
    }

    fn new(name: &ServiceName, session: Option<u32>) -> Self {
        let label = format!("{PREFIX}{name}");
        let (domain, started, stopped) = match session {
            None => {
                let started = property_list_of(&label);
                let stopped = started.with_file_name(format!("{label}{STOPPED}"));
                (Domain::System, started, stopped)
            }
            Some(uid) => {
                let file = Path::new(IN_SESSIONS).join(format!("{label}.{uid}{STARTED}"));
                (Domain::Session(uid), file.clone(), file)
            }
        };
        Self {
            domain,
            label,
            started,
            stopped,
        }
    }

    /// Gives a property list the other name, which says whether launchd is to start it at boot.
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        if from != to && is_there(from)? {
            fs::rename(from, to)?;
            launchctl::sync(Path::new(AT_BOOT))?;
        }
        Ok(())
    }

    fn are_there(&self) -> io::Result<bool> {
        Ok(is_there(&self.started)? || is_there(&self.stopped)?)
    }
}

/// Which runner a property list in the directory of sessions is for, and whose session.
fn in_session(file: &str) -> Option<(ServiceName, u32)> {
    let (label, uid) = file.strip_suffix(STARTED)?.rsplit_once('.')?;
    let name = label.strip_prefix(PREFIX)?.parse().ok()?;
    Some((name, uid.parse().ok()?))
}

/// Makes the directory of sessions if it is not there, and makes sure that only root can change it.
async fn make_directory() -> io::Result<()> {
    let dir = Path::new(IN_SESSIONS);
    if let Some(path) = changeable_by_others(dir).await? {
        return Err(io::Error::other(format!(
            "others than root can change {path:?}"
        )));
    }
    let mut builder = DirBuilder::new();
    // Every account runs the program that is beside it.
    for (dir, mode) in dir
        .parent()
        .map(|dir| (dir, 0o755))
        .into_iter()
        .chain([(dir, 0o700)])
    {
        match builder.mode(mode).create(dir) {
            Ok(()) => fs::set_permissions(dir, Permissions::from_mode(mode))?,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn is_there(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn failed(verb: &str, name: &ServiceName) -> impl FnOnce(io::Error) -> Error {
    let what = format!("{verb} the service of {name}");
    move |error| Error::Failed {
        what,
        why: error.to_string(),
    }
}

pub async fn create(service: ServiceSpec) -> Result<()> {
    let name = &service.name;
    let known = Files::of(name).map_err(failed("create", name))?;
    let wrong = |why: String| failed("create", name)(io::Error::other(why));
    if status(&known)
        .await
        .map_err(failed("create", name))?
        .is_some()
    {
        return Err(Error::ServiceExists(name.clone()));
    }
    let files = Files::new(name, service.session);
    if service.session.is_some() {
        make_directory().await.map_err(failed("create", name))?;
    }
    let text = describe(&files.label, &service).map_err(wrong)?;
    launchctl::write(&files.stopped, &text, 0o600).map_err(failed("create", name))
}

pub async fn start(name: &ServiceName) -> Result<()> {
    let files = Files::of(name).map_err(failed("start", name))?;
    let status = status(&files).await.map_err(failed("start", name))?;
    match status.map(|status| status.state) {
        None => return Err(Error::NoSuchService(name.clone())),
        Some(ServiceState::Running | ServiceState::Restarting) => return Ok(()),
        Some(ServiceState::Stopped) => {}
    }
    let load = async {
        files.rename(&files.stopped, &files.started)?;
        launchctl::load(files.domain, &files.label, &files.started).await
    };
    load.await.map_err(failed("start", name))
}

pub async fn stop(name: &ServiceName) -> Result<()> {
    let files = Files::of(name).map_err(failed("stop", name))?;
    let known = status(&files).await.map_err(failed("stop", name))?;
    if known.is_none() {
        return Err(Error::NoSuchService(name.clone()));
    }
    unload(&files).await.map_err(failed("stop", name))
}

pub async fn remove(name: &ServiceName) -> Result<()> {
    let files = Files::of(name).map_err(failed("remove", name))?;
    stop(name).await?;
    let deleted =
        launchctl::delete(&files.started).and_then(|()| launchctl::delete(&files.stopped));
    deleted.map_err(failed("remove", name))
}

pub async fn inspect(name: &ServiceName) -> Result<Option<ServiceStatus>> {
    let files = Files::of(name).map_err(failed("look at", name))?;
    status(&files).await.map_err(failed("look at", name))
}

pub fn list() -> Result<Vec<ServiceName>> {
    let files = |dir| {
        launchctl::files(Path::new(dir)).map_err(|error| Error::Failed {
            what: "list the runners' services".to_owned(),
            why: error.to_string(),
        })
    };
    let runner = |file: &String| {
        let label = file.strip_suffix(STOPPED).or(file.strip_suffix(STARTED))?;
        label.strip_prefix(PREFIX)?.parse().ok()
    };
    let mut names: Vec<ServiceName> = files(AT_BOOT)?.iter().filter_map(runner).collect();
    let in_sessions = files(IN_SESSIONS)?;
    names.extend(
        in_sessions
            .iter()
            .filter_map(|file| Some(in_session(file)?.0)),
    );
    names.sort();
    names.dedup();
    Ok(names)
}

/// The name goes first, so that a Mac that loses power now does not start it again.
async fn unload(files: &Files) -> io::Result<()> {
    files.rename(&files.started, &files.stopped)?;
    launchctl::unload(files.domain, &files.label).await
}

/// One that launchd has and that has no file is there too, so that it can be removed.
async fn status(files: &Files) -> io::Result<Option<ServiceStatus>> {
    let loaded = launchctl::look(files.domain, &files.label).await?;
    if loaded.is_none() && !files.are_there()? {
        return Ok(None);
    }
    Ok(Some(match loaded {
        None => ServiceStatus {
            state: ServiceState::Stopped,
            runs: 0,
        },
        Some(Loaded {
            is_running, runs, ..
        }) => ServiceStatus {
            state: if is_running {
                ServiceState::Running
            } else {
                ServiceState::Restarting
            },
            runs,
        },
    }))
}

fn describe(label: &str, service: &ServiceSpec) -> std::result::Result<String, String> {
    let text = |text: &OsString| match text.to_str() {
        Some(text) => Ok(text.to_owned()),
        None => Err(format!(
            "{text:?} is not text, and launchd takes nothing else"
        )),
    };
    let path = |path: &Path| text(&path.as_os_str().to_owned());
    let mut arguments = vec![path(&service.program)?];
    for argument in &service.args {
        arguments.push(text(argument)?);
    }
    let env = service.env.iter();
    let env = env.map(|(name, value)| (name.to_owned(), value.to_owned()));
    let output = path(&service.output)?;
    let mut entries = vec![
        ("Label", Value::Text(label.to_owned())),
        ("ProgramArguments", Value::List(arguments)),
        ("EnvironmentVariables", Value::Texts(env.collect())),
        ("WorkingDirectory", Value::Text(path(&service.working_dir)?)),
        ("StandardOutPath", Value::Text(output.clone())),
        ("StandardErrorPath", Value::Text(output)),
        ("RunAtLoad", Value::Yes),
        ("KeepAlive", Value::Yes),
        ("ThrottleInterval", Value::Number(RESTART_DELAY.as_secs())),
        ("ExitTimeOut", Value::Number(STOP_GRACE.as_secs())),
        // As GitHub's own service for its runner has it.
        ("ProcessType", Value::Text("Interactive".to_owned())),
    ];
    if service.session.is_none() {
        entries.push(("UserName", Value::Text(service.user.clone())));
        // Without a session of its own, a job's default keychain is the system's (spike S-1).
        entries.push(("SessionCreate", Value::Yes));
    }
    property_list(&entries)
}
