//! Runners' services, which launchd runs.
//!
//! A service is a property list in the directory that launchd reads at boot. One that is stopped has a
//! name there that launchd passes over. So whether a runner starts at boot is one name in one directory,
//! which changes in one step, and [`list`] has to read only that.
//!
//! Only root may read a property list, because a runner's environment is in it.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::launchctl::{self, property_list_of};
use crate::launchd::{Loaded, Value, property_list};
use crate::{
    Error, RESTART_DELAY, Result, STOP_GRACE, ServiceName, ServiceSpec, ServiceState, ServiceStatus,
};

const PREFIX: &str = "tech.nickjones.fartlek.runner.";
const STARTED: &str = ".plist";
const STOPPED: &str = ".plist.stopped";

struct Files {
    label: String,
    started: PathBuf,
    stopped: PathBuf,
}

impl Files {
    fn of(name: &ServiceName) -> Self {
        let label = format!("{PREFIX}{name}");
        let started = property_list_of(&label);
        Self {
            stopped: started.with_file_name(format!("{label}{STOPPED}")),
            started,
            label,
        }
    }

    fn are_there(&self) -> io::Result<bool> {
        Ok(is_there(&self.started)? || is_there(&self.stopped)?)
    }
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
    let files = Files::of(name);
    let wrong = |why: String| failed("create", name)(io::Error::other(why));
    if status(&files)
        .await
        .map_err(failed("create", name))?
        .is_some()
    {
        return Err(Error::ServiceExists(name.clone()));
    }
    let text = describe(&files.label, &service).map_err(wrong)?;
    launchctl::write(&files.stopped, &text, 0o600).map_err(failed("create", name))
}

pub async fn start(name: &ServiceName) -> Result<()> {
    let files = Files::of(name);
    let status = status(&files).await.map_err(failed("start", name))?;
    match status.map(|status| status.state) {
        None => return Err(Error::NoSuchService(name.clone())),
        Some(ServiceState::Running | ServiceState::Restarting) => return Ok(()),
        Some(ServiceState::Stopped) => {}
    }
    let load = async {
        if is_there(&files.stopped)? {
            fs::rename(&files.stopped, &files.started)?;
            launchctl::sync()?;
        }
        launchctl::load(&files.label, &files.started).await
    };
    load.await.map_err(failed("start", name))
}

pub async fn stop(name: &ServiceName) -> Result<()> {
    let files = Files::of(name);
    let known = status(&files).await.map_err(failed("stop", name))?;
    if known.is_none() {
        return Err(Error::NoSuchService(name.clone()));
    }
    unload(&files).await.map_err(failed("stop", name))
}

pub async fn remove(name: &ServiceName) -> Result<()> {
    stop(name).await?;
    let files = Files::of(name);
    let deleted =
        launchctl::delete(&files.started).and_then(|()| launchctl::delete(&files.stopped));
    deleted.map_err(failed("remove", name))
}

pub async fn inspect(name: &ServiceName) -> Result<Option<ServiceStatus>> {
    let status = status(&Files::of(name)).await;
    status.map_err(failed("look at", name))
}

pub fn list() -> Result<Vec<ServiceName>> {
    let files = launchctl::files().map_err(|error| Error::Failed {
        what: "list the runners' services".to_owned(),
        why: error.to_string(),
    })?;
    let runner = |file: &String| {
        let label = file.strip_suffix(STOPPED).or(file.strip_suffix(STARTED))?;
        label.strip_prefix(PREFIX)?.parse().ok()
    };
    let mut names: Vec<_> = files.iter().filter_map(runner).collect();
    names.sort();
    names.dedup();
    Ok(names)
}

/// The name goes first, so that a Mac that loses power now does not start it again.
async fn unload(files: &Files) -> io::Result<()> {
    if is_there(&files.started)? {
        fs::rename(&files.started, &files.stopped)?;
        launchctl::sync()?;
    }
    launchctl::unload(&files.label).await
}

/// One that launchd has and that has no file is there too, so that it can be removed.
async fn status(files: &Files) -> io::Result<Option<ServiceStatus>> {
    let loaded = launchctl::look(&files.label).await?;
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
    property_list(&[
        ("Label", Value::Text(label.to_owned())),
        ("UserName", Value::Text(service.user.clone())),
        ("ProgramArguments", Value::List(arguments)),
        ("EnvironmentVariables", Value::Texts(env.collect())),
        ("WorkingDirectory", Value::Text(path(&service.working_dir)?)),
        ("StandardOutPath", Value::Text(output.clone())),
        ("StandardErrorPath", Value::Text(output)),
        ("RunAtLoad", Value::Yes),
        ("KeepAlive", Value::Yes),
        ("ThrottleInterval", Value::Number(RESTART_DELAY.as_secs())),
        ("ExitTimeOut", Value::Number(STOP_GRACE.as_secs())),
        // As GitHub's own service for its runner has them. Without a session of its own, a job's default
        // keychain is the system's (spike S-1).
        ("ProcessType", Value::Text("Interactive".to_owned())),
        ("SessionCreate", Value::Yes),
    ])
}
