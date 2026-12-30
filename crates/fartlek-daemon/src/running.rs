//! Running a runner: its service, the operations that start and stop it, and looking after it
//! while it runs (RUN-30 to RUN-36).
//!
//! The steps have the names they have in `specs/runners/lifecycle.tla`, where a runner that is
//! stopped has no service at all. So starting one makes its service, from what the runner's record
//! says at that moment, and stopping one removes it.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use fartlek_core::Secret;
use fartlek_core::operation::{Failure, Plan, Reason, RequestedBy, StepPlan, Subject, SubjectKind};
use fartlek_core::package::MachineKind;
use fartlek_core::runner::log::LOG_IN;
use fartlek_core::runner::{
    Blocked, Deaths, Failed, Rec, Runner, RunnerName, State, environment, service_environment,
};
use fartlek_platform::{
    Environment, Error, Platform, ServiceName, ServiceSpec, ServiceState, ServiceStatus, User,
};
use tokio::time::Instant;

use crate::accounts::{Unusable, usable_user};
use crate::listening::Listener;
use crate::logs;
use crate::operations::{Kinds, Operations, Work};
use crate::problem::Problem;
use crate::runners::Runners;

const START: &str = "start";
const STOP: &str = "stop";

/// How often the daemon looks after the runners. It is less than the service manager waits before
/// it starts one again, so a runner that keeps dying is found while it is dead.
const LOOK_EVERY: Duration = Duration::from_secs(5);

/// The runners' services. Clones are the same ones.
#[derive(Clone)]
pub struct Services(Arc<Inner>);

struct Inner {
    runners: Runners,
    listener: Listener,
    platform: Platform,
    machine: MachineKind,
    /// Where things are, from the storage root.
    storage_root: PathBuf,
    /// This program, which is also the shim.
    program: PathBuf,
    watched: Mutex<HashMap<RunnerName, Watched>>,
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
    /// It should be running, and has no service that does.
    Start,
    /// It is blocked, and has a service.
    Stop,
    /// It died too often (RUN-35).
    GiveUp,
}

impl Services {
    pub fn new(
        runners: Runners,
        platform: Platform,
        machine: MachineKind,
        storage_root: PathBuf,
        program: PathBuf,
    ) -> Self {
        Self(Arc::new(Inner {
            listener: Listener::new(runners.clone(), storage_root.clone()),
            runners,
            platform,
            machine,
            storage_root,
            program,
            watched: Mutex::default(),
        }))
    }

    pub fn listener(&self) -> &Listener {
        &self.0.listener
    }

    pub fn kinds(&self) -> Kinds {
        let kind = |change: Change| {
            let this = self.clone();
            let restore = move |request: &str| {
                let name = RunnerName::parse(request).ok()?;
                Some(Arc::new(this.changing(name, change)) as Arc<dyn Work>)
            };
            (change.kind(), Box::new(restore) as _)
        };
        Kinds::from([kind(Change::Start), kind(Change::Stop)])
    }

    /// Starts the operation that starts or stops a runner.
    pub async fn change(
        &self,
        operations: &Operations,
        name: &str,
        change: Change,
        requested_by: RequestedBy,
    ) -> Result<u64, Problem> {
        let runner = self.0.runners.hub().runner(name);
        let runner = runner.ok_or(Problem::NoSuchRunner)?;
        let work = Arc::new(self.changing(runner.name().clone(), change));
        let this = self.clone();
        // Asked once nothing else can be changing it.
        let save = async move |operation| {
            let runner = this.0.runners.hub().runner(runner.name().as_str());
            let runner = runner.ok_or(Problem::NoSuchRunner)?;
            runner.check_ready().map_err(|why| Problem::NotReady {
                why,
                next: runner.way_out().advice,
            })?;
            Ok(this.0.runners.store().save_operation(&operation).await?)
        };
        operations.start_with(work, None, requested_by, save).await
    }

    fn changing(&self, name: RunnerName, change: Change) -> Changing {
        Changing {
            services: self.clone(),
            name,
            change,
        }
    }

