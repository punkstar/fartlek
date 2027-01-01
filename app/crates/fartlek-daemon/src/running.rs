//! Running a runner: its service, the operations that start and stop it, and looking after it
//! while it runs (RUN-30 to RUN-36).
//!
//! The steps have the names they have in `specs/runners/lifecycle.tla`, where a runner that is
//! stopped has no service at all. So starting one makes its service, from what the runner's record
//! says at that moment, and stopping one removes it.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use fartlek_core::Secret;
use fartlek_core::operation::{Failure, Plan, Reason, RequestedBy, StepPlan, Subject, SubjectKind};
use fartlek_core::package::MachineKind;
use fartlek_core::runner::log::{LOG_IN, RUNNER_IN};
use fartlek_core::runner::{
    Blocked, Deaths, Failed, Lost, Rec, Runner, RunnerName, State, drain_timed_out, environment,
    service_environment,
};
use fartlek_platform::{
    Environment, Error, Platform, ServiceName, ServiceSpec, ServiceState, ServiceStatus, User,
};
use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use crate::accounts::{Unusable, usable_user};
use crate::linux::Linux;
use crate::listening::Listener;
use crate::logs;
use crate::machine::{ENV_IN, PLAN_IN};
use crate::operations::{Kinds, Operations, Taken, Work};
use crate::problem::Problem;
use crate::runners::Runners;
use crate::storage::{Storage, not_prepared};

mod reconciling;
mod signed_out;
mod unplugged;

const DRAIN: &str = "drain";
const START: &str = "start";
const STOP: &str = "stop";

/// How often the daemon looks after the runners, which is also how often it reconciles (RUN-40). It
/// is less than the service manager waits before it starts one again, so a runner that keeps dying is
/// found while it is dead.
const LOOK_EVERY: Duration = Duration::from_secs(5);

/// How long someone who cannot wait waits for a drain to make room. It does nothing but store that it
/// has ended.
const MAKING_ROOM: Duration = Duration::from_secs(5);

/// The runners' services. Clones are the same ones.
#[derive(Clone)]
pub struct Services(Arc<Inner>);

struct Inner {
    runners: Runners,
    listener: Listener,
    platform: Platform,
    machine: MachineKind,
    storage: Storage,
    linux: Linux,
    /// This program, which is also the shim.
    program: PathBuf,
    /// Where the services start, and where what they print themselves goes.
    started_in: PathBuf,
    watched: Mutex<HashMap<RunnerName, Watched>>,
    said: Mutex<reconciling::Said>,
}

/// What the daemon remembers of a runner from one look to the next.
#[derive(Default)]
struct Watched {
    /// `None` until its service was looked at.
    deaths: Option<Deaths>,
    /// Whether the log says already that it cannot be started.
    complained: bool,
}

/// What a runner needs when it is looked after.
#[derive(Debug, PartialEq, Eq)]
enum Need {
    Nothing,
    /// It should be running, and has no service that does: the model's `RecStart`.
    Start,
    /// It is blocked, and has a service.
    Stop,
    /// Its storage is not there, or the user whose desktop it needs is not signed in, and its record
    /// does not say so.
    Block(Blocked),
    /// Its storage is there, and had gone since its process was started (STO-24).
    StartAnew,
    /// It died too often (RUN-35).
    GiveUp,
    /// It ended because its registration is no use any more (RUN-42).
    Repair(Lost),
    /// A Linux runner says why it has no machine, or that it will have one again, and its record does
    /// not say so (LNX-35).
    Say(Option<(Blocked, String)>),
}

impl Services {
    pub fn new(
        runners: Runners,
        platform: Platform,
        machine: MachineKind,
        storage: Storage,
        linux: Linux,
        program: PathBuf,
        started_in: PathBuf,
    ) -> Self {
        Self(Arc::new(Inner {
            listener: Listener::new(runners.clone(), storage.clone()),
            runners,
            platform,
            machine,
            storage,
            linux,
            program,
            started_in,
            watched: Mutex::default(),
            said: Mutex::default(),
        }))
    }

    pub fn storage(&self) -> &Storage {
        &self.0.storage
    }

    pub fn listener(&self) -> &Listener {
        &self.0.listener
    }

