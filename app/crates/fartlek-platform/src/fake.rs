//! A pretend machine. Simulation mode (D-011) and most tests run against it.
//!
//! Its programs exist only in memory, and so do its users, except the ones that Fartlek makes. It refuses paths outside the one directory it
//! is given, except for the names of programs. It never runs a program, with one exception.
//!
//! Its services exist only in memory too, until [`FakePlatform::run_services`] makes them real
//! processes. Simulation mode does that. Tests of the daemon's own rules do not need it. The service
//! of the daemon itself is the same, until [`FakePlatform::act_for_a_command`].
//!
//! Directories that are given to a user are real ones in that directory. Whose they are is only
//! written down beside them, because giving a real file away takes root. A pretend machine that root runs
//! really gives them away as well.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::ffi::OsString;
use std::fs::{self, DirBuilder, OpenOptions, Permissions};
use std::future::Future;
use std::io::ErrorKind;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt, fchown, lchown};
use std::path::{Component, Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use fartlek_core::finding::desktops::SignIn;
use fartlek_core::package::MachineKind;
use fartlek_core::runner::Mark;
use fartlek_core::storage::Volume;
use rustix::fs::OFlags;
use tokio::sync::{oneshot, watch};
use tokio::time::Instant;

use crate::daemon_log::DaemonLog;
use crate::error::require_absolute;
use crate::installed_copy::InstalledCopy;
use crate::{
    Accounts, Command, DAEMON_SERVICE, DaemonService, DaemonServiceStatus, Directories,
    Environment, Error, Exec, Group, Hardware, Keychain, Layout, MOST_OUTPUT, MachineSpec,
    Machines, ManagedUser, ManagedUsers, OperatingSystem, Output, Paths, Platform, ProcessIds,
    RESTART_DELAY, Result, RunAs, STOP_GRACE, ServiceName, ServiceSpec, ServiceState,
    ServiceStatus, Sessions, Supervisor, User, token_file::TokenFile,
};

mod daemon_service;
mod services;
mod users;
mod volumes;

use daemon_service::DaemonProcess;
use services::Services;
pub use users::MadeUser;
use users::MadeUsers;
pub use volumes::Condition;

/// A keychain that is a file in this directory, so that a second one finds what a first one
/// saved. Linux has the same, in the user's own directory.
pub fn keychain(dir: &Path) -> impl Keychain + use<> {
    TokenFile::at(dir.join("github-token"))
}

const FIRST_UID: u32 = 1001;
const CONTROL_GROUP: &str = "fartlek";
const CONTROL_GID: u32 = 900;

/// What the labels of runners' services begin with, as on macOS (RUN-30).
const RUNNERS: &str = "tech.nickjones.fartlek.runner.";

/// The file that says which directory belongs to whom. A machine that is started again in the
/// same directory reads it.
const OWNERS: &str = "owners";

/// How many programs it remembers for [`FakePlatform::ran`].
const REMEMBERED: usize = 1000;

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
    memory: u64,
    /// Whether its Linux machines can run programs for Intel.
    translator: bool,
    users: BTreeMap<String, User>,
    /// The ids of those who are signed in at a desktop.
    signed_in: BTreeSet<u32>,
    /// What the machine says that it asks of people.
    asks_before_ui_tests: Option<bool>,
    after_a_restart: SignIn,
    /// What else there is to know about the ones that Fartlek made.
    made: MadeUsers,
    /// Whether such a user is made an administrator, and a member of the control group.
    rights_of_made: (bool, bool),
    /// The control group's id, where it is not [`CONTROL_GID`].
    control_gid: Option<u32>,
    /// Whether the control group is the administrators' own, as on macOS.
    administrators_control: bool,
    programs: HashMap<PathBuf, Program>,
    /// Programs that exist wherever a file with their name does.
    scripts: HashMap<String, Program>,
    ran: VecDeque<Ran>,
    /// The services that exist only in memory, by their labels. Not all of them are Fartlek's.
    services: BTreeMap<String, Service>,
    /// The ones that are real, in place of those.
    real_services: Option<Arc<Services>>,
    /// What the daemon's own service was installed with, if it exists only in memory.
    daemon_version: Option<String>,
    /// The daemon's own, if that is a real process.
    daemon_process: Option<Arc<DaemonProcess>>,
    /// What the daemon still does while it is stopping.
    last_act: Option<LastAct>,
    /// Whether the daemon's service is asked for something by root.
    caller_is_root: bool,
    /// Files and directories that others than root can change.
    changeable: Vec<PathBuf>,
    pace: Arc<Mutex<Pace>>,
    /// The directories that were given to a user, by the user's id. Any other belongs to root.
    owners: BTreeMap<PathBuf, u32>,
    /// The volumes that a test has put somewhere, by where. Everything else is on the machine's own.
    volumes: BTreeMap<PathBuf, Volume>,
    /// What it says about them when it is asked.
    condition: Condition,
    /// Whoever wants to know that they changed.
    mounts: watch::Sender<()>,
    faults: HashMap<Call, Fault>,
    /// A fault for whichever call comes after this many others.
    countdown: Option<(usize, Fault)>,
}

/// A program that was run. It leaves out the values in the environment, which can be secrets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ran {
    pub user: RunAs,
    pub program: PathBuf,
    pub args: Vec<OsString>,
    /// The names of its environment variables, in order.
    pub env: Vec<String>,
    pub working_dir: PathBuf,
}

