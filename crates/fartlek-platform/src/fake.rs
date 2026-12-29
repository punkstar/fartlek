//! A pretend machine. Simulation mode (D-011) and most tests run against it.
//!
//! Its users, services and programs exist only in memory. It never runs a program, and it
//! refuses paths outside the one directory it is given, except for the names of programs.

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::path::{Component, Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use fartlek_core::package::MachineKind;
use tokio::time::Instant;

use crate::{
    Accounts, Command, Error, Exec, Group, Hardware, Keychain, Layout, OperatingSystem, Output,
    Paths, Platform, ProcessIds, RESTART_DELAY, Result, ServiceName, ServiceSpec, ServiceState,
    ServiceStatus, Supervisor, User, token_file::TokenFile,
};

/// A keychain that is a file in this directory, so that a second one finds what a first one
/// saved. Linux has the same, in the user's own directory.
pub fn keychain(dir: &Path) -> impl Keychain + use<> {
    TokenFile::at(dir.join("github-token"))
}

const FIRST_UID: u32 = 1001;
const CONTROL_GROUP: &str = "fartlek";
const CONTROL_GID: u32 = 900;

/// The pretend machine. Clones are the same machine, so a test keeps one to change things
/// behind the daemon's back, and the machine outlives a daemon that is restarted on it.
#[derive(Clone)]
pub struct FakePlatform {
    dir: PathBuf,
    machine: Arc<Mutex<Machine>>,
}

struct Machine {
    kind: MachineKind,
    cores: u32,
    users: BTreeMap<String, User>,
    /// The control group's id, where it is not [`CONTROL_GID`].
    control_gid: Option<u32>,
    /// Whether the control group is the administrators' own, as on macOS.
    administrators_control: bool,
    programs: HashMap<PathBuf, Program>,
    services: BTreeMap<ServiceName, Service>,
    faults: HashMap<Call, Fault>,
}

impl Default for Machine {
    /// A Mac with Apple silicon, whatever this really runs on, so that a simulation looks the
    /// same everywhere.
    fn default() -> Self {
        Self {
            kind: MachineKind::MacArm64,
            cores: 8,
            users: BTreeMap::new(),
            control_gid: None,
            administrators_control: false,
            programs: HashMap::new(),
            services: BTreeMap::new(),
            faults: HashMap::new(),
        }
    }
}

type Program = Arc<dyn Fn(FakePlatform, Command) -> RunningProgram + Send + Sync>;
type RunningProgram = Pin<Box<dyn Future<Output = Output> + Send>>;

struct Service {
    spec: ServiceSpec,
    process: Process,
    runs: u32,
}

#[derive(Clone, Copy)]
enum Process {
    Stopped,
    Running,
    Dead { restarts_at: Instant },
}

#[derive(Clone, Copy)]
enum Fault {
    Next,
    Always,
}

/// Every call the platform seam has, for choosing which one fails.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Call {
    Paths,
    MachineKind,
    Cores,
    User,
    UserById,
    ControlGroup,
    Run,
    CreateService,
    StartService,
    StopService,
    RemoveService,
    InspectService,
    ListServices,
}

impl FakePlatform {
    /// A machine with root and no other user, no programs and no services. `dir` must
    /// exist. Nothing is created in it.
    pub fn new(dir: &Path) -> Result<Self> {
        let failed = |why: String| Error::Failed {
            what: format!("start a pretend machine in {dir:?}"),
            why,
        };
        if !dir.is_dir() {
            return Err(failed("it is not a directory".to_owned()));
        }
        let fake = Self {
            dir: std::path::absolute(dir).map_err(|error| failed(error.to_string()))?,
            machine: Arc::default(),
        };
        fake.put_user(User {
            name: "root".to_owned(),
            uid: 0,
            gid: 0,
            home: fake.dir.join("homes/root"),
            administrator: true,
            in_control_group: true,
        });
        Ok(fake)
    }

    /// This machine, as the daemon sees it.
    pub fn platform(&self) -> Platform {
        Platform::from_one(self.clone())
    }

    /// Makes it another kind of machine.
    pub fn set_kind(&self, kind: MachineKind) {
        self.machine().kind = kind;
    }

    /// Gives it another number of processor cores.
    pub fn set_cores(&self, cores: u32) {
        self.machine().cores = cores;
    }

    /// Adds an ordinary user, with no special rights and an id of its own. Its home is
    /// named but not created.
    pub fn add_user(&self, name: &str) -> User {
        let mut machine = self.machine();
        let highest = machine.users.values().map(|user| user.uid).max();
        let mut uid = highest.map_or(FIRST_UID, |uid| FIRST_UID.max(uid.saturating_add(1)));
        // That one is for the person running this, who may be added later.
        if uid == ProcessIds::current().uid {
            uid += 1;
        }
        let user = User {
            name: name.to_owned(),
            uid,
            gid: uid,
            home: self.dir.join("homes").join(name),
            administrator: false,
            in_control_group: false,
        };
        machine.users.insert(name.to_owned(), user.clone());
        user
    }