    pub fn kinds(&self) -> Kinds {
        let kind = |kind: &'static str| {
            let this = self.clone();
            let restore = move |request: &str| {
                let (name, change) = Change::read(kind, request)?;
                Some(Arc::new(this.changing(name, change)) as Arc<dyn Work>)
            };
            (kind, Box::new(restore) as _)
        };
        Kinds::from(KINDS.map(kind))
    }

    /// Whether [`change`](Self::change) would start its operation now.
    pub fn check(
        &self,
        operations: &Operations,
        name: &str,
        change: Change,
    ) -> Result<(), Problem> {
        let runner = self.0.runners.hub().runner(name);
        let runner = runner.ok_or(Problem::NoSuchRunner)?;
        let free = operations.claims().check_free(&subject(runner.name()));
        let makes_room = change.cannot_wait() && self.0.listener.drains().has(runner.name());
        if let (Err(Taken(holder)), false) = (free, makes_room) {
            return Err(Problem::Busy(holder));
        }
        ready(&runner)
    }

    /// Starts the operation that starts or stops a runner, or both.
    ///
    /// While a runner is drained, that is the operation in progress on it, and nothing else can be
    /// (DMN-41). Only what is to happen at once does not wait for a wait: the drain ends first, and
    /// its operation with it (RUN-51).
    pub async fn change(
        &self,
        operations: &Operations,
        name: &str,
        change: Change,
        requested_by: RequestedBy,
    ) -> Result<u64, Problem> {
        let runner = self.0.runners.hub().runner(name);
        let runner = runner.ok_or(Problem::NoSuchRunner)?;
        if change.cannot_wait() {
            self.make_room(operations, runner.name()).await;
        }
        let work = Arc::new(self.changing(runner.name().clone(), change));
        let this = self.clone();
        // Asked once nothing else can be changing it.
        let save = async move |operation| {
            let runner = this.0.runners.hub().runner(runner.name().as_str());
            let runner = runner.ok_or(Problem::NoSuchRunner)?;
            ready(&runner)?;
            Ok(this.0.runners.store().save_operation(&operation).await?)
        };
        operations.start_with(work, None, requested_by, save).await
    }

    /// Ends a drain of this runner, and the operation that it is part of, for something that cannot
    /// wait. If that takes too long, whoever comes next is told who has the claim.
    pub async fn make_room(&self, operations: &Operations, name: &RunnerName) {
        if !self.0.listener.drains().replace(name) {
            return;
        }
        let subject = subject(name);
        let made_room = async {
            while !operations.claims().is_free(&subject) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let _ = tokio::time::timeout(MAKING_ROOM, made_room).await;
    }

    fn changing(&self, name: RunnerName, change: Change) -> Changing {
        Changing {
            services: self.clone(),
            name,
            change,
        }
    }

    /// Makes sure that a runner's service is there and started, and that its record says so. If
    /// its storage is not there, the account's user is gone, or is not signed in when it needs a
    /// desktop, it is blocked instead (RUN-36, GUI-4).
    pub async fn start(&self, name: &RunnerName) -> Result<(), Failure> {
        // First, because without its storage nothing else about it can be believed (STO-22).
        if self.0.storage.check().await.is_err() {
            return self.block(name, Blocked::StorageUnavailable).await;
        }
        let started = self.start_on_storage(name).await;
        // It may have gone meanwhile, and then that is why.
        if started.is_err() && self.0.storage.check().await.is_err() {
            return self.block(name, Blocked::StorageUnavailable).await;
        }
        // So may the session.
        if started.is_err()
            && self
                .lacks_session(&*self.runner(name)?)
                .await
                .unwrap_or(false)
        {
            return self.block(name, Blocked::SessionRequired).await;
        }
        started
    }

    async fn start_on_storage(&self, name: &RunnerName) -> Result<(), Failure> {
        let runner = self.runner(name)?;
        if *runner.state() == State::Blocked(Blocked::StorageUnavailable) {
            // If it still has a process, that is from before, and what it has open is gone.
            self.remove(name).await?;
        }
        let accounts = &*self.0.platform.accounts;
        let account = runner.identity().account();
        let user = match usable_user(accounts, self.0.runners.hub(), account).await {
            Ok(user) => user,
            Err(Unusable::UserGone(_)) => {
                self.remove(name).await?;
                return self
                    .save(name, |runner, now| {
                        runner.blocked(Blocked::AccountMissing, now);
                    })
                    .await;
            }
            Err(unusable) => return Err(unusable.failure(name, &try_again(name))),
        };
        if self.lacks_session(&runner).await? {
            return self.block(name, Blocked::SessionRequired).await;
        }
        let service = service_name(name)?;
        let supervisor = &self.0.platform.supervisor;
        let failed = |error| failed("starting its service", &error);
        let status = supervisor.inspect(&service).await.map_err(failed)?;
        // Before anything is started. If the storage goes from here on, that counts for this one too.
        let losses = self.0.storage.losses();
        let runs = status.is_some_and(|status| status.state != ServiceState::Stopped);
        let outlived = runs && self.has_outlived(&runner);
        if outlived {
            self.say_outlived(name)?;
        }
        let runs = runs && !outlived;
        if !runs {
            // Only whether it is there. Root does not look inside.
            let dir = fs::symlink_metadata(self.directory(name));
            if !dir.is_ok_and(|found| found.is_dir()) {
                if self.0.storage.check().await.is_err() {
                    return self.block(name, Blocked::StorageUnavailable).await;
                }
                // Its registration was among them, so starting it can never work (RUN-42).
                let why = "its files are not on this machine".to_owned();
                self.fail(name, Failed::RegistrationLost, why.clone())
                    .await?;
                return Err(Failure {
                    reason: Reason::StepFailed,
                    why,
                    next: format!("To install it again, run `fartlek repair {name}`."),
                });
            }
            if status.is_some() {
                // It has lost its files, or was made by a start that was interrupted. What it was made
                // from may have changed.
                supervisor.remove(&service).await.map_err(failed)?;
            }
            // What it printed before is not from the one that is started now.
            self.0.listener.has_no_process(name).await;
            let now = self.runner(name)?;
            if now.is_live() && *now.state() != State::Starting {
                // It has lost its service, so it is neither idle nor busy any more.
                self.save(name, Runner::died).await?;
            }
            let spec = self.describe(&runner, service.clone(), &user).await?;
            supervisor.create(spec).await.map_err(failed)?;
            self.watched().insert(
                name.clone(),
                Watched {
                    deaths: Some(Deaths::default()),
                    complained: false,
                },
            );
            supervisor.start(&service).await.map_err(failed)?;
        }
        // Together, so that whoever watches is told once. A daemon that dies before this makes the next
        // one start the runner once more, and nothing worse.
        let started = |runner: &mut Runner, now| {
            runner.started(now);
            if !runs {
                runner.storage_losses = losses;
            }
        };
        self.save(name, started).await
    }

    /// Makes sure that a runner has no service.
    pub async fn remove(&self, name: &RunnerName) -> Result<(), Failure> {
        self.remove_service(name).await?;
        self.0.listener.has_no_process(name).await;
        self.watched().remove(name);
        Ok(())
    }

    async fn remove_service(&self, name: &RunnerName) -> Result<(), Failure> {
        let service = service_name(name)?;
        // It is asked at once, because it looks by itself.
        match self.0.platform.supervisor.remove(&service).await {
            Ok(()) | Err(Error::NoSuchService(_)) => Ok(()),
            Err(error) => Err(failed("stopping its service", &error)),
        }
    }

    /// The same for one that is being removed, and deletes what its service printed itself. That is not
    /// on the storage root, so it goes also when the runner's data stays.
    pub async fn remove_for_good(&self, name: &RunnerName) -> Result<(), Failure> {
        self.remove(name).await?;
        let removed = logs::remove_caught(&self.0.started_in, name);
        let removed = removed.and_then(|()| self.0.linux.remove_files(name));
        removed.map_err(|error| Failure {
            reason: Reason::StepFailed,
            why: format!("deleting what its service printed failed: {error}"),
            next: "Run the command again.".to_owned(),
        })
    }

    /// The same as [`Services::remove`], and records that it is meant to be stopped.
    pub async fn stop(&self, name: &RunnerName) -> Result<(), Failure> {
        self.remove(name).await?;
        self.save(name, Runner::stopped).await
    }

    /// Returns once a runner runs no job, as far as anyone can tell at that moment, so that it can be
    /// stopped (RUN-50). It fails if that takes too long (RUN-51), or if somebody cannot wait.
    ///
    /// A job that comes right after another is waited for as well (RUN-52): the last thing this does
    /// is to look for one. What nobody can see is a job that GitHub has sent and that the runner has
    /// not printed yet.
    async fn drain(&self, name: &RunnerName, wait: Wait) -> Result<(), Failure> {
        let listener = &self.0.listener;
        // From now on a job that starts makes it draining.
        let mut drain = listener.drains().begin(name);
        loop {
            if !self.0.storage.is_available() || self.has_outlived(&*self.runner(name)?) {
                // Its job is lost, so there is nothing to wait for any more (STO-24).
                self.say_lost_job(name, Blocked::StorageUnavailable)?;
                return Ok(());
            }
            let heard_all = listener.listen(name).await;
            let runner = self.runner(name)?;
            // One of which something was missed may run a job, and is waited for (RUN-99).
            if heard_all && !runner.state().is_busy() {
                return Ok(());
            }
            if matches!(runner.state(), State::Busy { .. }) {
                self.save(name, |runner, now| runner.drains(true, now))
                    .await?;
            }
            if drain.looks_at_service() {
                // If nobody can tell, it is asked again.
                if self.lacks_session(&runner).await.unwrap_or(false) {
                    // As with its storage (GUI-11).
                    return self.say_lost_job(name, Blocked::SessionRequired);
                }
                if !self.may_run_a_job(name).await? {
                    return Ok(());
                }
            }
            let rest = wait.until.duration_since(SystemTime::now());
            let rest = rest.unwrap_or_default();
            if rest.is_zero() {
                return Err(drain_timed_out(name, wait.limit));
            }
            if !drain.goes_on(rest).await {
                return Err(Failure {
                    reason: Reason::Replaced,
                    why: "while it waited for the runner's job to end, somebody asked for the \
                          runner to be stopped at once"
                        .to_owned(),
                    next: format!("To see how the runner is now, run `fartlek status {name}`."),
                });
            }
        }
    }

    /// Whether a runner has a service that has not been stopped. Without one it runs no job, whatever
    /// it said last.
    async fn may_run_a_job(&self, name: &RunnerName) -> Result<bool, Failure> {
        let service = service_name(name)?;
        Ok(match self.0.platform.supervisor.inspect(&service).await {
            Ok(status) => status.is_some_and(|status| status.state != ServiceState::Stopped),
            // It may take hours, and this is asked again.
            Err(_) => true,
        })
    }

    /// The runner's own directory.
    pub fn directory(&self, name: &RunnerName) -> PathBuf {
        self.0.storage.root().runner(name)
    }

    /// What a runner's service is, right now (RUN-30, RUN-31, RUN-33, ACC-30).
    async fn describe(
        &self,
        runner: &Runner,
        service: ServiceName,
        user: &User,
    ) -> Result<ServiceSpec, Failure> {
        let name = runner.name();
        let failed = |why: String| Failure {
            reason: Reason::StepFailed,
            why,
            next: try_again(name),
        };
        let root = self.0.storage.prepare();
        let root = root.map_err(|error| not_prepared(error, &try_again(name)))?;
        let log = root.log(name);
        let prepared = logs::prepare(&*self.0.platform.directories, &log, &user.name).await;
        prepared.map_err(|error| {
            tracing::error!(runner = %name, "{error}");
            failed(format!("{log:?} cannot be used for its log"))
        })?;
        let started_in = &self.0.started_in;
        let caught = logs::caught(started_in, name);
        let directories = &*self.0.platform.directories;
        let prepared = logs::prepare_caught(directories, started_in, name, &user.name).await;
        prepared.map_err(|error| {
            tracing::error!(runner = %name, "{error}");
            failed(format!(
                "{caught:?} cannot be used for what its service prints"
            ))
        })?;
        if runner.identity().linux()
            && let Some(spec) = self.describe_linux(runner, &service, user, &log).await?
        {
            return Ok(spec);
        }
        let home = user.home.to_string_lossy();
        let account = self.0.runners.hub().account(runner.identity().account());
        let path = account
            .as_ref()
            .and_then(|known| known.account.path.as_ref());
        let own = environment(self.0.machine, &user.name, &home, path, &runner.settings);
        let mut env = Environment::new();
        for (variable, value) in service_environment(own) {
            env.set(variable, value);
        }
        // Not listed as the runner's, so the shim keeps it to itself.
        env.set(LOG_IN, log.to_string_lossy());
        env.set(RUNNER_IN, self.directory(name).to_string_lossy());
        Ok(ServiceSpec {
            name: service,
            user: user.name.clone(),
            session: runner.identity().gui().then_some(user.uid),
            program: self.0.program.clone(),
            args: vec!["shim".into(), name.as_str().into()],
            env,
            working_dir: started_in.clone(),
            output: caught,
        })
    }

    /// The same for a Linux runner, whose service runs one machine after another. Its jobs are not on this
    /// Mac, so its process gets nothing that they would (LNX-27). `None` on a pretend machine.
    async fn describe_linux(
        &self,
        runner: &Runner,
        service: &ServiceName,
        user: &User,
        log: &Path,
    ) -> Result<Option<ServiceSpec>, Failure> {
        let name = runner.name();
        let failed = |why: String| Failure {
            reason: Reason::StepFailed,
            why,
            next: try_again(name),
        };
        let Inner {
            linux,
            platform,
            started_in,
            program,
            ..
        } = &*self.0;
        let Some(plan) = linux.write_plan(runner).map_err(failed)? else {
            return Ok(None);
        };
        // What it said before is not so any more.
        let waiting = linux.waiting(name);
        let emptied = match fs::remove_file(&waiting) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(error.to_string()),
            _ => Ok(()),
        };
        emptied.map_err(|why| failed(format!("{waiting:?} could not be emptied: {why}")))?;
        let given = platform.directories.give_file(&waiting, &user.name).await;
        given.map_err(|error| {
            tracing::error!(runner = %name, "{error}");
            failed(format!("{waiting:?} cannot be given to its user"))
        })?;
        let variables = runner.settings.env.iter();
        let variables: BTreeMap<_, _> = variables
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        let variables = serde_json::to_string(&variables).map_err(|e| failed(e.to_string()))?;
        let mut env = Environment::new();
        env.set(PLAN_IN, plan.to_string_lossy());
        env.set(ENV_IN, variables);
        env.set(LOG_IN, log.to_string_lossy());
        Ok(Some(ServiceSpec {
            name: service.clone(),
            user: user.name.clone(),
            session: None,
            program: program.clone(),
            args: vec!["machine".into(), name.as_str().into()],
            env,
            working_dir: started_in.clone(),
            output: logs::caught(started_in, name),
        }))
    }

    /// A runner's log.
    pub fn log_directory(&self, name: &RunnerName) -> PathBuf {
        self.0.storage.root().log(name)
    }

    /// Looks after the runners now (DMN-7), and goes on for as long as the daemon runs.
    pub fn keep_looking(&self, operations: &Operations) {
        let this = self.clone();
        let looking = operations.clone();
        operations.now_and_every(LOOK_EVERY, move || {
            let (this, operations) = (this.clone(), looking.clone());
            async move { this.look(&operations).await }
        });
    }

    /// Makes the machine match the store, once (RUN-40). It removes the services that no runner
    /// should have. Then it looks at every runner: gives up on one that keeps dying (RUN-35) or that
    /// has lost its registration (RUN-42), stops one that is blocked, and starts one that should be
    /// running and is not, also because it is not blocked any more (RUN-6, RUN-36).
    ///
    /// Whether the storage root is there is found out first. If it is not, runners are blocked, and
    /// nothing is taken for lost (STO-22).
    ///
    /// A runner that something else is changing is left for the next time (RUN-45). Nothing here
    /// asks GitHub anything (RUN-41). When nothing is wrong, nothing is stored.
    pub async fn look(&self, operations: &Operations) {
        if self.0.storage.check().await.is_err() {
            self.block_all(operations).await;
        }
        self.remove_strays(operations).await;
        for runner in self.0.runners.hub().runners() {
            let name = runner.name();
            if let Err(failure) = self.look_at(operations, name).await {
                self.complain(name, "A runner needs help.", &failure);
            }
        }
        self.report_orphans(operations).await;
    }

    /// Says what cannot be done for a runner, once and not at every look.
    fn complain(&self, name: &RunnerName, what: &str, failure: &Failure) {
        let mut watched = self.watched();
        let watched = watched.entry(name.clone()).or_default();
        if !watched.complained {
            tracing::warn!(runner = %name, why = failure.why, "{what}");
            watched.complained = true;
        }
    }

    async fn look_at(&self, operations: &Operations, name: &RunnerName) -> Result<(), Failure> {
        self.notice_death(name).await?;
        if self.need(name).await? == Need::Nothing {
            return Ok(());
        }
        // This counts as an operation on the runner (RUN-45). If there is another, the next look
        // comes back to it.
        let Ok(_claim) = operations.claims().take(&subject(name), None) else {
            return Ok(());
        };
        // It may have changed before the claim was taken.
        let mut need = self.need(name).await?;
        if need == Need::Stop {
            self.remove(name).await?;
            tracing::info!(runner = %name, "A blocked runner was stopped.");
            // What blocked it may be over already.
            need = self.need(name).await?;
        }
        // What looks lost may only be on a volume that has gone (STO-22).
        if matches!(need, Need::GiveUp | Need::Repair(_)) {
            if self.0.storage.check().await.is_err() {
                need = Need::Block(Blocked::StorageUnavailable);
            } else if self.lacks_session(&*self.runner(name)?).await? {
                need = Need::Block(Blocked::SessionRequired);
            }
        }
        match need {
            Need::Nothing | Need::Stop => Ok(()),
            Need::Block(by) => self.block(name, by).await,
            Need::StartAnew => {
                self.say_outlived(name)?;
                // It is blocked as if somebody had looked while its storage was not there, so that it
                // is stopped and started again whoever goes on with it.
                self.block(name, Blocked::StorageUnavailable).await?;
                self.start(name).await
            }
            Need::Start => {
                self.start(name).await?;
                if !matches!(self.runner(name)?.state(), State::Blocked(_)) {
                    tracing::info!(runner = %name, "A runner was started.");
                }
                Ok(())
            }
            Need::Say(waits) => {
                if let Some((_, why)) = &waits {
                    tracing::info!(runner = %name, why, "A Linux runner has no machine.");
                }
                let say = |runner: &mut Runner, now| {
                    runner.waits(waits, now);
                };
                self.save(name, say).await
            }
            Need::GiveUp => self.fail(name, Failed::KeepsDying, Deaths::why()).await,
            // The model's `RecLost`. Only a person can register it again (RUN-41).
            Need::Repair(lost) => {
                let why = lost.why().to_owned();
                self.fail(name, Failed::RegistrationLost, why).await
            }
        }
    }

    async fn fail(&self, name: &RunnerName, reason: Failed, why: String) -> Result<(), Failure> {
        self.remove(name).await?;
        tracing::warn!(runner = %name, why, "A runner was stopped.");
        let state = State::Failed { reason, why };
        self.save(name, move |runner, now| runner.enter(state, now))
            .await
    }

    /// Notices that a runner does not do any more what it said, because its process has ended. The
    /// service manager waits longer than a look takes to come round before it starts the next one,
    /// so it is seen while it is dead.
    async fn notice_death(&self, name: &RunnerName) -> Result<(), Failure> {
        let service = service_name(name)?;
        let dead = async || {
            let status = self.0.platform.supervisor.inspect(&service).await;
            let status = status.map_err(|error| failed("looking at its service", &error))?;
            let dead = |status: &ServiceStatus| status.state == ServiceState::Restarting;
            Ok::<_, Failure>(status.filter(dead).map(|status| status.runs))
        };
        let runner = self.runner(name)?;
        if !runner.is_live() || *runner.state() == State::Starting {
            return Ok(());
        }
        let Some(runs) = dead().await? else {
            return Ok(());
        };
        if self.0.storage.check().await.is_err() || self.lacks_session(&runner).await? {
            // That is why it died, and the look goes on from there.
            return Ok(());
        }
        let still = async || matches!(dead().await, Ok(Some(now)) if now == runs);
        self.0.listener.has_died(name, still).await;
        Ok(())
    }

    async fn need(&self, name: &RunnerName) -> Result<Need, Failure> {
        let runner = self.runner(name)?;
        let state = runner.state();
        if state.rec() != Rec::Running {
            return Ok(Need::Nothing);
        }
        let waits = *state == State::Blocked(Blocked::StorageUnavailable);
        // The service of a Linux runner without a machine goes on, and tries again by itself.
        let has_ended = matches!(state, State::Blocked(by) if !by.goes_on());
        // One that never had a directory is only a record, as a pretend machine has them.
        let has_files = runner.uid.is_some();
        let has_storage = self.0.storage.is_available();
        if has_files && !has_storage && !waits {
            return Ok(Need::Block(Blocked::StorageUnavailable));
        }
        // It has ended with the session, so nothing that its service says counts against it (GUI-11).
        let is_signed_out = has_files && self.lacks_session(&runner).await?;
        if is_signed_out && !has_ended {
            return Ok(Need::Block(Blocked::SessionRequired));
        }
        let waits_for_session = *state == State::Blocked(Blocked::SessionRequired);
        let service = service_name(name)?;
        let status = self.0.platform.supervisor.inspect(&service).await;
        let status = status.map_err(|error| failed("looking at its service", &error))?;
        // First, because whatever it did after that is not its own fault.
        let has_process = status.is_some_and(|status| status.state != ServiceState::Stopped);
        if has_process && !has_ended && self.has_outlived(&runner) {
            return Ok(Need::StartAnew);
        }
        let dead = |status: ServiceStatus| status.state == ServiceState::Restarting;
        // A Linux runner has no registration of its own that it could lose.
        if status.is_some_and(dead)
            && !has_ended
            && !runner.identity().linux()
            && let Some(lost) = self.0.listener.lost(name).await
        {
            return Ok(Need::Repair(lost));
        }
        let runs = status.is_some_and(|status| status.state != ServiceState::Stopped);
        if runs
            && !has_ended
            && let Some(waits) = self.0.linux.waits(&runner)
            && Runner::clone(&runner).waits(waits.clone(), SystemTime::now())
        {
            return Ok(Need::Say(waits));
        }
        Ok(match (status, state) {
            (Some(_), State::Blocked(_)) if has_ended => Need::Stop,
            (None, State::Blocked(_)) if waits && has_files && has_storage => Need::Start,
            (None, State::Blocked(_)) if waits_for_session && has_files && !is_signed_out => {
                Need::Start
            }
            (None, State::Blocked(_)) if has_ended => Need::Nothing,
            (Some(status), _) if self.keeps_dying(name, status) => Need::GiveUp,
            _ if !runs && has_files => Need::Start,
            _ => Need::Nothing,
        })
    }

    fn keeps_dying(&self, name: &RunnerName, status: ServiceStatus) -> bool {
        // Every run but the one that goes on has ended.
        let goes_on = u32::from(status.state == ServiceState::Running);
        let total = status.runs.saturating_sub(goes_on);
        let mut watched = self.watched();
        let deaths = &mut watched.entry(name.clone()).or_default().deaths;
        // A daemon that has just started cannot know when it died before.
        let deaths = deaths.get_or_insert_with(|| Deaths::since(total));
        deaths.notice(total, Instant::now().into_std())
    }

    fn runner(&self, name: &RunnerName) -> Result<Arc<Runner>, Failure> {
        self.0.runners.required(name)
    }

    async fn save(
        &self,
        name: &RunnerName,
        change: impl FnOnce(&mut Runner, SystemTime) + Send,
    ) -> Result<(), Failure> {
        let change = |runner: &mut Runner| change(runner, SystemTime::now());
        self.0.runners.change_required(name, change).await
    }

    fn watched(&self) -> MutexGuard<'_, HashMap<RunnerName, Watched>> {
        self.0
            .watched
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

