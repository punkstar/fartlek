//! The pretend machine's service manager, when its services are real processes.
//!
//! Like a real one, it outlives the daemon, as far as anyone can tell: what it knows is in files,
//! and the processes do not end with the daemon. A daemon that starts on the same machine takes
//! over the ones that are there. What would have happened meanwhile, such as starting one again
//! that has died, happens then.
//!
//! Each service has two files. `<name>.json` is its [`Record`]. `<name>.lock` is locked for as
//! long as its process lives, because the process itself holds the lock, as its standard input.
//! So whoever comes later can tell whether it lives, even if its number has been given to another
//! process since.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions, Permissions, TryLockError};
use std::io::{self, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt, chown};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use fartlek_core::runner::log::RUNNER_IN;
use rustix::process::{Pid, Signal, kill_process, kill_process_group};
use serde::{Deserialize, Serialize};
use tokio::process::{Child, Command};
use tokio::sync::watch;
use tokio::time::{sleep, timeout};

use super::Pace;
use crate::{Environment, ProcessIds, ServiceName, ServiceSpec, ServiceState, ServiceStatus, User};

/// How often it looks whether a process has ended that an earlier daemon started. Only a parent
/// is told.
pub const LOOK_EVERY: Duration = Duration::from_millis(50);

pub struct Services {
    dir: PathBuf,
    pace: Arc<Mutex<Pace>>,
    all: Mutex<BTreeMap<ServiceName, Arc<Service>>>,
}

struct Service {
    files: Files,
    pace: Arc<Mutex<Pace>>,
    record: Mutex<Record>,
    /// Whether it is meant to run. The same as in the record, for whoever waits for a change.
    started: watch::Sender<bool>,
    /// While it is not [`ServiceState::Stopped`], [`Service::mind`] is looking after it.
    state: watch::Sender<ServiceState>,
}

pub struct Files {
    pub record: PathBuf,
    pub lock: PathBuf,
}

/// What has to be known about a service after the daemon that knew it is gone.
#[derive(Clone, Serialize, Deserialize)]
struct Record {
    user: String,
    #[serde(default)]
    session: Option<u32>,
    program: PathBuf,
    args: Vec<OsString>,
    env: BTreeMap<String, String>,
    working_dir: PathBuf,
    output: PathBuf,
    started: bool,
    runs: u32,
    /// Its last process, which leads a group of its own. That one may have ended.
    process: Option<i32>,
    /// The user and group that its processes run as, if that is not whoever runs this.
    run_as: Option<(u32, u32)>,
}

enum Process {
    /// This one started it, and is told when it ends.
    Ours(Child),
    /// An earlier daemon did.
    Found,
    /// It could not be started.
    None,
}

/// Names the services that are in this machine's directory, in order, without looking after them.
pub fn recorded(machine: &Path) -> io::Result<Vec<ServiceName>> {
    let entries = match fs::read_dir(machine.join("services")) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        entries => entries?,
    };
    let mut names = vec![];
    for entry in entries {
        let file = entry?.file_name();
        let name = file.to_str().and_then(|file| file.strip_suffix(".json"));
        names.extend(name.and_then(|name| name.parse::<ServiceName>().ok()));
    }
    names.sort();
    Ok(names)
}

impl Services {
    /// Goes on with the services that are in this directory, or starts with none.
    pub fn open(machine: &Path, pace: Arc<Mutex<Pace>>) -> io::Result<Self> {
        let dir = machine.join("services");
        fs::create_dir_all(&dir)?;
        fs::set_permissions(&dir, Permissions::from_mode(0o700))?;
        if ProcessIds::current().is_root() {
            // Its users are not root, and have to get to what is theirs.
            let mode = fs::metadata(machine)?.mode();
            fs::set_permissions(machine, Permissions::from_mode(mode | 0o011))?;
        }
        let mut all = BTreeMap::new();
        for name in recorded(machine)? {
            let files = Files::new(&dir, &name);
            let record = serde_json::from_slice(&fs::read(&files.record)?)?;
            all.insert(name, Service::resume(files, record, pace.clone())?);
        }
        Ok(Self {
            dir,
            pace,
            all: Mutex::new(all),
        })
    }