    /// Makes sure that a runner's service is there and started, and that its record says so. If
    /// the account's user is gone, it is blocked instead (RUN-36).
    pub async fn start(&self, name: &RunnerName) -> Result<(), Failure> {
        let runner = self.runner(name)?;
        let blocked_by_more = match runner.state() {
            State::Blocked(blocked) => *blocked != Blocked::AccountMissing,
            _ => false,
        };
        if blocked_by_more {
            return Ok(());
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
        let service = service_name(name)?;
        let supervisor = &self.0.platform.supervisor;
        let failed = |error| failed("starting its service", &error);
        let status = supervisor.inspect(&service).await.map_err(failed)?;
        let runs = status.is_some_and(|status| status.state != ServiceState::Stopped);
        if !runs {
            if status.is_some() {
                // Made by a start that was interrupted. What it was made from may have changed.
                supervisor.remove(&service).await.map_err(failed)?;
            }
            // What it printed before is not from the one that is started now.
            self.0.listener.has_no_process(name).await;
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
        self.save(name, Runner::started).await
    }

    /// Makes sure that a runner has no service.
    pub async fn remove(&self, name: &RunnerName) -> Result<(), Failure> {
        let service = service_name(name)?;
        // It is asked at once, because it looks by itself.
        match self.0.platform.supervisor.remove(&service).await {
            Ok(()) | Err(Error::NoSuchService(_)) => {}
            Err(error) => return Err(failed("stopping its service", &error)),
        }
        self.0.listener.has_no_process(name).await;
        self.watched().remove(name);
        Ok(())
    }

    /// The same, and records that it is meant to be stopped.
    pub async fn stop(&self, name: &RunnerName) -> Result<(), Failure> {
        self.remove(name).await?;
        self.save(name, Runner::stopped).await
    }

    /// The runner's own directory.
    pub fn directory(&self, name: &RunnerName) -> PathBuf {
        self.0.storage_root.join("runners").join(name.as_str())
    }

    /// What a runner's service is, right now (RUN-30, RUN-31, RUN-33).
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
        let working_dir = self.directory(name);
        // Only whether it is there. Root does not look inside.
        if !fs::symlink_metadata(&working_dir).is_ok_and(|found| found.is_dir()) {
            return Err(Failure {
                next: format!("To install it again, run `fartlek repair {name}`."),
                ..failed("its files are not on this machine".to_owned())
            });
        }
        let log = logs::directory(&self.0.storage_root, name);
        let prepared = logs::prepare(&*self.0.platform.directories, &log, &user.name).await;
        prepared.map_err(|error| {
            tracing::error!(runner = %name, "{error}");
            failed(format!("{log:?} cannot be used for its log"))
        })?;
        let home = user.home.to_string_lossy();
        let own = environment(self.0.machine, &user.name, &home, &runner.settings);
        let mut env = Environment::new();
        for (variable, value) in service_environment(own) {
            env.set(variable, value);
        }
        // Not listed as the runner's, so the shim keeps it to itself.
        env.set(LOG_IN, log.to_string_lossy());
        Ok(ServiceSpec {
            name: service,
            user: user.name.clone(),
            program: self.0.program.clone(),
            args: vec!["shim".into(), name.as_str().into()],
            env,
            working_dir,
            output: log.join(logs::SERVICE),
        })
    }

    /// Goes on looking after the runners for as long as the daemon runs.
    pub fn keep_looking(&self, operations: &Operations) {
        let this = self.clone();
        let looking = operations.clone();
        operations.every(LOOK_EVERY, move || {
            let (this, operations) = (this.clone(), looking.clone());
            async move { this.look(&operations).await }
        });
    }

    /// Looks at every runner once: gives up on one that keeps dying (RUN-35), stops one that is
    /// blocked, and starts one that is not blocked any more (RUN-6, RUN-36).
    ///
    /// It leaves one alone that is recorded as running and has no service, unless it is starting.
    /// Finding out what became of that is reconciling (RUN-40).
    pub async fn look(&self, operations: &Operations) {
        for runner in self.0.runners.hub().runners() {
            let name = runner.name();
            if let Err(failure) = self.look_at(operations, name).await {
                let mut watched = self.watched();
                let watched = watched.entry(name.clone()).or_default();
                // Said once, and not at every look.
                if !watched.complained {
                    tracing::warn!(runner = %name, why = failure.why, "A runner needs help.");
                    watched.complained = true;
                }
            }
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
        match self.need(name).await? {
            Need::Nothing => Ok(()),
            Need::Start => {
                self.start(name).await?;
                tracing::info!(runner = %name, "A runner was started.");
                Ok(())
            }
            Need::Stop => {
                self.remove(name).await?;
                tracing::info!(runner = %name, "A blocked runner was stopped.");
                Ok(())
            }
            Need::GiveUp => {
                self.remove(name).await?;
                let state = State::Failed {
                    reason: Failed::KeepsDying,
                    why: Deaths::why(),
                };
                self.save(name, move |runner, now| runner.enter(state, now))
                    .await?;
                tracing::warn!(runner = %name, why = Deaths::why(), "A runner was stopped.");
                Ok(())
            }
        }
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
        let service = service_name(name)?;
        let status = self.0.platform.supervisor.inspect(&service).await;
        let status = status.map_err(|error| failed("looking at its service", &error))?;
        let starting = *state == State::Starting;
        Ok(match (status, state) {
            (Some(_), State::Blocked(_)) => Need::Stop,
            (Some(status), _) if self.keeps_dying(name, status) => Need::GiveUp,
            (Some(status), _) if starting && status.state == ServiceState::Stopped => Need::Start,
            (None, _) if starting => Need::Start,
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
        let runner = self.0.runners.hub().runner(name.as_str());
        runner.ok_or_else(|| Failure {
            reason: Reason::Internal,
            why: "the runner's record is gone".to_owned(),
            next: "Add it again with `fartlek add`.".to_owned(),
        })
    }

    async fn save(
        &self,
        name: &RunnerName,
        change: impl FnOnce(&mut Runner, SystemTime) + Send,
    ) -> Result<(), Failure> {
        self.runner(name)?;
        let change = |runner: &mut Runner| change(runner, SystemTime::now());
        let changed = self.0.runners.change(name, change).await;
        changed.map_err(|error| {
            tracing::error!(runner = %name, "{error}");
            Failure {
                reason: Reason::Internal,
                why: "the daemon could not use its database".to_owned(),
                next: "The daemon's log says what went wrong.".to_owned(),
            }
        })
    }

    fn watched(&self) -> MutexGuard<'_, HashMap<RunnerName, Watched>> {
        self.0
            .watched
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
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
    Stop,
}

impl Change {
    /// The operation's kind. It is stored, so it never changes.
    fn kind(self) -> &'static str {
        match self {
            Self::Start => "start-runner",
            Self::Stop => "stop-runner",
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
        let (name, title, verb) = match self.change {
            Change::Start => (START, "Start its service", "start"),
            Change::Stop => (STOP, "Stop its service", "stop"),
        };
        Plan {
            kind: self.change.kind(),
            request: self.name.to_string(),
            what: format!("{verb} the runner {}", self.name),
            subject: subject(&self.name),
            steps: vec![StepPlan {
                name,
                title: title.to_owned(),
                needs_secret: false,
                // One that could not be stopped is left running, as it was.
                can_undo: self.change == Change::Start,
                settles: false,
            }],
        }
    }

    async fn run(&self, _step: &str, _secret: Option<&Secret>) -> Result<(), Failure> {
        match self.change {
            Change::Start => self.services.start(&self.name).await,
            Change::Stop => self.services.stop(&self.name).await,
        }
    }

    /// Only of a start. The runner's record says what it was before.
    async fn undo(&self, _step: &str, _because: &Failure) -> Result<(), String> {
        let runner = self.services.runner(&self.name);
        let runner = runner.map_err(|failure| failure.why)?;
        if runner.state().rec() == Rec::Running {
            // It was running before, or it is now, and what failed came after that.
            return Ok(());
        }
        let removed = self.services.remove(&self.name).await;
        removed.map_err(|failure| failure.why)
    }
}

#[cfg(test)]
mod tests;