fn ready(runner: &Runner) -> Result<(), Problem> {
    runner.check_ready().map_err(|why| Problem::NotReady {
        why,
        next: runner.way_out().advice,
    })
}

pub fn subject(name: &RunnerName) -> Subject {
    Subject {
        kind: SubjectKind::Runner,
        name: name.to_string(),
    }
}

/// A runner's name is always good for a service.
fn service_name(name: &RunnerName) -> Result<ServiceName, Failure> {
    let service = name.as_str().parse();
    service.map_err(|error| failed("naming its service", &error))
}

fn try_again(name: &RunnerName) -> String {
    format!("To try again, run `fartlek start {name}`.")
}

/// `what` completes "because … failed".
fn failed(what: &str, error: &Error) -> Failure {
    let error = error.to_string();
    Failure {
        reason: Reason::StepFailed,
        why: format!("{what} failed: {}", error.trim_end_matches('.')),
        next: "Run the command again.".to_owned(),
    }
}

/// What a person can ask of a runner that is registered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Start,
    Stop(When),
    /// Stop it and then start it (RUN-54).
    Restart(When),
}

/// When a runner is stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    /// Whatever it does. Its job is cancelled.
    Now,
    AfterItsJob(Wait),
}

/// How long to wait for a job to end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wait {
    /// It is a moment, so that a daemon that goes on with it does not begin to wait again.
    until: SystemTime,
    /// How long that was from the start, to be told to a person.
    limit: Duration,
}