impl Default for Machine {
    /// A Mac with Apple silicon, whatever this really runs on, so that a simulation looks the
    /// same everywhere.
    fn default() -> Self {
        Self {
            kind: MachineKind::MacArm64,
            cores: 8,
            memory: 24 << 30,
            translator: true,
            users: BTreeMap::new(),
            signed_in: BTreeSet::new(),
            asks_before_ui_tests: Some(false),
            after_a_restart: SignIn::ByHand,
            made: MadeUsers::new(),
            rights_of_made: (false, false),
            control_gid: None,
            administrators_control: false,
            programs: HashMap::new(),
            scripts: HashMap::new(),
            ran: VecDeque::new(),
            services: BTreeMap::new(),
            real_services: None,
            daemon_version: None,
            daemon_process: None,
            last_act: None,
            caller_is_root: true,
            changeable: vec![],
            pace: Arc::default(),
            owners: BTreeMap::new(),
            volumes: BTreeMap::new(),
            condition: Condition::default(),
            mounts: watch::Sender::new(()),
            faults: HashMap::new(),
            countdown: None,
        }
    }
}

type LastAct = Box<dyn FnOnce(FakePlatform) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send>;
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

/// How long the service manager waits. A test can make it hurry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pace {
    /// In place of [`RESTART_DELAY`].
    pub restart_after: Duration,
    /// In place of [`STOP_GRACE`].
    pub stop_grace: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            restart_after: RESTART_DELAY,
            stop_grace: STOP_GRACE,
        }
    }
}

/// When something goes wrong with a call. Whoever made it cannot tell which it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    /// Before it has done anything.
    Before,
    /// After it did all of its work.
    After,
}

/// What goes wrong with a call.
struct Fault {
    when: When,
    what: Trouble,
    always: bool,
}

enum Trouble {
    Fail,
    /// It never returns. The sender says that it has got there.
    Hang(Option<oneshot::Sender<Call>>),
    /// Nothing is wrong with the call. Something else happens at that moment.
    Meanwhile(Box<dyn FnOnce() + Send>),
}

/// What goes wrong with one call that was made.
struct Planned {
    call: Call,
    trouble: Option<(When, Trouble)>,
}

impl Planned {
    /// The trouble, if this is when it happens.
    fn due(&mut self, now: When) -> Option<Trouble> {
        let due = matches!(&self.trouble, Some((when, _)) if *when == now);
        due.then(|| self.trouble.take())?
            .map(|(_, trouble)| trouble)
    }

    fn error(&self) -> Error {
        Error::Failed {
            what: format!("do {:?}", self.call),
            why: "the pretend machine was told to fail here".to_owned(),
        }
    }

    async fn strike(&mut self, now: When) -> Result<()> {
        match self.due(now) {
            None => Ok(()),
            Some(Trouble::Fail) => Err(self.error()),
            Some(Trouble::Meanwhile(act)) => {
                act();
                Ok(())
            }
            Some(Trouble::Hang(reached)) => {
                if let Some(reached) = reached {
                    // Perhaps nobody waits for it any more.
                    let _ = reached.send(self.call);
                }
                std::future::pending().await
            }
        }
    }

    /// The same for a call that cannot wait. It fails instead of hanging.
    fn strike_now(&mut self, now: When) -> Result<()> {
        match self.due(now) {
            None => Ok(()),
            Some(Trouble::Meanwhile(act)) => {
                act();
                Ok(())
            }
            Some(Trouble::Fail | Trouble::Hang(_)) => Err(self.error()),
        }
    }
}

/// Every call the platform seam has, for choosing which one fails.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Call {
    Paths,
    MachineKind,
    Cores,
    Memory,
    RunMachine,
    CloneDisk,
    HasTranslator,
    SignedIn,
    AsksBeforeUiTests,
    AfterARestart,
    User,
    UserById,
    Administrators,
    ControlGroup,
    EnsureUser,
    FindMadeUser,
    ListUsers,
    DeleteUser,
    GiveDirectory,
    GiveFile,
    RemoveDirectory,
    Run,
    CreateService,
    StartService,
    StopService,
    RemoveService,
    InspectService,
    ListServices,
    HoldingVolume,
    FreeSpace,
    MountsByItself,
    NeedsUnlocking,
    Access,
    MountChanges,
    ChangeableByOthers,
    InstallDaemon,
    RestartDaemon,
    StopDaemon,
    RemoveDaemon,
    InspectDaemon,
}

impl FakePlatform {
    /// A machine with root and the users that Fartlek made in this directory before, no programs and
    /// no services. `dir` must exist. Nothing is created in it.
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
        let owners = fake.read_owners();
        fake.machine().owners = owners.map_err(|error| failed(error.to_string()))?;
        let made = users::read(&fake.dir).map_err(|error| failed(error.to_string()))?;
        for (name, made) in &made {
            fake.put_user(made.user(name));
        }
        fake.machine().made = made;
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

    /// Gives it another amount of memory, in bytes.
    pub fn set_memory(&self, memory: u64) {
        self.machine().memory = memory;
    }