    /// Adds a user exactly as given, in place of any user with that name.
    pub fn put_user(&self, user: User) {
        self.machine().users.insert(user.name.clone(), user);
    }

    /// Adds the person running this process, with their real ids, as a member of the control
    /// group. Without this, a simulated daemon refuses the person who started it.
    ///
    /// The control group gets the id of the person's own group, because that is a group they
    /// may give a file to without being root.
    pub fn add_person_running_this(&self) {
        let ids = ProcessIds::current();
        self.set_control_gid(ids.gid);
        if ids.is_root() {
            return;
        }
        // Only a label. What the person may do follows from the id.
        let name = std::env::var("USER")
            .ok()
            .filter(|name| is_plain_name(name) && !self.machine().users.contains_key(name))
            .unwrap_or_else(|| format!("user-{}", ids.uid));
        self.put_user(User {
            home: self.dir.join("homes").join(&name),
            name,
            uid: ids.uid,
            gid: ids.gid,
            administrator: true,
            in_control_group: true,
        });
    }

    /// Changes the control group's id. Who is a member stays as it is.
    pub fn set_control_gid(&self, gid: u32) {
        self.machine().control_gid = Some(gid);
    }

    /// Makes the control group the one that administrators are in, as on macOS. Who is a member
    /// of what stays as it is.
    pub fn let_administrators_control(&self) {
        self.machine().administrators_control = true;
    }

    /// Every user there is.
    pub fn users(&self) -> Vec<User> {
        self.machine().users.values().cloned().collect()
    }

    pub fn remove_user(&self, name: &str) {
        self.machine().users.remove(name);
    }

    /// Says what happens when the program at `path` is run. The program is given the
    /// machine it runs on, so it can change it: unpacking a package can add the programs
    /// that were in it.
    pub fn add_program<F, R>(&self, path: impl Into<PathBuf>, program: F)
    where
        F: Fn(FakePlatform, Command) -> R + Send + Sync + 'static,
        R: Future<Output = Output> + Send + 'static,
    {
        let program: Program =
            Arc::new(move |machine, command| Box::pin(program(machine, command)));
        self.machine().programs.insert(path.into(), program);
    }

    /// What a service was created with.
    pub fn service(&self, name: &ServiceName) -> Option<ServiceSpec> {
        let machine = self.machine();
        machine.services.get(name).map(|found| found.spec.clone())
    }

    /// Ends a running service's process, as a crash would. Returns whether there was one.
    pub fn kill_service(&self, name: &ServiceName) -> bool {
        let mut machine = self.machine();
        let Ok(service) = machine.service(name) else {
            return false;
        };
        let running = matches!(service.process, Process::Running);
        if running {
            service.process = Process::Dead {
                restarts_at: Instant::now() + RESTART_DELAY,
            };
        }
        running
    }

    /// Makes the next `call` fail, before it does anything. Later ones work.
    pub fn fail_next(&self, call: Call) {
        self.machine().faults.insert(call, Fault::Next);
    }

    /// Makes every `call` fail, before it does anything, until [`recover`](Self::recover).
    pub fn fail_always(&self, call: Call) {
        self.machine().faults.insert(call, Fault::Always);
    }

    /// Makes `call` work again.
    pub fn recover(&self, call: Call) {
        self.machine().faults.remove(&call);
    }

    fn machine(&self) -> MutexGuard<'_, Machine> {
        // A test that panicked while holding the lock has already failed.
        self.machine.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts a call: the one place where a chosen failure happens.
    fn call(&self, call: Call) -> Result<MutexGuard<'_, Machine>> {
        let mut machine = self.machine();
        let fault = machine.faults.get(&call).copied();
        if let Some(Fault::Next) = fault {
            machine.faults.remove(&call);
        }
        match fault {
            None => Ok(machine),
            Some(_) => Err(Error::Failed {
                what: format!("do {call:?}"),
                why: "the pretend machine was told to fail here".to_owned(),
            }),
        }
    }

    /// Refuses a path outside the machine's directory, so that a mistake in the daemon
    /// shows up in simulation and not on somebody's disk.
    fn require_inside(&self, path: &Path) -> Result<()> {
        let climbs = path.components().any(|part| part == Component::ParentDir);
        if path.starts_with(&self.dir) && !climbs {
            return Ok(());
        }
        Err(Error::Failed {
            what: format!("use {path:?}"),
            why: format!(
                "it is outside the pretend machine's directory, {:?}",
                self.dir
            ),
        })
    }
}