impl Wait {
    pub fn starting_now(limit: Duration) -> Self {
        Self {
            until: SystemTime::now() + limit,
            limit,
        }
    }

    #[cfg(test)]
    pub fn limit(&self) -> Duration {
        self.limit
    }
}

/// The kinds of these operations. They are stored, so they never change.
const START_RUNNER: &str = "start-runner";
const STOP_RUNNER: &str = "stop-runner";
const DRAIN_RUNNER: &str = "drain-runner";
const RESTART_RUNNER: &str = "restart-runner";
const KINDS: [&str; 4] = [START_RUNNER, STOP_RUNNER, DRAIN_RUNNER, RESTART_RUNNER];

/// What is stored of an operation that may wait. One that never does is only the runner's name.
#[derive(Serialize, Deserialize)]
struct Request {
    name: String,
    /// In milliseconds since 1970. `None` if it does not wait.
    until: Option<u64>,
    #[serde(default)]
    limit_milliseconds: u64,
}

impl Change {
    fn kind(self) -> &'static str {
        match self {
            Self::Start => START_RUNNER,
            Self::Stop(When::Now) => STOP_RUNNER,
            Self::Stop(When::AfterItsJob(_)) => DRAIN_RUNNER,
            Self::Restart(_) => RESTART_RUNNER,
        }
    }

    fn cannot_wait(self) -> bool {
        matches!(self, Self::Stop(When::Now) | Self::Restart(When::Now))
    }

    fn wait(self) -> Option<Wait> {
        match self {
            Self::Stop(When::AfterItsJob(wait)) | Self::Restart(When::AfterItsJob(wait)) => {
                Some(wait)
            }
            _ => None,
        }
    }

    fn request(self, name: &RunnerName) -> String {
        if let Self::Start | Self::Stop(When::Now) = self {
            return name.to_string();
        }
        let wait = self.wait();
        let milliseconds = |time: Duration| u64::try_from(time.as_millis()).unwrap_or(u64::MAX);
        let request = Request {
            name: name.to_string(),
            until: wait.map(|wait| logs::milliseconds(wait.until)),
            limit_milliseconds: wait.map_or(0, |wait| milliseconds(wait.limit)),
        };
        // Text and numbers always become JSON.
        serde_json::to_string(&request).unwrap_or_default()
    }

    /// `None` if it makes no sense.
    fn read(kind: &str, request: &str) -> Option<(RunnerName, Self)> {
        let simple = |change| Some((RunnerName::parse(request).ok()?, change));
        match kind {
            START_RUNNER => return simple(Self::Start),
            STOP_RUNNER => return simple(Self::Stop(When::Now)),
            _ => {}
        }
        let request: Request = serde_json::from_str(request).ok()?;
        let when = match request.until {
            None => When::Now,
            Some(until) => When::AfterItsJob(Wait {
                until: UNIX_EPOCH.checked_add(Duration::from_millis(until))?,
                limit: Duration::from_millis(request.limit_milliseconds),
            }),
        };
        let name = RunnerName::parse(&request.name).ok()?;
        match kind {
            DRAIN_RUNNER => Some((name, Self::Stop(when))),
            RESTART_RUNNER => Some((name, Self::Restart(when))),
            _ => None,
        }
    }
}