    /// The caller has checked that there is none with its name.
    pub fn create(&self, spec: ServiceSpec) -> io::Result<()> {
        let files = Files::new(&self.dir, &spec.name);
        let name = spec.name.clone();
        let service = Service::new(files, Record::new(spec), self.pace.clone());
        service.save(&service.record())?;
        self.all().insert(name, service);
        Ok(())
    }

    /// `user` is who it runs as.
    pub async fn start(&self, name: &ServiceName, user: &User) -> io::Result<()> {
        match self.find(name) {
            Some(service) => service.start(user).await,
            None => Ok(()),
        }
    }

    pub async fn stop(&self, name: &ServiceName) -> io::Result<()> {
        match self.find(name) {
            Some(service) => service.stop().await,
            None => Ok(()),
        }
    }

    /// Has everything stop that runs in this user's session, without waiting for it.
    pub fn end_session(&self, uid: u32) {
        for service in self.all().values() {
            if service.record().session == Some(uid) {
                // If that cannot be written down, the next daemon finds it running and stops it.
                let _ = service.ask_to_stop();
            }
        }
    }

    pub async fn remove(&self, name: &ServiceName) -> io::Result<()> {
        self.stop(name).await?;
        let files = Files::new(&self.dir, name);
        fs::remove_file(files.record)?;
        self.all().remove(name);
        // There is none if it never ran.
        let _ = fs::remove_file(files.lock);
        Ok(())
    }

    pub fn inspect(&self, name: &ServiceName) -> Option<ServiceStatus> {
        let service = self.find(name)?;
        let runs = service.record().runs;
        let state = *service.state.borrow();
        Some(ServiceStatus { state, runs })
    }

    pub fn list(&self) -> Vec<ServiceName> {
        self.all().keys().cloned().collect()
    }

    pub fn spec(&self, name: &ServiceName) -> Option<ServiceSpec> {
        let service = self.find(name)?;
        let record = service.record().clone();
        Some(record.spec(name.clone()))
    }

    /// Ends the process of a service that runs, as a crash would.
    pub fn kill(&self, name: &ServiceName) -> bool {
        let Some(service) = self.find(name) else {
            return false;
        };
        let runs = *service.state.borrow() == ServiceState::Running;
        runs && service.signal(kill_process, Signal::KILL)
    }

    fn find(&self, name: &ServiceName) -> Option<Arc<Service>> {
        self.all().get(name).cloned()
    }

    fn all(&self) -> MutexGuard<'_, BTreeMap<ServiceName, Arc<Service>>> {
        self.all.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Files {
    fn new(dir: &Path, name: &ServiceName) -> Self {
        Self {
            record: dir.join(format!("{name}.json")),
            lock: dir.join(format!("{name}.lock")),
        }
    }

    /// Opens the lock without taking it.
    pub fn lock(&self) -> io::Result<File> {
        let mut options = OpenOptions::new();
        options.read(true).append(true).create(true).mode(0o600);
        options.open(&self.lock)
    }

    /// Whether a process holds the lock.
    pub fn is_held(&self) -> io::Result<bool> {
        let lock = self.lock()?;
        match lock.try_lock() {
            Ok(()) => {
                // Closing it is not enough. A process that another thread is just starting has it open
                // too, until it runs a program of its own, and would go on holding the lock.
                lock.unlock()?;
                Ok(false)
            }
            Err(TryLockError::WouldBlock) => Ok(true),
            Err(TryLockError::Error(error)) => Err(error),
        }
    }
}

impl Record {
    fn new(spec: ServiceSpec) -> Self {
        let env = spec.env.iter();
        Self {
            env: env.map(|(k, v)| (k.to_owned(), v.to_owned())).collect(),
            user: spec.user,
            session: spec.session,
            program: spec.program,
            args: spec.args,
            working_dir: spec.working_dir,
            output: spec.output,
            started: false,
            runs: 0,
            process: None,
            run_as: None,
        }
    }