/// Whether a name is safe to use as a directory's name and in a message.
fn is_plain_name(name: &str) -> bool {
    name.starts_with(|first: char| first.is_ascii_alphanumeric() || first == '_')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

impl Machine {
    /// Checks that something may run as this user.
    fn require_account(&self, name: &str) -> Result<()> {
        match self.users.get(name) {
            None => Err(Error::NoSuchUser(name.to_owned())),
            Some(user) if user.is_root() => Err(Error::RunsAsRoot(name.to_owned())),
            Some(_) => Ok(()),
        }
    }

    /// Finds a service, first starting it again if it died long enough ago.
    fn service(&mut self, name: &ServiceName) -> Result<&mut Service> {
        let service = self
            .services
            .get_mut(name)
            .ok_or_else(|| Error::NoSuchService(name.clone()))?;
        if let Process::Dead { restarts_at } = service.process
            && restarts_at <= Instant::now()
        {
            service.process = Process::Running;
            service.runs += 1;
        }
        Ok(service)
    }
}

impl Layout for FakePlatform {
    fn paths(&self) -> Result<Paths> {
        let _machine = self.call(Call::Paths)?;
        Ok(Paths {
            state_dir: self.dir.join("state"),
            // Directly in the directory, because a socket's path can only be about 100
            // characters long.
            socket: self.dir.join("daemon.sock"),
            daemon_log: Some(self.dir.join("daemon.log")),
        })
    }
}

impl Hardware for FakePlatform {
    fn kind(&self) -> Result<MachineKind> {
        Ok(self.call(Call::MachineKind)?.kind)
    }

    fn cores(&self) -> Result<u32> {
        Ok(self.call(Call::Cores)?.cores)
    }
}

#[async_trait]
impl Accounts for FakePlatform {
    async fn user(&self, name: &str) -> Result<Option<User>> {
        Ok(self.call(Call::User)?.users.get(name).cloned())
    }

    async fn user_by_id(&self, uid: u32) -> Result<Option<User>> {
        let machine = self.call(Call::UserById)?;
        Ok(machine.users.values().find(|user| user.uid == uid).cloned())
    }

    async fn control_group(&self) -> Result<Group> {
        let machine = self.call(Call::ControlGroup)?;
        let group = match machine.administrators_control {
            true => OperatingSystem::MacOs.control_group(),
            false => CONTROL_GROUP,
        };
        Ok(Group {
            name: group.to_owned(),
            gid: machine.control_gid.unwrap_or(CONTROL_GID),
            makes_administrators: machine.administrators_control,
        })
    }
}

#[async_trait]
impl Exec for FakePlatform {
    async fn run(&self, command: Command) -> Result<Output> {
        let program = {
            let machine = self.call(Call::Run)?;
            command.check()?;
            machine.require_account(&command.user)?;
            self.require_inside(&command.working_dir)?;
            if !command.working_dir.is_dir() {
                return Err(Error::Failed {
                    what: format!("run {:?}", command.program),
                    why: format!("{:?} is not a directory", command.working_dir),
                });
            }
            let program = machine.programs.get(&command.program).cloned();
            program.ok_or_else(|| Error::NoSuchProgram(command.program.clone()))?
        };
        // The lock is released by now, so programs run side by side and can use the machine.
        Ok(program(self.clone(), command).await)
    }
}

#[async_trait]
impl Supervisor for FakePlatform {
    async fn create(&self, service: ServiceSpec) -> Result<()> {
        let mut machine = self.call(Call::CreateService)?;
        service.check()?;
        machine.require_account(&service.user)?;
        self.require_inside(&service.working_dir)?;
        self.require_inside(&service.output)?;
        if machine.services.contains_key(&service.name) {
            return Err(Error::ServiceExists(service.name));
        }
        let stopped = Service {
            spec: service.clone(),
            process: Process::Stopped,
            runs: 0,
        };
        machine.services.insert(service.name, stopped);
        Ok(())
    }

    async fn start(&self, name: &ServiceName) -> Result<()> {
        let mut machine = self.call(Call::StartService)?;
        let user = machine.service(name)?.spec.user.clone();
        machine.require_account(&user)?;
        let service = machine.service(name)?;
        if let Process::Stopped = service.process {
            service.process = Process::Running;
            service.runs = 1;
        }
        Ok(())
    }

    async fn stop(&self, name: &ServiceName) -> Result<()> {
        let mut machine = self.call(Call::StopService)?;
        machine.service(name)?.process = Process::Stopped;
        Ok(())
    }

    async fn remove(&self, name: &ServiceName) -> Result<()> {
        let mut machine = self.call(Call::RemoveService)?;
        let removed = machine.services.remove(name);
        removed.map_or_else(|| Err(Error::NoSuchService(name.clone())), |_| Ok(()))
    }

    async fn inspect(&self, name: &ServiceName) -> Result<Option<ServiceStatus>> {
        let mut machine = self.call(Call::InspectService)?;
        let Ok(service) = machine.service(name) else {
            return Ok(None);
        };
        let state = match service.process {
            Process::Stopped => ServiceState::Stopped,
            Process::Running => ServiceState::Running,
            Process::Dead { .. } => ServiceState::Restarting,
        };
        Ok(Some(ServiceStatus {
            state,
            runs: service.runs,
        }))
    }

    async fn list(&self) -> Result<Vec<ServiceName>> {
        let machine = self.call(Call::ListServices)?;
        Ok(machine.services.keys().cloned().collect())
    }
}