    /// Takes the translator for Intel programs away from it, or gives it one.
    pub fn set_translator(&self, there: bool) {
        self.machine().translator = there;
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

    /// Changes whether the machine asks for a password before UI tests. `None` is one without the setting.
    pub fn set_asks_before_ui_tests(&self, asks: Option<bool>) {
        self.machine().asks_before_ui_tests = asks;
    }

    pub fn set_after_a_restart(&self, sign_in: SignIn) {
        self.machine().after_a_restart = sign_in;
    }

    /// Signs a user in at a desktop, or out, which ends what runs in their session.
    pub fn set_signed_in(&self, uid: u32, is_signed_in: bool) {
        if is_signed_in {
            self.machine().signed_in.insert(uid);
            return;
        }
        let mut machine = self.machine();
        machine.signed_in.remove(&uid);
        for service in machine.services.values_mut() {
            if service.spec.session == Some(uid) {
                service.process = Process::Stopped;
            }
        }
        drop(machine);
        if let Some(real) = self.real_services() {
            real.end_session(uid);
        }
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

    /// Takes a user away, whoever made it. One that Fartlek made is back when the machine is started
    /// again.
    pub fn remove_user(&self, name: &str) {
        let mut machine = self.machine();
        machine.users.remove(name);
        machine.made.remove(name);
    }

    /// Everything about a user that Fartlek made. `None` for any other.
    pub fn made_user(&self, name: &str) -> Option<MadeUser> {
        self.machine().made.get(name).cloned()
    }

    /// Puts every user that Fartlek makes from now on into groups that it did not ask for, as a system
    /// with other defaults could.
    pub fn give_rights_to_made_users(&self, administrator: bool, in_control_group: bool) {
        self.machine().rights_of_made = (administrator, in_control_group);
    }

    /// Leaves a user as an interrupted [`ManagedUsers::ensure`] could: it exists, and is not yet all
    /// that it has to be.
    pub fn half_make_user(&self, wanted: &ManagedUser) -> Result<User> {
        self.make_user(&mut self.machine(), wanted, MadeUser::half_made)
    }

    fn make_user(
        &self,
        machine: &mut Machine,
        wanted: &ManagedUser,
        make: fn(&ManagedUser, u32) -> MadeUser,
    ) -> Result<User> {
        let name = &wanted.name;
        let failed = |why: String| Error::Failed {
            what: format!("make the user {name:?}"),
            why,
        };
        self.require_inside(&wanted.home)?;
        if !is_plain_name(name) {
            return Err(failed("that is no name for a user".to_owned()));
        }
        let made = machine.made.get(name);
        let made = made.filter(|made| made.carries(&wanted.mark));
        let uid = match (machine.users.get(name), made) {
            (Some(user), Some(_)) => user.uid,
            (Some(_), None) => return Err(Error::UserExists(name.clone())),
            (None, _) => match wanted.uid {
                Some(uid) if machine.users.values().any(|user| user.uid == uid) => {
                    return Err(failed(format!("another user has the id {uid}")));
                }
                Some(uid) => uid,
                None => users::free_id(machine.users.values())
                    .ok_or_else(|| failed("no id is free".to_owned()))?,
            },
        };
        let made = make(wanted, uid);
        let (administrator, in_control_group) = machine.rights_of_made;
        let user = User {
            administrator,
            in_control_group,
            ..made.user(name)
        };
        let mut all = machine.made.clone();
        all.insert(name.clone(), made);
        users::write(&self.dir, &all).map_err(|error| failed(error.to_string()))?;
        machine.made = all;
        machine.users.insert(name.clone(), user.clone());
        Ok(user)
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

    /// The same for a program that comes with others in a package: it is wherever a file with
    /// this name is, once a pretend program has written one. What is in the file does not
    /// matter.
    pub fn add_script<F, R>(&self, file_name: &str, program: F)
    where
        F: Fn(FakePlatform, Command) -> R + Send + Sync + 'static,
        R: Future<Output = Output> + Send + 'static,
    {
        let program: Program =
            Arc::new(move |machine, command| Box::pin(program(machine, command)));
        let name = file_name.to_owned();
        self.machine().scripts.insert(name, program);
    }

    /// Every program that was run, oldest first. It forgets the oldest after a thousand.
    pub fn ran(&self) -> Vec<Ran> {
        self.machine().ran.iter().cloned().collect()
    }

    /// The id of whose directory this is, if it was given to a user.
    pub fn owner(&self, dir: &Path) -> Option<u32> {
        self.machine().owners.get(dir).copied()
    }

    /// Makes its services real processes from now on, which go on without this one. If there are
    /// some already in its directory, it goes on with them. This has to be called on a Tokio
    /// runtime, which looks after them.
    pub fn run_services(&self) -> Result<()> {
        let pace = self.machine().pace.clone();
        let services = Services::open(&self.dir, pace);
        let services = services.map_err(|error| Error::Failed {
            what: format!("look after the services in {:?}", self.dir),
            why: error.to_string(),
        })?;
        self.machine().real_services = Some(Arc::new(services));
        Ok(())
    }

    /// Changes how long the service manager waits, from the next time on.
    pub fn set_pace(&self, pace: Pace) {
        let machine = self.machine();
        *machine.pace.lock().unwrap_or_else(PoisonError::into_inner) = pace;
    }

    /// Makes this the machine as a command sees it that ends soon, beside a daemon that may be
    /// running. The daemon's own service is a real process from now on. Runners' services can only
    /// be listed, because the daemon looks after them.
    pub fn act_for_a_command(&self) {
        self.machine().daemon_process = Some(Arc::new(DaemonProcess::on(&self.dir)));
    }

    /// Says whether it is root who changes the daemon's service. Usually it is.
    pub fn set_caller_is_root(&self, is_root: bool) {
        self.machine().caller_is_root = is_root;
    }

    /// Lets others than root change this file or directory. Usually they can change none.
    pub fn let_others_change(&self, path: &Path) {
        self.machine().changeable.push(path.to_owned());
    }

    /// Has the daemon do this the next time it is stopped, before it has gone, as an operation that is
    /// in progress then can. Only [`DaemonService::stop`] waits for it.
    pub fn before_daemon_stops<F, R>(&self, act: F)
    where
        F: FnOnce(FakePlatform) -> R + Send + 'static,
        R: Future<Output = ()> + Send + 'static,
    {
        self.machine().last_act = Some(Box::new(move |machine| Box::pin(act(machine))));
    }

    fn daemon_program(&self) -> PathBuf {
        self.dir.join("program/fartlek")
    }

    /// The place for the copy of the program, if only root can change it.
    fn installed_copy(&self) -> Result<InstalledCopy> {
        let path = self.daemon_program();
        match self.machine().changeable(&path) {
            None => Ok(InstalledCopy::at(path)),
            Some(changeable) => Err(Error::Failed {
                what: format!("use {path:?} for the daemon's program"),
                why: format!("users other than root can change {changeable:?}"),
            }),
        }
    }

    fn daemon_process(&self) -> Option<Arc<DaemonProcess>> {
        self.machine().daemon_process.clone()
    }

    fn real_services(&self) -> Option<Arc<Services>> {
        self.machine().real_services.clone()
    }

    /// What a service was created with.
    pub fn service(&self, name: &ServiceName) -> Option<ServiceSpec> {
        if let Some(real) = self.real_services() {
            return real.spec(name);
        }
        self.service_labelled(&label(name))
    }

    /// Makes a service that Fartlek did not, with any label, and starts it. It runs what `like`
    /// says. The daemon cannot see it unless the label is one of a runner's service (RUN-43).
    pub fn plant_service(&self, label: &str, like: ServiceSpec) {
        let planted = Service {
            spec: like,
            process: Process::Running,
            runs: 1,
        };
        self.machine().services.insert(label.to_owned(), planted);
    }

    /// What a service that runs was created with, whoever created it. This knows only the ones
    /// that exist in memory.
    pub fn running_service(&self, label: &str) -> Option<ServiceSpec> {
        let machine = self.machine();
        let found = machine.services.get(label)?;
        matches!(found.process, Process::Running).then(|| found.spec.clone())
    }

    fn service_labelled(&self, label: &str) -> Option<ServiceSpec> {
        let machine = self.machine();
        machine.services.get(label).map(|found| found.spec.clone())
    }

    /// Ends a running service's process, as a crash would. Returns whether there was one.
    pub fn kill_service(&self, name: &ServiceName) -> bool {
        if let Some(real) = self.real_services() {
            return real.kill(name);
        }
        let mut machine = self.machine();
        let restart_after = machine.pace().restart_after;
        let Ok(service) = machine.service(name) else {
            return false;
        };
        let running = matches!(service.process, Process::Running);
        if running {
            service.process = Process::Dead {
                restarts_at: Instant::now() + restart_after,
            };
        }
        running
    }

    /// Makes the next `call` fail, before it does anything. Later ones work.
    pub fn fail_next(&self, call: Call) {
        self.plan(call, When::Before, Trouble::Fail, false);
    }

    /// Makes the next `call` do its work and then fail all the same. Later ones work.
    pub fn fail_next_after(&self, call: Call) {
        self.plan(call, When::After, Trouble::Fail, false);
    }

    /// Makes every `call` fail, before it does anything, until [`recover`](Self::recover).
    pub fn fail_always(&self, call: Call) {
        self.plan(call, When::Before, Trouble::Fail, true);
    }

    /// Lets this many calls work, whichever they are, and makes the one after them fail. So a
    /// test can break a piece of work at each of its calls, without knowing them.
    pub fn fail_after_calls(&self, calls: usize, when: When) {
        self.count_down(calls, when, Trouble::Fail);
    }

    /// The same, but the call never returns, so that the daemon can be stopped there as if it
    /// had died. Says which call it was once it is reached.
    pub fn hang_after_calls(&self, calls: usize, when: When) -> oneshot::Receiver<Call> {
        let (reached, is_reached) = oneshot::channel();
        self.count_down(calls, when, Trouble::Hang(Some(reached)));
        is_reached
    }

    /// Lets this many calls work, whichever they are, and does something with the machine right before
    /// the one after them, or right after it. That call works too, as well as it can by then.
    pub fn act_after_calls(
        &self,
        calls: usize,
        when: When,
        act: impl FnOnce(&FakePlatform) + Send + 'static,
    ) {
        let machine = self.clone();
        let act = Box::new(move || act(&machine));
        self.count_down(calls, when, Trouble::Meanwhile(act));
    }

    /// Makes `call` work again.
    pub fn recover(&self, call: Call) {
        self.machine().faults.remove(&call);
    }

    /// Takes back a failure that was planned for after some calls. Returns whether it had not
    /// happened yet.
    pub fn forget_countdown(&self) -> bool {
        self.machine().countdown.take().is_some()
    }

    fn plan(&self, call: Call, when: When, what: Trouble, always: bool) {
        let fault = Fault { when, what, always };
        self.machine().faults.insert(call, fault);
    }

    fn count_down(&self, calls: usize, when: When, what: Trouble) {
        let always = false;
        self.machine().countdown = Some((calls, Fault { when, what, always }));
    }

    fn machine(&self) -> MutexGuard<'_, Machine> {
        // A test that panicked while holding the lock has already failed.
        self.machine.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Finds out what is to go wrong with a call that is being made.
    fn planned(&self, call: Call) -> Planned {
        let mut machine = self.machine();
        let trouble = match machine.countdown.take() {
            Some((0, fault)) => Some((fault.when, fault.what)),
            Some((calls, fault)) => {
                machine.countdown = Some((calls - 1, fault));
                None
            }
            None => None,
        };
        let trouble = trouble.or_else(|| {
            let fault = machine.faults.remove(&call)?;
            let when = fault.when;
            if fault.always {
                machine.faults.insert(call, fault);
                return Some((when, Trouble::Fail));
            }
            Some((when, fault.what))
        });
        Planned { call, trouble }
    }

    /// Makes a call. This and [`now`](Self::now) are where chosen failures happen.
    async fn make<T>(&self, call: Call, work: impl Future<Output = Result<T>>) -> Result<T> {
        let mut planned = self.planned(call);
        planned.strike(When::Before).await?;
        let done = work.await?;
        planned.strike(When::After).await?;
        Ok(done)
    }

    /// The same for a call that needs only the machine.
    async fn make_on<T>(
        &self,
        call: Call,
        work: impl FnOnce(&mut Machine) -> Result<T>,
    ) -> Result<T> {
        self.make(call, async { work(&mut self.machine()) }).await
    }

    /// The same for a call that cannot wait.
    fn now<T>(&self, call: Call, work: impl FnOnce(&mut Machine) -> T) -> Result<T> {
        let mut planned = self.planned(call);
        planned.strike_now(When::Before)?;
        let done = work(&mut self.machine());
        planned.strike_now(When::After)?;
        Ok(done)
    }

    fn read_owners(&self) -> std::io::Result<BTreeMap<PathBuf, u32>> {
        let text = match fs::read_to_string(self.dir.join(OWNERS)) {
            Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
            text => text?,
        };
        let entries = text.lines().filter_map(|line| line.split_once(' '));
        Ok(entries
            .filter_map(|(uid, dir)| Some((self.dir.join(dir), uid.parse().ok()?)))
            .collect())
    }

    fn write_owners(&self, machine: &Machine) -> std::io::Result<()> {
        let entries = machine.owners.iter().map(|(dir, uid)| {
            let dir = dir.strip_prefix(&self.dir).unwrap_or(dir);
            format!("{uid} {}\n", dir.display())
        });
        fs::write(self.dir.join(OWNERS), entries.collect::<String>())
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

fn label(name: &ServiceName) -> String {
    format!("{RUNNERS}{name}")
}

/// The runner whose service has this label. `None` if it is no runner's.
fn runner_of(label: &str) -> Option<ServiceName> {
    label.strip_prefix(RUNNERS)?.parse().ok()
}

/// Whether a name is safe to use as a directory's name and in a message.
fn is_plain_name(name: &str) -> bool {
    name.starts_with(|first: char| first.is_ascii_alphanumeric() || first == '_')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// The end of what a program printed.
fn keep_end(printed: &mut Vec<u8>) {
    printed.drain(..printed.len().saturating_sub(MOST_OUTPUT));
}

impl Machine {
    /// The first of this path and the directories above it that others than root can change.
    fn changeable(&self, path: &Path) -> Option<PathBuf> {
        let mut paths = path.ancestors();
        let found = paths.find(|path| self.changeable.iter().any(|known| known == path));
        found.map(Path::to_owned)
    }

    /// Checks that something may run as this user.
    fn require_account(&self, name: &str) -> Result<()> {
        match self.users.get(name) {
            None => Err(Error::NoSuchUser(name.to_owned())),
            Some(user) if user.is_root() => Err(Error::RunsAsRoot(name.to_owned())),
            Some(_) => Ok(()),
        }
    }

    /// The id that a program would run with, if it may run at all.
    fn require_uid(&self, user: &RunAs) -> Result<u32> {
        match user {
            RunAs::User(name) => {
                self.require_account(name)?;
                Ok(self.users[name].uid)
            }
            RunAs::Id(0) => Err(Error::RunsAsRoot(user.to_string())),
            RunAs::Id(uid) => Ok(*uid),
        }
    }

    /// Checks that a user can enter a directory. One that was given to somebody is closed to
    /// everybody else, and so is all that is in it.
    fn require_open(&self, dir: &Path, uid: u32) -> Result<()> {
        let owner = dir.ancestors().find_map(|dir| self.owners.get(dir));
        match owner.filter(|owner| **owner != uid) {
            None => Ok(()),
            Some(owner) => Err(Error::Failed {
                what: format!("enter {dir:?} as user id {uid}"),
                why: format!("it belongs to user id {owner}, and nobody else may"),
            }),
        }
    }

    fn pace(&self) -> Pace {
        *self.pace.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Finds a service, first starting it again if it died long enough ago.
    fn service(&mut self, name: &ServiceName) -> Result<&mut Service> {
        let service = self
            .services
            .get_mut(&label(name))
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
        self.now(Call::Paths, |_| Paths {
            state_dir: self.dir.join("state"),
            // Directly in the directory, because a socket's path can only be about 100
            // characters long.
            socket: self.dir.join("daemon.sock"),
            daemon_log: Some(self.dir.join("daemon.log")),
            daemon_program: self.daemon_program(),
        })
    }
}

impl Hardware for FakePlatform {
    fn kind(&self) -> Result<MachineKind> {
        self.now(Call::MachineKind, |machine| machine.kind)
    }

    fn cores(&self) -> Result<u32> {
        self.now(Call::Cores, |machine| machine.cores)
    }

    fn memory(&self) -> Result<u64> {
        self.now(Call::Memory, |machine| machine.memory)
    }
}

/// A pretend machine has a guest that says what GitHub's runner says when it waits for a job, and then
/// ends.
#[async_trait]
impl Machines for FakePlatform {
    async fn run(&self, machine: MachineSpec) -> Result<()> {
        let has_translator = self.now(Call::RunMachine, |machine| machine.translator)?;
        let failed = |error: std::io::Error| Error::Failed {
            what: "run a Linux machine".to_owned(),
            why: error.to_string(),
        };
        if machine.translator && !has_translator {
            return Err(failed(std::io::Error::other(
                "the translator for Intel programs is missing",
            )));
        }
        let mut console = fs::File::from(machine.console);
        std::io::Write::write_all(&mut console, b"2027-01-01 00:00:00Z: Listening for Jobs\n")
            .map_err(failed)
    }

    async fn clone_disk(&self, image: &Path, to: &Path, size: u64) -> Result<()> {
        self.now(Call::CloneDisk, |_| ())?;
        crate::machines::copy_disk(image, to, size)
            .map_err(|error| crate::machines::not_cloned(to, &error))
    }

    fn has_translator(&self) -> Result<bool> {
        self.now(Call::HasTranslator, |machine| machine.translator)
    }
}

#[async_trait]
impl Sessions for FakePlatform {
    async fn is_signed_in(&self, uid: u32) -> Result<bool> {
        self.make_on(Call::SignedIn, |machine| {
            Ok(machine.signed_in.contains(&uid))
        })
        .await
    }

    async fn asks_before_ui_tests(&self) -> Result<Option<bool>> {
        self.make_on(Call::AsksBeforeUiTests, |machine| {
            Ok(machine.asks_before_ui_tests)
        })
        .await
    }

    async fn after_a_restart(&self) -> Result<SignIn> {
        self.make_on(Call::AfterARestart, |machine| {
            Ok(machine.after_a_restart.clone())
        })
        .await
    }
}

#[async_trait]
impl Accounts for FakePlatform {
    async fn user(&self, name: &str) -> Result<Option<User>> {
        self.make_on(Call::User, |machine| Ok(machine.users.get(name).cloned()))
            .await
    }

    async fn user_by_id(&self, uid: u32) -> Result<Option<User>> {
        self.make_on(Call::UserById, |machine| {
            Ok(machine.users.values().find(|user| user.uid == uid).cloned())
        })
        .await
    }

    async fn administrators(&self) -> Result<Vec<User>> {
        self.make_on(Call::Administrators, |machine| {
            let users = machine.users.values();
            Ok(users.filter(|user| user.administrator).cloned().collect())
        })
        .await
    }

    async fn control_group(&self) -> Result<Group> {
        self.make_on(Call::ControlGroup, |machine| {
            let group = match machine.administrators_control {
                true => OperatingSystem::MacOs.control_group(),
                false => CONTROL_GROUP,
            };
            Ok(Group {
                name: group.to_owned(),
                gid: machine.control_gid.unwrap_or(CONTROL_GID),
                makes_administrators: machine.administrators_control,
            })
        })
        .await
    }
}

#[async_trait]
impl ManagedUsers for FakePlatform {
    async fn ensure(&self, user: &ManagedUser) -> Result<User> {
        self.make_on(Call::EnsureUser, |machine| {
            self.make_user(machine, user, MadeUser::new)
        })
        .await
    }

    async fn find(&self, name: &str, mark: &Mark) -> Result<Option<User>> {
        self.make_on(Call::FindMadeUser, |machine| {
            let made = machine.made.get(name);
            let is_ours = made.is_some_and(|made| made.carries(mark));
            Ok(machine.users.get(name).filter(|_| is_ours).cloned())
        })
        .await
    }

    async fn list(&self) -> Result<Vec<String>> {
        self.make_on(Call::ListUsers, |machine| {
            Ok(machine.made.keys().cloned().collect())
        })
        .await
    }

    async fn delete(&self, name: &str, mark: &Mark) -> Result<bool> {
        self.make_on(Call::DeleteUser, |machine| {
            if !machine.users.contains_key(name) {
                return Ok(true);
            }
            let made = machine.made.get(name);
            if !made.is_some_and(|made| made.carries(mark)) {
                return Ok(false);
            }
            let mut all = machine.made.clone();
            all.remove(name);
            users::write(&self.dir, &all).map_err(|error| Error::Failed {
                what: format!("delete the user {name:?}"),
                why: error.to_string(),
            })?;
            machine.made = all;
            machine.users.remove(name);
            Ok(true)
        })
        .await
    }
}

#[async_trait]
impl Directories for FakePlatform {
    async fn give(&self, path: &Path, user: &User) -> Result<()> {
        self.make_on(Call::GiveDirectory, |machine| {
            let failed = |why: String| Error::Failed {
                what: format!("give {path:?} to {:?}", user.name),
                why,
            };
            if user.is_root() {
                return Err(Error::RunsAsRoot(user.name.clone()));
            }
            self.require_inside(path)?;
            match DirBuilder::new().mode(0o700).create(path) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                    // Not `is_dir`, which would follow a link.
                    let found = fs::symlink_metadata(path);
                    let found = found.map_err(|error| failed(error.to_string()))?;
                    if !found.is_dir() {
                        return Err(failed("it is not a directory".to_owned()));
                    }
                    match machine.owners.get(path) {
                        Some(owner) if *owner == user.uid => return Ok(()),
                        Some(owner) => {
                            return Err(failed(format!("it belongs to user id {owner}")));
                        }
                        None => {}
                    }
                    let mut entries =
                        fs::read_dir(path).map_err(|error| failed(error.to_string()))?;
                    if entries.next().is_some() {
                        return Err(failed("it is root's, and it is not empty".to_owned()));
                    }
                }
                Err(error) => return Err(failed(error.to_string())),
            }
            // Otherwise a service that really runs as the user could not use it.
            if ProcessIds::current().is_root() {
                lchown(path, Some(user.uid), Some(user.gid))
                    .map_err(|error| failed(error.to_string()))?;
            }
            machine.owners.insert(path.to_owned(), user.uid);
            self.write_owners(machine)
                .map_err(|error| failed(error.to_string()))
        })
        .await
    }

    async fn give_file(&self, path: &Path, user: &str) -> Result<()> {
        self.make_on(Call::GiveFile, |machine| {
            machine.require_account(user)?;
            self.require_inside(path)?;
            let user = &machine.users[user];
            give_file(path, user).map_err(|error| Error::Failed {
                what: format!("give {path:?} to {:?}", user.name),
                why: error.to_string(),
            })
        })
        .await
    }

    async fn remove_empty(&self, path: &Path) -> Result<bool> {
        self.make_on(Call::RemoveDirectory, |machine| {
            self.require_inside(path)?;
            let removed = match fs::remove_dir(path) {
                Err(error) if error.kind() == ErrorKind::DirectoryNotEmpty => return Ok(false),
                Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
                removed => removed,
            };
            removed
                .and_then(|()| {
                    machine.owners.remove(path);
                    self.write_owners(machine)
                })
                .map_err(|error| Error::Failed {
                    what: format!("remove {path:?}"),
                    why: error.to_string(),
                })?;
            Ok(true)
        })
        .await
    }
}

/// Really gives it away if this process is root, because then services really run as that user.
fn give_file(path: &Path, user: &User) -> std::io::Result<()> {
    // Without waiting for the other side of a pipe, if that is what it is.
    let flags = OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let file = OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .custom_flags(flags.bits().cast_signed())
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("it is not a file"));
    }
    file.set_permissions(Permissions::from_mode(0o600))?;
    if ProcessIds::current().is_root() {
        fchown(&file, Some(user.uid), Some(user.gid))?;
    }
    Ok(())
}

/// The one program that may run in `/`.
const KILL: &str = "/bin/kill";

impl FakePlatform {
    /// Finds the program that a command runs, if the command may run at all.
    fn program_for(&self, machine: &mut Machine, command: &Command) -> Result<Program> {
        let Command {
            user,
            program,
            args,
            env,
            working_dir,
        } = command;
        command.check()?;
        let uid = machine.require_uid(user)?;
        // This one works on no files, so it may run where every machine has a directory. Anything else
        // there would be a mistake that could reach somebody's disk.
        if (&**working_dir, &**program) != (Path::new("/"), Path::new(KILL)) {
            self.require_inside(working_dir)?;
        }
        if !working_dir.is_dir() {
            return Err(Error::Failed {
                what: format!("run {program:?}"),
                why: format!("{working_dir:?} is not a directory"),
            });
        }
        machine.require_open(working_dir, uid)?;
        let script = || {
            self.require_inside(program).ok()?;
            let there = program.is_file();
            let name = program.file_name()?.to_str()?;
            machine.scripts.get(name).filter(|_| there)
        };
        let found = machine.programs.get(program).or_else(script).cloned();
        let found = found.ok_or_else(|| Error::NoSuchProgram(program.clone()))?;
        if machine.ran.len() == REMEMBERED {
            machine.ran.pop_front();
        }
        machine.ran.push_back(Ran {
            user: user.clone(),
            program: program.clone(),
            args: args.clone(),
            env: env.iter().map(|(name, _)| name.to_owned()).collect(),
            working_dir: working_dir.clone(),
        });
        Ok(found)
    }
}

#[async_trait]
impl Exec for FakePlatform {
    async fn run(&self, command: Command) -> Result<Output> {
        self.make(Call::Run, async {
            // The lock is released before the program runs, so programs run side by side and can
            // use the machine.
            let program = self.program_for(&mut self.machine(), &command)?;
            let mut output = program(self.clone(), command).await;
            keep_end(&mut output.stdout);
            keep_end(&mut output.stderr);
            Ok(output)
        })
        .await
    }
}

/// The services that exist only in memory.
impl Machine {
    fn create(&mut self, spec: ServiceSpec) {
        let stopped = Service {
            spec: spec.clone(),
            process: Process::Stopped,
            runs: 0,
        };
        self.services.insert(label(&spec.name), stopped);
    }

    fn start(&mut self, name: &ServiceName) -> Result<()> {
        let service = self.service(name)?;
        if let Process::Stopped = service.process {
            service.process = Process::Running;
            service.runs = 1;
        }
        Ok(())
    }

    fn inspect(&mut self, name: &ServiceName) -> Option<ServiceStatus> {
        let service = self.service(name).ok()?;
        let state = match service.process {
            Process::Stopped => ServiceState::Stopped,
            Process::Running => ServiceState::Running,
            Process::Dead { .. } => ServiceState::Restarting,
        };
        let runs = service.runs;
        Some(ServiceStatus { state, runs })
    }
}

impl FakePlatform {
    /// Finds a service, in memory or real.
    fn require_service(&self, name: &ServiceName) -> Result<ServiceSpec> {
        let found = self.service(name);
        found.ok_or_else(|| Error::NoSuchService(name.clone()))
    }
}

fn failed(verb: &str, name: &ServiceName) -> impl FnOnce(std::io::Error) -> Error {
    let what = format!("{verb} the service for {name}");
    move |error| Error::Failed {
        what,
        why: error.to_string(),
    }
}

#[async_trait]
impl Supervisor for FakePlatform {
    async fn create(&self, service: ServiceSpec) -> Result<()> {
        self.make(Call::CreateService, async {
            service.check()?;
            self.machine().require_account(&service.user)?;
            self.require_inside(&service.working_dir)?;
            self.require_inside(&service.output)?;
            if self.service(&service.name).is_some() {
                return Err(Error::ServiceExists(service.name));
            }
            let name = service.name.clone();
            match self.real_services() {
                Some(real) => real.create(service).map_err(failed("create", &name)),
                None => {
                    self.machine().create(service);
                    Ok(())
                }
            }
        })
        .await
    }

    async fn start(&self, name: &ServiceName) -> Result<()> {
        self.make(Call::StartService, async {
            let ServiceSpec { user, session, .. } = self.require_service(name)?;
            if session.is_some_and(|uid| !self.machine().signed_in.contains(&uid)) {
                let why = std::io::Error::other(format!("{user} is not signed in"));
                return Err(failed("start", name)(why));
            }
            self.machine().require_account(&user)?;
            let real = self.real_services();
            let user = self.machine().users.get(&user).cloned();
            match real.zip(user) {
                Some((real, user)) => {
                    let started = real.start(name, &user).await;
                    started.map_err(failed("start", name))
                }
                None => self.machine().start(name),
            }
        })
        .await
    }

    async fn stop(&self, name: &ServiceName) -> Result<()> {
        self.make(Call::StopService, async {
            self.require_service(name)?;
            match self.real_services() {
                Some(real) => real.stop(name).await.map_err(failed("stop", name)),
                None => {
                    self.machine().service(name)?.process = Process::Stopped;
                    Ok(())
                }
            }
        })
        .await
    }

    async fn remove(&self, name: &ServiceName) -> Result<()> {
        self.make(Call::RemoveService, async {
            self.require_service(name)?;
            match self.real_services() {
                Some(real) => real.remove(name).await.map_err(failed("remove", name)),
                None => {
                    self.machine().services.remove(&label(name));
                    Ok(())
                }
            }
        })
        .await
    }

    async fn inspect(&self, name: &ServiceName) -> Result<Option<ServiceStatus>> {
        self.make(Call::InspectService, async {
            Ok(match self.real_services() {
                Some(real) => real.inspect(name),
                None => self.machine().inspect(name),
            })
        })
        .await
    }

    async fn list(&self) -> Result<Vec<ServiceName>> {
        self.make(Call::ListServices, async {
            Ok(match self.real_services() {
                Some(real) => real.list(),
                None if self.daemon_process().is_some() => {
                    let recorded = services::recorded(&self.dir);
                    recorded.map_err(|error| Error::Failed {
                        what: "list the services".to_owned(),
                        why: error.to_string(),
                    })?
                }
                None => {
                    let machine = self.machine();
                    let names = machine.services.keys().filter_map(|label| runner_of(label));
                    names.collect()
                }
            })
        })
        .await
    }
}

/// The daemon's service in memory. It is among the others, under its own label.
impl Machine {
    fn install_daemon(&mut self, program: &Path, version: &str, dir: &Path) -> Result<()> {
        let spec = ServiceSpec {
            name: "daemon".parse()?,
            user: "root".to_owned(),
            session: None,
            program: program.to_owned(),
            args: daemon_service::arguments(dir),
            env: Environment::new(),
            working_dir: dir.to_owned(),
            output: dir.join("daemon.log"),
        };
        let service = Service {
            spec,
            process: Process::Running,
            runs: 1,
        };
        self.services.insert(DAEMON_SERVICE.to_owned(), service);
        self.daemon_version = Some(version.to_owned());
        Ok(())
    }

    fn inspect_daemon(&self) -> Option<DaemonServiceStatus> {
        let service = self.services.get(DAEMON_SERVICE)?;
        Some(DaemonServiceStatus {
            program: service.spec.program.clone(),
            version: self.daemon_version.clone(),
            running: matches!(service.process, Process::Running),
        })
    }
}

fn daemon_failed(verb: &str) -> impl FnOnce(std::io::Error) -> Error {
    let what = format!("{verb} the daemon's service");
    move |error| Error::Failed {
        what,
        why: error.to_string(),
    }
}

#[async_trait]
impl DaemonService for FakePlatform {
    fn caller_is_root(&self) -> bool {
        self.machine().caller_is_root
    }

    async fn changeable_by_others(&self, program: &Path) -> Result<Option<PathBuf>> {
        self.make_on(Call::ChangeableByOthers, |machine| {
            require_absolute(program)?;
            Ok(machine.changeable(program))
        })
        .await
    }

    async fn install(&self, program: &Path, version: &str) -> Result<()> {
        self.make(Call::InstallDaemon, async {
            require_absolute(program)?;
            let copy = self.installed_copy()?;
            match self.daemon_process() {
                Some(real) => {
                    let grace = self.machine().pace().stop_grace;
                    let installed = real.install(program, version, &copy, grace).await;
                    installed.map_err(daemon_failed("install"))
                }
                None => {
                    let prepared = copy.prepare(program);
                    let copied = prepared.and_then(|prepared| prepared.put_in_place());
                    copied.map_err(daemon_failed("install"))?;
                    let mut machine = self.machine();
                    machine.install_daemon(copy.path(), version, &self.dir)
                }
            }
        })
        .await
    }

    async fn restart(&self) -> Result<()> {
        self.make(Call::RestartDaemon, async {
            let found = match self.daemon_process() {
                Some(real) => {
                    let grace = self.machine().pace().stop_grace;
                    let restarted = real.restart(grace).await;
                    restarted.map_err(daemon_failed("restart"))?
                }
                None => match self.machine().services.get_mut(DAEMON_SERVICE) {
                    Some(service) => {
                        service.process = Process::Running;
                        service.runs += 1;
                        true
                    }
                    None => false,
                },
            };
            found.then_some(()).ok_or(Error::DaemonNotInstalled)
        })
        .await
    }

    async fn stop(&self) -> Result<()> {
        self.make(Call::StopDaemon, async {
            let last_act = self.machine().last_act.take();
            if let Some(act) = last_act {
                act(self.clone()).await;
            }
            match self.daemon_process() {
                Some(real) => {
                    let grace = self.machine().pace().stop_grace;
                    real.stop(grace).await.map_err(daemon_failed("stop"))
                }
                None => {
                    if let Some(service) = self.machine().services.get_mut(DAEMON_SERVICE) {
                        service.process = Process::Stopped;
                    }
                    Ok(())
                }
            }
        })
        .await
    }

    async fn remove(&self) -> Result<()> {
        self.make(Call::RemoveDaemon, async {
            match self.daemon_process() {
                Some(real) => {
                    let grace = self.machine().pace().stop_grace;
                    let removed = real.remove(grace).await;
                    removed.map_err(daemon_failed("remove"))?;
                    // The newest one stays with the pretend machine, to be looked at.
                    let log = DaemonLog::at(self.dir.join("daemon.log"));
                    let deleted = log.delete_older();
                    deleted.map_err(daemon_failed("delete the log of"))?;
                }
                None => {
                    self.machine().services.remove(DAEMON_SERVICE);
                }
            }
            // Last, so that there is never a service without its program.
            let removed = self.installed_copy()?.remove();
            removed.map_err(daemon_failed("delete the program of"))
        })
        .await
    }

    async fn inspect(&self) -> Result<Option<DaemonServiceStatus>> {
        self.make(Call::InspectDaemon, async {
            match self.daemon_process() {
                Some(real) => real.inspect().map_err(daemon_failed("look at")),
                None => Ok(self.machine().inspect_daemon()),
            }
        })
        .await
    }
}