    fn spec(self, name: ServiceName) -> ServiceSpec {
        let mut env = Environment::new();
        for (variable, value) in self.env {
            env.set(variable, value);
        }
        ServiceSpec {
            name,
            user: self.user,
            session: self.session,
            program: self.program,
            args: self.args,
            env,
            working_dir: self.working_dir,
            output: self.output,
        }
    }
}

impl Service {
    fn new(files: Files, record: Record, pace: Arc<Mutex<Pace>>) -> Arc<Self> {
        Arc::new(Self {
            files,
            pace,
            started: watch::Sender::new(record.started),
            state: watch::Sender::new(ServiceState::Stopped),
            record: Mutex::new(record),
        })
    }

    /// Takes over a service from an earlier daemon.
    fn resume(files: Files, record: Record, pace: Arc<Mutex<Pace>>) -> io::Result<Arc<Self>> {
        let lives = files.is_held()?;
        let started = record.started;
        let service = Self::new(files, record, pace);
        if lives {
            service.state.send_replace(ServiceState::Running);
            tokio::spawn(service.clone().mind(Some(Process::Found)));
        } else if started {
            // It died while nobody looked.
            service.state.send_replace(ServiceState::Restarting);
            tokio::spawn(service.clone().mind(None));
        }
        Ok(service)
    }

    async fn start(self: Arc<Self>, user: &User) -> io::Result<()> {
        if *self.started.borrow() {
            return Ok(());
        }
        let mut state = self.state.subscribe();
        // It may still be stopping, if nobody waited for that. The sender is in `self`.
        let _ = state.wait_for(|now| *now == ServiceState::Stopped).await;
        self.change(|record| {
            record.started = true;
            record.runs = 0;
            let ids = || (user.uid, user.gid);
            record.run_as = ProcessIds::current().is_root().then(ids);
        })?;
        self.started.send_replace(true);
        self.run_again()?;
        tokio::spawn(self.clone().mind(Some(self.spawn())));
        Ok(())
    }

    fn ask_to_stop(&self) -> io::Result<()> {
        self.change(|record| record.started = false)?;
        self.started.send_replace(false);
        Ok(())
    }

    async fn stop(&self) -> io::Result<()> {
        self.ask_to_stop()?;
        let mut state = self.state.subscribe();
        let _ = state.wait_for(|now| *now == ServiceState::Stopped).await;
        Ok(())
    }

    /// Looks after the service until it has stopped. Without a process, it is one that has died.
    async fn mind(self: Arc<Self>, mut process: Option<Process>) {
        let mut started = self.started.subscribe();
        loop {
            if let Some(process) = process.take() {
                self.see_through(process, &mut started).await;
                // As a service manager does with what a service leaves behind.
                self.signal(kill_process_group, Signal::KILL);
                self.state.send_replace(ServiceState::Restarting);
            }
            let wait = self.pace().restart_after;
            let stopped = started.wait_for(|started| !started);
            if timeout(wait, stopped).await.is_ok() {
                self.state.send_replace(ServiceState::Stopped);
                return;
            }
            // If that cannot be written down, it only counts one death too few.
            let _ = self.run_again();
            process = Some(self.spawn());
        }
    }

    /// Waits for the end of a process, and brings it about once the service is to stop.
    async fn see_through(&self, mut process: Process, started: &mut watch::Receiver<bool>) {
        tokio::select! {
            () = self.end_of(&mut process) => return,
            _ = started.wait_for(|started| !started) => {}
        }
        self.signal(kill_process, Signal::TERM);
        let grace = self.pace().stop_grace;
        if timeout(grace, self.end_of(&mut process)).await.is_err() {
            self.signal(kill_process_group, Signal::KILL);
            self.end_of(&mut process).await;
        }
    }