/// One runner being started or stopped.
struct Changing {
    services: Services,
    name: RunnerName,
    change: Change,
}

#[tonic::async_trait]
impl Work for Changing {
    fn plan(&self) -> Plan {
        let step = |name, title: &str, can_undo| StepPlan {
            name,
            title: title.to_owned(),
            needs_secret: false,
            can_undo,
            settles: false,
        };
        let drain = || step(DRAIN, "Wait for its job to end", true);
        // One that could not be stopped is left running, as it was.
        let stop = || step(STOP, "Stop its service", false);
        let start = || step(START, "Start its service", true);
        let mut steps = vec![];
        steps.extend(self.change.wait().map(|_| drain()));
        let verb = match self.change {
            Change::Start => {
                steps.push(start());
                "start"
            }
            Change::Stop(_) => {
                steps.push(stop());
                "stop"
            }
            Change::Restart(_) => {
                // One that cannot be started again stays stopped.
                let stop = StepPlan {
                    settles: true,
                    ..stop()
                };
                steps.extend([stop, start()]);
                "restart"
            }
        };
        Plan {
            kind: self.change.kind(),
            request: self.change.request(&self.name),
            what: format!("{verb} the runner {}", self.name),
            subject: subject(&self.name),
            steps,
        }
    }

    fn only_waits(&self, step: &str) -> bool {
        step == DRAIN
    }

