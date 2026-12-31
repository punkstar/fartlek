//! The pretend machine's service for the daemon itself, as a real process.
//!
//! It works as the runners' services do, with a record and a lock that the process holds, but the
//! process is started by a command that ends soon after. So nobody looks after it: if it dies, it
//! stays dead until the next `restart`.

use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process};
use serde::{Deserialize, Serialize};
use tokio::process::Command;
use tokio::time::{sleep, timeout};

use super::services::{Files, LOOK_EVERY};
use crate::DaemonServiceStatus;
use crate::installed_copy::InstalledCopy;

/// How long a daemon that was killed has until it is gone. It ends for certain, and only a busy machine
/// makes that slow, so it has nothing to do with how long a daemon may take to end by itself.
const GONE_AFTER_KILL: Duration = Duration::from_secs(20);

pub struct DaemonProcess {
    machine: PathBuf,
    files: Files,
}

#[derive(Serialize, Deserialize)]
struct Record {
    program: PathBuf,
    /// Only once the program is that version for certain.
    version: Option<String>,
    process: Option<i32>,
}

/// What the service gives its program. It names the pretend machine, so that a daemon installed on
/// one can never manage the real one.
pub fn arguments(machine: &Path) -> Vec<std::ffi::OsString> {
    let mut arguments: Vec<_> = ["daemon", "run", "--simulate", "--dir"]
        .map(Into::into)
        .to_vec();
    arguments.push(machine.into());
    arguments
}

impl DaemonProcess {
    pub fn on(machine: &Path) -> Self {
        Self {
            machine: machine.to_owned(),
            files: Files {
                record: machine.join("daemon-service.json"),
                lock: machine.join("daemon-service.lock"),
            },
        }
    }

    pub fn inspect(&self) -> io::Result<Option<DaemonServiceStatus>> {
        let Some(record) = self.read()? else {
            return Ok(None);
        };
        Ok(Some(DaemonServiceStatus {
            running: self.files.is_held()?,
            program: record.program,
            version: record.version,
        }))
    }

    pub async fn install(
        &self,
        program: &Path,
        version: &str,
        copy: &InstalledCopy,
        grace: Duration,
    ) -> io::Result<()> {
        // It takes a while and can fail, so the old daemon goes on meanwhile.
        let prepared = copy.prepare(program)?;
        self.stop(grace).await?;
        // Until the new one is in place, nobody can say which version is there.
        self.save(&Record {
            program: copy.path().to_owned(),
            version: None,
            process: None,
        })?;
        prepared.put_in_place()?;
        self.start(copy.path(), Some(version.to_owned())).await
    }

    /// Returns whether there was a service.
    pub async fn restart(&self, grace: Duration) -> io::Result<bool> {
        let Some(record) = self.read()? else {
            return Ok(false);
        };
        self.stop(grace).await?;
        self.start(&record.program, record.version).await?;
        Ok(true)
    }

    pub async fn remove(&self, grace: Duration) -> io::Result<()> {
        if self.read()?.is_some() {
            self.stop(grace).await?;
            fs::remove_file(&self.files.record)?;
        }
        match fs::remove_file(&self.files.lock) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    /// The record is there before the process, so that no process is ever without one.
    async fn start(&self, program: &Path, version: Option<String>) -> io::Result<()> {
        let mut record = Record {
            program: program.to_owned(),
            version,
            process: None,
        };
        self.save(&record)?;
        let lock = self.files.lock()?;
        lock.try_lock()?;
        let mut options = OpenOptions::new();
        options.append(true).create(true).mode(0o600);
        let log = options.open(self.machine.join("daemon.log"))?;
        let mut command = Command::new(program);
        command
            .args(arguments(&self.machine))
            .env_clear()
            .current_dir(&self.machine)
            .stdin(lock)
            .stdout(log.try_clone()?)
            .stderr(log)
            // So that a Ctrl-C at the terminal of whoever installs it is not for it.
            .process_group(0);
        let mut tries = 0;
        let child = loop {
            match command.spawn() {
                // This process has closed the program that it wrote. But if another of its threads was
                // just starting something else, that has it open until it runs a program of its own.
                Err(error) if error.kind() == ErrorKind::ExecutableFileBusy && tries < 100 => {
                    tries += 1;
                    sleep(LOOK_EVERY).await;
                }
                spawned => break spawned?,
            }
        };
        record.process = child.id().and_then(|id| i32::try_from(id).ok());
        self.save(&record)
    }

    /// Returns once it has gone.
    pub async fn stop(&self, grace: Duration) -> io::Result<()> {
        if !self.files.is_held()? {
            return Ok(());
        }
        // It holds the lock, so the number is still its own.
        let process = self.read()?.and_then(|record| record.process);
        let process = process.and_then(Pid::from_raw).ok_or_else(|| {
            io::Error::other("it is running, and nothing says which process it is")
        })?;
        for (signal, wait) in [(Signal::TERM, grace), (Signal::KILL, GONE_AFTER_KILL)] {
            match kill_process(process, signal) {
                Err(error) if error != rustix::io::Errno::SRCH => return Err(error.into()),
                _ => {}
            }
            if timeout(wait, self.end()).await.is_ok() {
                return Ok(());
            }
        }
        Err(io::Error::other("it does not end, although it was killed"))
    }

    async fn end(&self) {
        while self.files.is_held().unwrap_or(false) {
            sleep(LOOK_EVERY).await;
        }
    }

    fn read(&self) -> io::Result<Option<Record>> {
        match fs::read(&self.files.record) {
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            read => Ok(Some(serde_json::from_slice(&read?)?)),
        }
    }

    /// In one piece, so that whoever is interrupted leaves the old record or the new one.
    fn save(&self, record: &Record) -> io::Result<()> {
        let mut file = tempfile::NamedTempFile::new_in(&self.machine)?;
        serde_json::to_writer(&mut file, record)?;
        file.persist(&self.files.record)?;
        Ok(())
    }
}