    async fn end_of(&self, process: &mut Process) {
        match process {
            Process::Ours(child) => {
                // It is this process's own child, so there is nothing that can go wrong.
                let _ = child.wait().await;
            }
            Process::Found => {
                while self.files.is_held().unwrap_or(false) {
                    sleep(LOOK_EVERY).await;
                }
            }
            Process::None => {}
        }
    }

    fn run_again(&self) -> io::Result<()> {
        self.state.send_replace(ServiceState::Running);
        self.change(|record| {
            record.runs += 1;
            // The number of the last one may be another process's by now.
            record.process = None;
        })
    }

    /// Starts its process. If that does not work, its output says why, and it counts as one that
    /// has died.
    fn spawn(&self) -> Process {
        let record = self.record().clone();
        let mut options = OpenOptions::new();
        options.append(true).create(true).mode(0o600);
        let Ok(mut output) = options.open(&record.output) else {
            return Process::None;
        };
        match self.try_to_spawn(&record, &output) {
            Ok(child) => {
                let process = child.id().and_then(|id| i32::try_from(id).ok());
                // Without it, only the next daemon would not know whom to stop.
                let _ = self.change(|record| record.process = process);
                Process::Ours(child)
            }
            Err(error) => {
                let _ = writeln!(output, "Could not start {:?}: {error}", record.program);
                Process::None
            }
        }
    }

    fn try_to_spawn(&self, record: &Record, output: &File) -> io::Result<Child> {
        let lock = self.files.lock()?;
        lock.try_lock()?;
        let mut command = Command::new(&record.program);
        command
            .args(&record.args)
            .env_clear()
            .envs(&record.env)
            .current_dir(&record.working_dir)
            .stdin(lock)
            .stdout(output.try_clone()?)
            .stderr(output.try_clone()?)
            // So that a Ctrl-C at the daemon's terminal is not for it.
            .process_group(0);
        if let Some((uid, gid)) = record.run_as {
            // On the pretend machine it is that user's already.
            if let Some(runner) = record.env.get(RUNNER_IN) {
                chown(runner, Some(uid), Some(gid))?;
            }
            command.uid(uid).gid(gid);
        }
        command.spawn()
    }

    /// Sends a signal to its last process, or to that one's group.
    fn signal(&self, send: fn(Pid, Signal) -> rustix::io::Result<()>, signal: Signal) -> bool {
        let process = self.record().process.and_then(Pid::from_raw);
        process.is_some_and(|process| send(process, signal).is_ok())
    }

    fn pace(&self) -> Pace {
        *self.pace.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn record(&self) -> MutexGuard<'_, Record> {
        self.record.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn change(&self, change: impl FnOnce(&mut Record)) -> io::Result<()> {
        let mut record = self.record();
        change(&mut record);
        self.save(&record)
    }

    /// In one piece, so that a daemon that is killed leaves the old record or the new one.
    fn save(&self, record: &Record) -> io::Result<()> {
        let dir = self.files.record.parent().unwrap_or(Path::new("."));
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&mut file, record)?;
        file.persist(&self.files.record)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    /// As in a test program that starts other things meanwhile.
    #[test]
    fn looking_at_a_lock_does_not_hold_it_however_many_programs_are_started() {
        let dir = tempfile::tempdir().unwrap();
        let files = Files {
            record: dir.path().join("record"),
            lock: dir.path().join("lock"),
        };
        let done = AtomicBool::new(false);
        std::thread::scope(|threads| {
            for _ in 0..4 {
                threads.spawn(|| {
                    while !done.load(Ordering::Relaxed) {
                        let ended = std::process::Command::new("/bin/sh")
                            .args(["-c", ":"])
                            .status();
                        assert!(ended.unwrap().success());
                    }
                });
            }
            let held = (0..3000).filter(|_| files.is_held().unwrap()).count();
            done.store(true, Ordering::Relaxed);
            assert_eq!(held, 0);
        });
    }
}