    /// Stopping at once must not queue behind installations. Starting again is work like any other, so
    /// a restart does.
    fn needs_no_place(&self) -> bool {
        self.change == Change::Stop(When::Now)
    }

    async fn run(&self, step: &str, _secret: Option<&Secret>) -> Result<(), Failure> {
        let (services, name) = (&self.services, &self.name);
        match (step, self.change.wait()) {
            (START, _) => services.start(name).await,
            (DRAIN, Some(wait)) => services.drain(name, wait).await,
            (STOP, wait) => {
                // Another job may have come since the last one ended, or since the daemon that saw
                // that is gone (RUN-52).
                if let Some(wait) = wait {
                    services.drain(name, wait).await?;
                }
                services.stop(name).await
            }
            _ => Err(Failure {
                reason: Reason::Internal,
                why: format!("there is no step {step}"),
                next: "Run the command again.".to_owned(),
            }),
        }
    }

    /// The runner's record says what it was before.
    async fn undo(&self, step: &str, _because: &Failure) -> Result<(), String> {
        let runner = self.services.runner(&self.name);
        let runner = runner.map_err(|failure| failure.why)?;
        if step == DRAIN {
            let saved = self
                .services
                .save(&self.name, |runner, now| runner.drains(false, now));
            return saved.await.map_err(|failure| failure.why);
        }
        if runner.state().rec() == Rec::Running {
            // It was running before, or it is now, and what failed came after that.
            return Ok(());
        }
        let removed = self.services.remove(&self.name).await;
        removed.map_err(|failure| failure.why)
    }
}

#[cfg(test)]
pub mod tests;
