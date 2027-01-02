//! `fartlek.runners.v1`: the runners the daemon has a record of.
//!
//! What makes a runner of a record is in `adding.rs`. A record alone is something that only the
//! simulation's service and a new pretend machine make.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use fartlek_api::runners::v1 as api;
use fartlek_api::runners::v1::runners_service_server::RunnersService;
use fartlek_api::runners::v1::target::Kind;
use fartlek_core::account::{Account, AccountName, UserStatus};
use fartlek_core::operation::{Failure, Operation, Reason, RequestedBy};
use fartlek_core::runner::log::LATEST;
use fartlek_core::runner::{
    Arch, Blocked, EnvChange, Failed, GroupName, Identity, Job, Machine, Mark, Mode, Output,
    PoolName, Run, Runner, RunnerName, Settings, State, drain_limit,
};
use fartlek_core::{Host, Invalid, Organisation, Repository, Secret, Target, parse_token};
use fartlek_store::{Heard, RunnerAdded, Store};
use prost_types::Timestamp;
use tonic::{Request, Response, Status};

use crate::accounts::to_the_end;
use crate::adding::{Adder, Repair};
use crate::adding_linux::LinuxAdder;
use crate::api::requested_by;
use crate::follow::Messages;
use crate::history;
use crate::hub::{Hub, KnownAccount};
use crate::linux::{Linux, not_linux};
use crate::logs::{Wanted, milliseconds, read_log};
use crate::metrics::Counting;
use crate::operations::{Claims, Operations, Taken};
use crate::problem::Problem;
use crate::removing::{Removal, Remover};
use crate::running::{Change, Services, Wait, When, subject};

/// Every runner of this daemon. Clones are the same ones.
#[derive(Clone)]
pub struct Runners {
    store: Store,
    hub: Hub,
    /// Held by whoever changes variables, so that one of two who do at the same moment waits for the
    /// other, and is not refused because of it (RUN-3).
    changing_env: Arc<tokio::sync::Mutex<()>>,
    counting: Counting,
}

impl Runners {
    pub fn new(store: Store, hub: Hub) -> Self {
        Self {
            store,
            hub,
            changing_env: Arc::default(),
            counting: Counting::default(),
        }
    }

    /// What was counted of their jobs since the daemon started.
    pub fn counting(&self) -> &Counting {
        &self.counting
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn hub(&self) -> &Hub {
        &self.hub
    }

    /// Records a new runner for someone. Its name must be free (RUN-1) and its account must
    /// exist (ACC-3).
    pub async fn add(&self, runner: Runner, requested_by: RequestedBy) -> Result<Runner, Problem> {
        let this = self.clone();
        // In a task of its own, because this future is dropped when the caller hangs up. What
        // was stored must also be announced.
        let added = tokio::spawn(async move {
            kept(&this.hub, &runner, this.record(runner.clone()).await?)?;
            tracing::info!(
                runner = %runner.name(),
                uid = requested_by.uid,
                user = requested_by.name,
                "A runner was recorded."
            );
            Ok(runner)
        });
        // It fails only if it panicked or if the daemon is going away.
        added.await.unwrap_or(Err(Problem::Mistake))
    }

    /// The runner that an operation is working on.
    pub fn required(&self, name: &RunnerName) -> Result<Arc<Runner>, Failure> {
        let runner = self.hub.runner(name.as_str());
        runner.ok_or_else(|| Failure {
            reason: Reason::Internal,
            why: "the runner's record is gone".to_owned(),
            next: "Add it again with `fartlek add`.".to_owned(),
        })
    }

    /// Changes the record of the runner that an operation is working on.
    pub async fn change_required(
        &self,
        name: &RunnerName,
        change: impl FnOnce(&mut Runner) + Send,
    ) -> Result<(), Failure> {
        self.required(name)?;
        let changed = self.change(name, change).await;
        changed.map_err(|error| cannot_store(name, &error))
    }

    /// Stores a new runner and then announces it, if it can be there.
    pub async fn record(&self, runner: Runner) -> Result<RunnerAdded, fartlek_store::Error> {
        let added = self.store.add_runner(&runner).await?;
        if added == RunnerAdded::Added {
            self.hub.put_runner(runner);
        }
        Ok(added)
    }

    /// The same, together with the operation that adds the runner.
    pub async fn start_adding(
        &self,
        runner: Runner,
        operation: &Operation,
    ) -> Result<RunnerAdded, fartlek_store::Error> {
        let added = self.store.start_adding_runner(&runner, operation).await?;
        if added == RunnerAdded::Added {
            self.hub.put_runner(runner);
        }
        Ok(added)
    }

    /// The same for a Linux runner, together with its own account.
    pub async fn start_adding_linux(
        &self,
        runner: Runner,
        account: Account,
        operation: &Operation,
    ) -> Result<RunnerAdded, fartlek_store::Error> {
        let added = self
            .store
            .start_adding_linux_runner(&runner, &account, operation);
        let added = added.await?;
        if added == RunnerAdded::Added {
            self.hub.put_account(KnownAccount {
                account,
                status: UserStatus::Unknown,
            });
            self.hub.put_runner(runner);
        }
        Ok(added)
    }

    /// Changes the record of a runner that is there, together with the operation that goes on with
    /// that. The caller has a claim on the runner.
    pub async fn start_changing(
        &self,
        name: &RunnerName,
        change: impl FnOnce(&mut Runner) -> Result<(), Problem>,
        operation: &Operation,
    ) -> Result<(), Problem> {
        let _changing = self.hub.changing_runner().await;
        let runner = self.hub.runner(name.as_str());
        let mut runner = Runner::clone(&*runner.ok_or(Problem::NoSuchRunner)?);
        change(&mut runner)?;
        if !self.store.start_changing_runner(&runner, operation).await? {
            return Err(Problem::NoSuchRunner);
        }
        self.hub.put_runner(runner);
        Ok(())
    }

    /// Changes a runner's record, stores it and then announces it. Nothing happens if there is
    /// none. The caller has a claim on the runner.
    pub async fn change(
        &self,
        name: &RunnerName,
        change: impl FnOnce(&mut Runner),
    ) -> Result<(), fartlek_store::Error> {
        let _changing = self.hub.changing_runner().await;
        let Some(runner) = self.hub.runner(name.as_str()) else {
            return Ok(());
        };
        let mut runner = Runner::clone(&runner);
        change(&mut runner);
        if self.store.save_runner(&runner).await? {
            self.hub.put_runner(runner);
        }
        Ok(())
    }

    /// Changes the variables of a runner, which it has from its next start on (RUN-3). Returns the
    /// runner as it is then.
    pub async fn change_env(
        &self,
        claims: &Claims,
        name: &str,
        change: EnvChange,
        requested_by: RequestedBy,
    ) -> Result<Arc<Runner>, Problem> {
        let turn = self.changing_env.clone().lock_owned().await;
        let runner = self.hub.runner(name).ok_or(Problem::NoSuchRunner)?;
        let name = runner.name().clone();
        let claim = claims.take(&subject(&name), None);
        let claim = claim.map_err(|Taken(holder)| Problem::Busy(holder))?;
        let this = self.clone();
        to_the_end(async move {
            // The claim is given up first, or whoever is next would be refused.
            let _turn = turn;
            let _claim = claim;
            let change = |runner: &mut Runner| change.apply_to(&mut runner.settings.env);
            this.change(&name, change).await?;
            // It may have gone before the claim was taken.
            let runner = this.hub.runner(name.as_str());
            let runner = runner.ok_or(Problem::NoSuchRunner)?;
            // Not what they are, because nobody knows what somebody put there.
            tracing::info!(
                runner = %name,
                uid = requested_by.uid,
                user = requested_by.name,
                "A runner's variables were set."
            );
            Ok(runner)
        })
        .await
    }

    /// Whether [`change_env`](Self::change_env) would work now. Returns the runner as it is.
    pub async fn check_env(&self, claims: &Claims, name: &str) -> Result<Arc<Runner>, Problem> {
        let _turn = self.changing_env.lock().await;
        let runner = self.hub.runner(name).ok_or(Problem::NoSuchRunner)?;
        let free = claims.check_free(&subject(runner.name()));
        free.map_err(|Taken(holder)| Problem::Busy(holder))?;
        Ok(runner)
    }

    /// The same for what came of listening to a runner: `ended` are the jobs that did, and `heard`
    /// is where to go on. No claim is needed, because this does nothing to the runner.
    pub async fn hear(
        &self,
        name: &RunnerName,
        change: impl FnOnce(&mut Runner),
        ended: Vec<Job>,
        heard: Heard,
    ) -> Result<(), fartlek_store::Error> {
        let _changing = self.hub.changing_runner().await;
        let Some(before) = self.hub.runner(name.as_str()) else {
            return Ok(());
        };
        let mut runner = Runner::clone(&before);
        change(&mut runner);
        if !self.counting.has_begun(name) {
            let last = self.store.heard(name).await?;
            self.counting
                .begin(name, last.is_some_and(|last| last.job.is_some()));
        }
        let runs = heard.job.is_some();
        if self.store.save_heard(&runner, ended.clone(), heard).await? {
            self.counting.heard(name, &ended, runs);
            if runner != *before {
                self.hub.put_runner(runner);
            }
        }
        Ok(())
    }

    /// Deletes a runner's record and then announces that. The caller has a claim on the runner.
    pub async fn remove(&self, name: &RunnerName) -> Result<(), Failure> {
        let _changing = self.hub.changing_runner().await;
        let removed = self.store.remove_runner(name, SystemTime::now()).await;
        removed.map_err(|error| cannot_store(name, &error))?;
        self.hub.delete_runner(name);
        self.counting.forget(name);
        Ok(())
    }
}

/// Why a new runner was not kept, if it was not.
pub fn kept(hub: &Hub, runner: &Runner, added: RunnerAdded) -> Result<(), Problem> {
    let account = runner.identity().account();
    Err(match added {
        RunnerAdded::Added => return Ok(()),
        RunnerAdded::NameTaken => runner.name().taken().into(),
        clash @ (RunnerAdded::NameOfPool | RunnerAdded::PoolOfRunner) => {
            taken_by_other(runner, clash).into()
        }
        RunnerAdded::NoSuchAccount => Problem::NoSuchAccount,
        RunnerAdded::AccountTaken if runner.identity().linux() => account.taken().into(),
        RunnerAdded::AccountTaken => account.of_linux_runner().into(),
        RunnerAdded::AccountNotReady => Problem::account_not_ready(hub, account),
    })
}

/// What to say when a name would stand for a runner and for a pool (CLI-30).
fn taken_by_other(runner: &Runner, clash: RunnerAdded) -> Invalid {
    match runner.identity().pool() {
        Some(pool) if clash == RunnerAdded::PoolOfRunner => pool.taken_by_runner(),
        _ => runner.name().taken_by_pool(),
    }
}

/// What an operation on a runner fails with when its record cannot be stored.
fn cannot_store(name: &RunnerName, error: &fartlek_store::Error) -> Failure {
    tracing::error!(runner = %name, "{error}");
    Failure {
        reason: Reason::Internal,
        why: "the daemon could not use its database".to_owned(),
        next: "The daemon's log says what went wrong.".to_owned(),
    }
}

/// What clients can ask of runners.
pub struct Service {
    pub runners: Runners,
    pub adder: Adder,
    pub linux_adder: LinuxAdder,
    pub linux: Linux,
    pub remover: Remover,
    pub services: Services,
    pub operations: Operations,
}

impl Service {
    async fn create(&self, request: Request<api::CreateRunnerRequest>) -> Result<u64, Problem> {
        let requested_by = requested_by(&request)?;
        let api::CreateRunnerRequest {
            identity: who,
            settings: wanted,
            replace,
            registration_token,
            dry_run,
        } = request.into_inner();
        let identity = identity(&who.unwrap_or_default())?;
        identity.check_pool()?;
        let settings = settings(&wanted.unwrap_or_default())?;
        let now = SystemTime::now();
        let runner = Runner::new(identity, new_mark()?, settings, State::Installing, now, 0);
        if runner.identity().linux() {
            if dry_run {
                self.linux_adder.check(&self.operations, &runner).await?;
                return Ok(0);
            }
            let adder = &self.linux_adder;
            return adder.start(&self.operations, runner, requested_by).await;
        }
        if runner.settings.machine != Machine::default() {
            return Err(not_linux(runner.name()));
        }
        if dry_run {
            self.adder.check(&self.operations, &runner).await?;
            return Ok(0);
        }
        let token = token("registration_token", registration_token)?;
        self.adder
            .start(&self.operations, runner, replace, token, requested_by)
            .await
    }
}

impl Service {
    async fn start(&self, request: Request<api::StartRunnerRequest>) -> Result<u64, Problem> {
        let requested_by = requested_by(&request)?;
        let api::StartRunnerRequest { name, dry_run } = request.get_ref();
        self.change(name, Change::Start, *dry_run, requested_by)
            .await
    }

    async fn stop(&self, request: Request<api::StopRunnerRequest>) -> Result<u64, Problem> {
        let requested_by = requested_by(&request)?;
        let api::StopRunnerRequest {
            name,
            now,
            timeout,
            dry_run,
        } = request.get_ref();
        let change = Change::Stop(self.when(name, *now, *timeout)?);
        self.change(name, change, *dry_run, requested_by).await
    }

    async fn restart(&self, request: Request<api::RestartRunnerRequest>) -> Result<u64, Problem> {
        let requested_by = requested_by(&request)?;
        let api::RestartRunnerRequest {
            name,
            now,
            timeout,
            dry_run,
        } = request.get_ref();
        let change = Change::Restart(self.when(name, *now, *timeout)?);
        self.change(name, change, *dry_run, requested_by).await
    }

    /// When a runner is to be stopped. The job of a Linux runner may take as long as its machine is
    /// allowed to, if nobody says otherwise (LNX-17).
    fn when(
        &self,
        name: &str,
        now: bool,
        timeout: Option<prost_types::Duration>,
    ) -> Result<When, Problem> {
        let runner = self.runners.hub.runner(name);
        let limits = runner.and_then(|runner| self.linux.limits(&runner));
        Ok(when(now, timeout, limits.map(|limits| limits.time_limit))?)
    }

    /// Zero is no operation, because nothing was to be started.
    async fn change(
        &self,
        name: &str,
        change: Change,
        dry_run: bool,
        requested_by: RequestedBy,
    ) -> Result<u64, Problem> {
        if dry_run {
            self.services.check(&self.operations, name, change)?;
            return Ok(0);
        }
        self.services
            .change(&self.operations, name, change, requested_by)
            .await
    }
}

impl Service {
    /// Sets all variables of a runner, for a client that is older than `change_env`.
    async fn set_env(
        &self,
        request: Request<api::SetRunnerEnvRequest>,
    ) -> Result<Arc<Runner>, Problem> {
        let requested_by = requested_by(&request)?;
        let api::SetRunnerEnvRequest { name, env } = request.into_inner();
        let change = EnvChange::new(pairs(&env), [], true)?;
        let claims = self.operations.claims();
        let set = self.runners.change_env(claims, &name, change, requested_by);
        set.await
    }

    async fn change_env(
        &self,
        request: Request<api::ChangeRunnerEnvRequest>,
    ) -> Result<Arc<Runner>, Problem> {
        let requested_by = requested_by(&request)?;
        let api::ChangeRunnerEnvRequest {
            name,
            set,
            unset,
            clear,
            dry_run,
        } = request.into_inner();
        let unset = unset.iter().map(String::as_str);
        let change = EnvChange::new(pairs(&set), unset, clear)?;
        let claims = self.operations.claims();
        if dry_run {
            return self.runners.check_env(claims, &name).await;
        }
        let changed = self.runners.change_env(claims, &name, change, requested_by);
        changed.await
    }

    /// Records the labels of a runner, which the caller has given to its registration on GitHub
    /// (RUN-3). Only the client can do that (D-007).
    async fn set_labels(
        &self,
        request: Request<api::SetRunnerLabelsRequest>,
    ) -> Result<Runner, Problem> {
        let requested_by = requested_by(&request)?;
        let api::SetRunnerLabelsRequest {
            name,
            labels,
            registrations,
            dry_run,
        } = request.into_inner();
        let labels = labels.iter().map(String::as_str);
        let Settings { labels, .. } = Settings::new(labels, [], Run::Stopped)?;
        let runner = self.runners.hub.runner(&name);
        let name = runner.ok_or(Problem::NoSuchRunner)?.name().clone();
        let claim = self.operations.claims().take(&subject(&name), None);
        let claim = claim.map_err(|Taken(holder)| Problem::Busy(holder))?;
        let (runners, linux) = (self.runners.clone(), self.linux.clone());
        to_the_end(async move {
            let _claim = claim;
            // It may have gone, or been registered again, before the claim was taken.
            let find = || runners.hub.runner(name.as_str());
            let runner = find().ok_or(Problem::NoSuchRunner)?;
            if *runner.state() == State::Removing {
                return Err(Problem::NotReady {
                    why: "it is being removed".to_owned(),
                    next: format!("To finish that, run `fartlek rm {name}`."),
                });
            }
            runner.check_registration(registrations)?;
            if dry_run {
                return Ok(Runner::clone(&runner));
            }
            let change = |runner: &mut Runner| runner.settings.labels = labels;
            runners.change(&name, change).await?;
            tracing::info!(
                runner = %name,
                uid = requested_by.uid,
                user = requested_by.name,
                "A runner's labels were set."
            );
            let runner = find().ok_or(Problem::NoSuchRunner)?;
            // The next machine of a Linux runner is registered with them.
            if let (true, Some(uid)) = (runner.identity().linux(), runner.uid) {
                linux.allow(&runner, uid).map_err(|error| {
                    tracing::error!(runner = %name, "The key keeper was not told of its labels: {error}");
                    Problem::Mistake
                })?;
            }
            Ok(Runner::clone(&runner))
        })
        .await
    }

    /// Sets what the machines of a Linux runner get (LNX-3).
    async fn set_machine(
        &self,
        request: Request<api::SetRunnerMachineRequest>,
    ) -> Result<Runner, Problem> {
        let requested_by = requested_by(&request)?;
        let api::SetRunnerMachineRequest {
            name,
            machine: wanted,
            dry_run,
        } = request.into_inner();
        let wanted = machine(wanted.as_ref())?;
        let runner = self.runners.hub.runner(&name);
        let runner = runner.ok_or(Problem::NoSuchRunner)?;
        let name = runner.name().clone();
        if !runner.identity().linux() {
            return Err(not_linux(&name));
        }
        let claim = self.operations.claims().take(&subject(&name), None);
        let claim = claim.map_err(|Taken(holder)| Problem::Busy(holder))?;
        let (runners, linux) = (self.runners.clone(), self.linux.clone());
        to_the_end(async move {
            let _claim = claim;
            linux.check_share(&wanted)?;
            let find = || runners.hub.runner(name.as_str());
            let runner = find().ok_or(Problem::NoSuchRunner)?;
            if dry_run {
                return Ok(Runner::clone(&runner));
            }
            let change = |runner: &mut Runner| runner.settings.machine = wanted;
            runners.change(&name, change).await?;
            let runner = find().ok_or(Problem::NoSuchRunner)?;
            // One that has no service gets it when that is made.
            if runner.is_live()
                && let Err(why) = linux.write_plan(&runner)
            {
                tracing::error!(runner = %name, "What its machines get could not be written: {why}");
                return Err(Problem::Mistake);
            }
            tracing::info!(
                runner = %name,
                uid = requested_by.uid,
                user = requested_by.name,
                "What a Linux runner's machines get was set."
            );
            Ok(Runner::clone(&runner))
        })
        .await
    }

    /// Zero is no operation, because nothing was to be started.
    async fn repair(&self, request: Request<api::RepairRunnerRequest>) -> Result<u64, Problem> {
        let requested_by = requested_by(&request)?;
        let request = request.into_inner();
        let runner = self.runners.hub.runner(&request.name);
        if runner.is_some_and(|runner| runner.identity().linux()) {
            let (operations, name) = (&self.operations, &request.name);
            if request.dry_run {
                let adder = &self.linux_adder;
                adder.check_repair(operations, name, request.now).await?;
                return Ok(0);
            }
            let (now, start) = (request.now, request.start);
            let repaired = self
                .linux_adder
                .repair(operations, name, now, start, requested_by);
            return repaired.await;
        }
        if request.dry_run {
            let (operations, name) = (&self.operations, &request.name);
            self.adder
                .check_repair(operations, name, request.now)
                .await?;
            return Ok(0);
        }
        let token = token("registration_token", request.registration_token)?;
        let repair = Repair {
            replace: request.replace,
            now: request.now,
            start: request.start,
        };
        self.adder
            .repair(&self.operations, &request.name, repair, token, requested_by)
            .await
    }

    async fn check_removal(
        &self,
        request: &api::CheckRemovalRequest,
    ) -> Result<api::CheckRemovalResponse, Problem> {
        let api::CheckRemovalRequest {
            name,
            now,
            leave_data,
        } = request;
        let checked = self
            .remover
            .check(&self.operations, name, *now, *leave_data);
        let runner = checked.await?;
        let data = self.remover.data(runner.name());
        Ok(api::CheckRemovalResponse {
            data: data.map(|dir| dir.to_string_lossy().into_owned()).to_vec(),
            runner: Some(to_api(&runner)),
            on_github: runner.on_github,
        })
    }

    async fn remove(&self, request: Request<api::RemoveRunnerRequest>) -> Result<u64, Problem> {
        use api::remove_runner_request::Registration;
        let requested_by = requested_by(&request)?;
        let request = request.into_inner();
        let mode = match request.registration {
            Some(Registration::NotOnGithub(_)) => Mode::Confirmed,
            Some(Registration::LeaveOnGithub(_)) => Mode::Local,
            None => {
                return Err(Problem::from(Invalid {
                    field: "registration",
                    why: "it does not say what became of the runner's registration".to_owned(),
                    next: "Look for it on GitHub and remove it there first.".to_owned(),
                }));
            }
        };
        let removal = Removal {
            registrations: request.registrations,
            now: request.now,
            mode,
            leave_data: request.leave_data,
        };
        self.remover
            .start(&self.operations, &request.name, removal, requested_by)
            .await
    }
}

/// Variables as they came, for whoever checks them.
fn pairs(env: &HashMap<String, String>) -> impl Iterator<Item = (&str, &str)> {
    env.iter().map(|(name, value)| (&**name, &**value))
}

/// Chooses the mark of a new runner (RUN-26). The system fails to give a random number only if
/// it is broken.
pub fn new_mark() -> Result<Mark, Problem> {
    let random = getrandom::u64().map_err(|error| {
        tracing::error!("The operating system gave no random number: {error}");
        Problem::Mistake
    })?;
    Ok(Mark::new(random))
}

/// Checks when a runner is to be stopped (RUN-50, RUN-51).
pub fn when(
    now: bool,
    timeout: Option<prost_types::Duration>,
    job_limit: Option<Duration>,
) -> Result<When, Invalid> {
    let invalid = |why: &str, next: &str| Invalid {
        field: "timeout",
        why: why.to_owned(),
        next: next.to_owned(),
    };
    if now {
        return match timeout {
            None => Ok(When::Now),
            Some(_) => Err(invalid(
                "a runner that is stopped at once is not waited for",
                "Leave out one of the two.",
            )),
        };
    }
    let asked = timeout.map(Duration::try_from).transpose();
    let asked = asked.map_err(|_| {
        invalid(
            "it is not a length of time",
            "Give one that is not negative, or none.",
        )
    })?;
    let limit = drain_limit(asked.or(job_limit))?;
    Ok(When::AfterItsJob(Wait::starting_now(limit)))
}

/// Checks a time from which a client wants something.
pub fn since(since: Timestamp) -> Result<SystemTime, Invalid> {
    let since = SystemTime::try_from(since).ok();
    let since = since.filter(|since| milliseconds(*since) <= LATEST);
    since.ok_or_else(|| Invalid {
        field: "since",
        why: "it is not a moment that can be written down as a date".to_owned(),
        next: "Give one before the year 10000, or none.".to_owned(),
    })
}

/// Checks where a client wants a log to start.
fn wanted(request: &api::ReadLogRequest) -> Result<Wanted, Invalid> {
    let since = request.since.map(since).transpose()?.map(milliseconds);
    Ok(Wanted {
        since,
        lines: request.lines,
        follow: request.follow,
    })
}

/// Checks a token for a runner. What is wrong with it is not said, because it is a secret.
fn token(field: &'static str, token: Option<api::Secret>) -> Result<Secret, Invalid> {
    let token = token.unwrap_or_default().value;
    let token = parse_token(token.as_bytes()).ok().flatten();
    token.ok_or_else(|| Invalid {
        field,
        why: "there is no token, or it is not one that GitHub makes".to_owned(),
        next: "Ask GitHub for a new one, and send it as it is.".to_owned(),
    })
}

#[tonic::async_trait]
impl RunnersService for Service {
    async fn list_runners(
        &self,
        _request: Request<api::ListRunnersRequest>,
    ) -> Result<Response<api::ListRunnersResponse>, Status> {
        let runners = self.runners.hub.runners();
        Ok(Response::new(api::ListRunnersResponse {
            runners: runners.iter().map(|runner| to_api(runner)).collect(),
        }))
    }

    async fn get_runner(
        &self,
        request: Request<api::GetRunnerRequest>,
    ) -> Result<Response<api::GetRunnerResponse>, Status> {
        let name = request.into_inner().name;
        let runner = self.runners.hub.runner(&name);
        let runner = runner
            .ok_or_else(|| Problem::NoSuchRunner.status(&format!("find the runner {name:?}")))?;
        Ok(Response::new(api::GetRunnerResponse {
            runner: Some(to_api(&runner)),
        }))
    }

    async fn create_runner(
        &self,
        request: Request<api::CreateRunnerRequest>,
    ) -> Result<Response<api::CreateRunnerResponse>, Status> {
        let identity = request.get_ref().identity.as_ref();
        let name = identity.map_or("", |identity| &identity.name);
        let what = format!("add the runner {name:?}");
        let started = self.create(request).await;
        let operation_id = started.map_err(|problem| problem.status(&what))?;
        Ok(Response::new(api::CreateRunnerResponse { operation_id }))
    }

    async fn start_runner(
        &self,
        request: Request<api::StartRunnerRequest>,
    ) -> Result<Response<api::StartRunnerResponse>, Status> {
        let what = format!("start the runner {:?}", request.get_ref().name);
        let started = self.start(request).await;
        let operation_id = started.map_err(|problem| problem.status(&what))?;
        Ok(Response::new(api::StartRunnerResponse { operation_id }))
    }

    async fn stop_runner(
        &self,
        request: Request<api::StopRunnerRequest>,
    ) -> Result<Response<api::StopRunnerResponse>, Status> {
        let what = format!("stop the runner {:?}", request.get_ref().name);
        let started = self.stop(request).await;
        let operation_id = started.map_err(|problem| problem.status(&what))?;
        Ok(Response::new(api::StopRunnerResponse { operation_id }))
    }

    async fn restart_runner(
        &self,
        request: Request<api::RestartRunnerRequest>,
    ) -> Result<Response<api::RestartRunnerResponse>, Status> {
        let what = format!("restart the runner {:?}", request.get_ref().name);
        let started = self.restart(request).await;
        let operation_id = started.map_err(|problem| problem.status(&what))?;
        Ok(Response::new(api::RestartRunnerResponse { operation_id }))
    }

    async fn set_runner_env(
        &self,
        request: Request<api::SetRunnerEnvRequest>,
    ) -> Result<Response<api::SetRunnerEnvResponse>, Status> {
        let what = format!(
            "set the variables of the runner {:?}",
            request.get_ref().name
        );
        let set = self.set_env(request).await;
        let runner = set.map_err(|problem| problem.status(&what))?;
        Ok(Response::new(api::SetRunnerEnvResponse {
            runner: Some(to_api(&runner)),
        }))
    }

    async fn change_runner_env(
        &self,
        request: Request<api::ChangeRunnerEnvRequest>,
    ) -> Result<Response<api::ChangeRunnerEnvResponse>, Status> {
        let name = &request.get_ref().name;
        let what = format!("set the variables of the runner {name:?}");
        let changed = self.change_env(request).await;
        let runner = changed.map_err(|problem| problem.status(&what))?;
        Ok(Response::new(api::ChangeRunnerEnvResponse {
            runner: Some(to_api(&runner)),
        }))
    }

    async fn set_runner_labels(
        &self,
        request: Request<api::SetRunnerLabelsRequest>,
    ) -> Result<Response<api::SetRunnerLabelsResponse>, Status> {
        let name = &request.get_ref().name;
        let what = format!("set the labels of the runner {name:?}");
        let set = self.set_labels(request).await;
        let runner = set.map_err(|problem| problem.status(&what))?;
        Ok(Response::new(api::SetRunnerLabelsResponse {
            runner: Some(to_api(&runner)),
        }))
    }

    async fn set_runner_machine(
        &self,
        request: Request<api::SetRunnerMachineRequest>,
    ) -> Result<Response<api::SetRunnerMachineResponse>, Status> {
        let name = &request.get_ref().name;
        let what = format!("set what the machines of the runner {name:?} get");
        let set = self.set_machine(request).await;
        let runner = set.map_err(|problem| problem.status(&what))?;
        Ok(Response::new(api::SetRunnerMachineResponse {
            runner: Some(to_api(&runner)),
        }))
    }

    async fn repair_runner(
        &self,
        request: Request<api::RepairRunnerRequest>,
    ) -> Result<Response<api::RepairRunnerResponse>, Status> {
        let what = format!("repair the runner {:?}", request.get_ref().name);
        let started = self.repair(request).await;
        let operation_id = started.map_err(|problem| problem.status(&what))?;
        Ok(Response::new(api::RepairRunnerResponse { operation_id }))
    }

    async fn check_removal(
        &self,
        request: Request<api::CheckRemovalRequest>,
    ) -> Result<Response<api::CheckRemovalResponse>, Status> {
        let request = request.into_inner();
        let what = format!("remove the runner {:?}", request.name);
        let checked = Service::check_removal(self, &request).await;
        let answer = checked.map_err(|problem| problem.status(&what))?;
        Ok(Response::new(answer))
    }

    async fn remove_runner(
        &self,
        request: Request<api::RemoveRunnerRequest>,
    ) -> Result<Response<api::RemoveRunnerResponse>, Status> {
        let what = format!("remove the runner {:?}", request.get_ref().name);
        let started = self.remove(request).await;
        let operation_id = started.map_err(|problem| problem.status(&what))?;
        Ok(Response::new(api::RemoveRunnerResponse { operation_id }))
    }

    type ReadLogStream = Messages<api::ReadLogResponse>;

    async fn read_log(
        &self,
        request: Request<api::ReadLogRequest>,
    ) -> Result<Response<Self::ReadLogStream>, Status> {
        let request = request.into_inner();
        let what = format!("read the log of {:?}", request.name);
        let wanted = wanted(&request).map_err(|invalid| Problem::from(invalid).status(&what))?;
        let runner = self.runners.hub.runner(&request.name);
        let runner = runner.ok_or_else(|| Problem::NoSuchRunner.status(&what))?;
        // An empty log would look as if the runner had printed nothing.
        let there = self.services.storage().check().await;
        there.map_err(|unavailable| Problem::from(unavailable).status(&what))?;
        let name = runner.name().clone();
        let log = self.services.listener().log(&name);
        let hub = self.runners.hub.clone();
        let is_there = move || hub.runner(name.as_str()).is_some();
        let operations = self.operations.clone();
        Ok(Response::new(read_log(
            what, log, wanted, operations, is_there,
        )))
    }

    type ListJobsStream = Messages<api::ListJobsResponse>;

    async fn list_jobs(
        &self,
        request: Request<api::ListJobsRequest>,
    ) -> Result<Response<Self::ListJobsStream>, Status> {
        let wanted = history::wanted(request.get_ref());
        let wanted = wanted.map_err(|invalid| Problem::from(invalid).status("list the jobs"))?;
        let store = self.runners.store.clone();
        Ok(Response::new(history::list(store, wanted)))
    }
}

/// Checks what a request says a new runner is (RUN-1, RUN-2).
pub fn identity(identity: &api::RunnerIdentity) -> Result<Identity, Invalid> {
    let given = |text: &'_ str| (!text.is_empty()).then(|| text.to_owned());
    let name = RunnerName::parse(&identity.name)?;
    let target = target(identity.target.as_ref())?;
    let group = given(&identity.group).map(|group| GroupName::parse(&group));
    let group = group.transpose()?;
    let pool = given(&identity.pool).map(|pool| PoolName::parse(&pool));
    let pool = pool.transpose()?;
    let arch = match identity.arch() {
        api::Arch::Unspecified => None,
        api::Arch::Arm64 => Some(Arch::Arm64),
        api::Arch::X64 => Some(Arch::X64),
    };
    if !identity.linux {
        let account = AccountName::parse(&identity.account)?;
        let made = Identity::new(name, target, account, group, pool)?;
        let made = made.with_gui(identity.gui);
        return arch.map_or(Ok(made.clone()), |arch| made.for_arch(arch));
    }
    let made = Identity::new_linux(name, target, group, pool)?;
    let made = made.for_arch(arch.unwrap_or_default())?;
    if identity.gui {
        return Err(Invalid {
            field: "gui",
            why: "a Linux runner has no desktop".to_owned(),
            next: "Leave out one of the two.".to_owned(),
        });
    }
    // A client that read a runner may send what it read.
    if !identity.account.is_empty() && identity.account != made.account().as_str() {
        return Err(Invalid {
            field: "account",
            why: "a Linux runner has an account of its own, which Fartlek makes for it".to_owned(),
            next: "Name no account.".to_owned(),
        });
    }
    Ok(made)
}

fn target(target: Option<&api::Target>) -> Result<Target, Invalid> {
    let missing = || Invalid {
        field: "target",
        why: "it does not say what to register the runner with".to_owned(),
        next: "Name a repository or an organisation.".to_owned(),
    };
    let target = target.ok_or_else(missing)?;
    Host::named(&target.host)?;
    match target.kind.as_ref().ok_or_else(missing)? {
        Kind::Repository(text) => Repository::parse(text).map(Target::Repository),
        Kind::Organisation(text) => Organisation::parse(text).map(Target::Organisation),
    }
}

/// Checks what a request wants of a runner (RUN-3, RUN-4).
pub fn settings(settings: &api::RunnerSettings) -> Result<Settings, Invalid> {
    let run = match settings.run() {
        api::Run::Running => Run::Running,
        api::Run::Stopped => Run::Stopped,
        api::Run::Unspecified => {
            return Err(Invalid {
                field: "run",
                why: "it does not say whether the runner should run".to_owned(),
                next: "Say that it should be running or stopped.".to_owned(),
            });
        }
    };
    let env = settings.env.iter().map(|(name, value)| (&**name, &**value));
    let labels = settings.labels.iter().map(String::as_str);
    let mut checked = Settings::new(labels, env, run)?;
    checked.machine = machine(settings.machine.as_ref())?;
    Ok(checked)
}

/// Checks what a request wants of a Linux runner's machines (LNX-3).
fn machine(wanted: Option<&api::Machine>) -> Result<Machine, Invalid> {
    let wanted = wanted.copied().unwrap_or_default();
    let time_limit = wanted.time_limit.map(Duration::try_from).transpose();
    let time_limit = time_limit.map_err(|_| Invalid {
        field: "time_limit",
        why: "it is not a length of time".to_owned(),
        next: "Give one that is not negative, or none.".to_owned(),
    })?;
    let machine = Machine {
        cpus: Some(wanted.cpus).filter(|cpus| *cpus > 0),
        memory: Some(wanted.memory).filter(|memory| *memory > 0),
        disk: Some(wanted.disk).filter(|disk| *disk > 0),
        time_limit,
    };
    machine.check()?;
    Ok(machine)
}

pub fn to_api(runner: &Runner) -> api::Runner {
    let text = |text: Option<&str>| text.unwrap_or_default().to_owned();
    let identity = runner.identity();
    let (host, kind) = match identity.target() {
        Target::Repository(to) => (to.host(), Kind::Repository(to.to_string())),
        Target::Organisation(to) => (to.host(), Kind::Organisation(to.to_string())),
    };
    let run = match runner.settings.run {
        Run::Running => api::Run::Running,
        Run::Stopped => api::Run::Stopped,
    };
    let labels = runner.settings.labels.iter();
    let env = runner.settings.env.iter();
    api::Runner {
        identity: Some(api::RunnerIdentity {
            name: identity.name().to_string(),
            target: Some(api::Target {
                host: host.name().to_owned(),
                kind: Some(kind),
            }),
            account: identity.account().to_string(),
            group: text(identity.group().map(GroupName::as_str)),
            pool: text(identity.pool().map(PoolName::as_str)),
            gui: identity.gui(),
            linux: identity.linux(),
            arch: match identity.arch() {
                None => api::Arch::Unspecified,
                Some(Arch::Arm64) => api::Arch::Arm64,
                Some(Arch::X64) => api::Arch::X64,
            }
            .into(),
        }),
        settings: Some(api::RunnerSettings {
            labels: labels.map(ToString::to_string).collect(),
            env: env
                .map(|(name, value)| (name.to_string(), value.clone()))
                .collect(),
            run: run.into(),
            machine: (runner.settings.machine != Machine::default()).then(|| {
                let Machine {
                    cpus,
                    memory,
                    disk,
                    time_limit,
                } = runner.settings.machine;
                api::Machine {
                    cpus: cpus.unwrap_or_default(),
                    memory: memory.unwrap_or_default(),
                    disk: disk.unwrap_or_default(),
                    time_limit: time_limit.and_then(|limit| limit.try_into().ok()),
                }
            }),
        }),
        status: Some(status(runner)),
        registrations: runner.registrations,
        mark: runner.mark().to_string(),
    }
}

fn status(runner: &Runner) -> api::RunnerStatus {
    let state = runner.state();
    let mut blocked_reason = api::BlockedReason::Unspecified;
    let mut failed_reason = api::FailedReason::Unspecified;
    let in_api = match state {
        State::Installing => api::RunnerState::Installing,
        State::Registering => api::RunnerState::Registering,
        State::Stopped => api::RunnerState::Stopped,
        State::Starting => api::RunnerState::Starting,
        State::Idle => api::RunnerState::Idle,
        State::Busy { .. } => api::RunnerState::Busy,
        State::Draining { .. } => api::RunnerState::Draining,
        State::Blocked(reason) => {
            blocked_reason = match reason {
                Blocked::StorageUnavailable => api::BlockedReason::StorageUnavailable,
                Blocked::AccountMissing => api::BlockedReason::AccountMissing,
                Blocked::SessionRequired => api::BlockedReason::SessionRequired,
                Blocked::RegistrationUnavailable => api::BlockedReason::RegistrationUnavailable,
                Blocked::NoSpace => api::BlockedReason::NoSpace,
                Blocked::ImageMissing => api::BlockedReason::ImageMissing,
                Blocked::NoMemory => api::BlockedReason::NoMemory,
                Blocked::NoTranslator => api::BlockedReason::NoTranslator,
            };
            api::RunnerState::Blocked
        }
        State::Failed { reason, .. } => {
            failed_reason = match reason {
                Failed::InstallationFailed => api::FailedReason::InstallationFailed,
                Failed::RegistrationRefused => api::FailedReason::RegistrationRefused,
                Failed::RegistrationInterrupted => api::FailedReason::RegistrationInterrupted,
                Failed::RegistrationLost => api::FailedReason::RegistrationLost,
                Failed::KeepsDying => api::FailedReason::KeepsDying,
            };
            api::RunnerState::Failed
        }
        State::Removing => api::RunnerState::Removing,
    };
    let way_out = runner.way_out();
    api::RunnerStatus {
        state: in_api.into(),
        since: Some(runner.since().into()),
        job: state.job().unwrap_or_default().to_owned(),
        unsure_since: runner.unsure_since().map(Into::into),
        blocked_reason: blocked_reason.into(),
        failed_reason: failed_reason.into(),
        why: runner.why().unwrap_or_default().to_owned(),
        way_out: Some(api::WayOut {
            advice: way_out.advice,
            command: way_out.command,
        }),
        output_seen: match runner.output {
            Output::Nothing => api::OutputSeen::Nothing,
            Output::Unrecognised => api::OutputSeen::Unrecognised,
            Output::Recognised => api::OutputSeen::Recognised,
        }
        .into(),
    }
}

/// `registration-lost` for `FAILED_REASON_REGISTRATION_LOST`: the name that the rest of
/// Fartlek uses.
pub fn word(name: &str, prefix: &str) -> String {
    let word = name.strip_prefix(prefix).unwrap_or(name);
    word.to_lowercase().replace('_', "-")
}

#[cfg(test)]
mod tests {
    use std::task::Poll;

    use fartlek_core::account::{Account, AccountKind, UserName};
    use fartlek_core::operation::Subject;

    use super::*;

    /// The second of two begins while the first one is held in the middle of its change.
    #[tokio::test]
    async fn run_3_a_change_of_variables_waits_for_another_and_undoes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).await.unwrap();
        let ci = Account {
            name: AccountName::parse("ci").unwrap(),
            kind: AccountKind::Existing,
            user: UserName::parse("ci").unwrap(),
            path: None,
        };
        store.add_account(&ci, false).await.unwrap();
        let runners = Runners::new(store, Hub::new(vec![ci], vec![]));
        let nick = || RequestedBy {
            uid: 501,
            name: "nick".to_owned(),
        };
        let web = Identity::new(
            RunnerName::parse("web").unwrap(),
            Target::parse("acme/web").unwrap(),
            AccountName::parse("ci").unwrap(),
            None,
            None,
        );
        let settings = Settings::new([], [("KEEP", "0"), ("OLD", "0")], Run::Stopped).unwrap();
        let now = SystemTime::now();
        let web = Runner::new(web.unwrap(), Mark::new(1), settings, State::Stopped, now, 0);
        runners.add(web, nick()).await.unwrap();

        let claims = Claims::default();
        let web: Subject = subject(&RunnerName::parse("web").unwrap());
        let held = runners.hub.changing_runner().await;
        let one = EnvChange::new([("A", "1")], [], false).unwrap();
        let one = tokio::spawn({
            let (runners, claims) = (runners.clone(), claims.clone());
            async move { runners.change_env(&claims, "web", one, nick()).await }
        });
        while claims.is_free(&web) {
            tokio::task::yield_now().await;
        }
        let other = EnvChange::new([("B", "2")], ["OLD"], false).unwrap();
        let mut other = Box::pin(runners.change_env(&claims, "web", other, nick()));
        let mut look = Box::pin(runners.check_env(&claims, "web"));
        std::future::poll_fn(|context| {
            assert!(other.as_mut().poll(context).is_pending());
            assert!(look.as_mut().poll(context).is_pending());
            Poll::Ready(())
        })
        .await;
        drop(held);
        one.await.unwrap().unwrap();
        let after = other.await.unwrap();
        let all = [("A", "1"), ("B", "2"), ("KEEP", "0")];
        let all = Settings::new([], all, Run::Stopped).unwrap().env;
        assert_eq!(after.settings.env, all);
        assert_eq!(look.await.unwrap().settings.env, all);

        // Whatever else is changing it is not waited for.
        let _operation = claims.take(&web, Some(7)).unwrap();
        let busy = runners.check_env(&claims, "web").await;
        assert!(matches!(busy, Err(Problem::Busy(Some(7)))));
    }

    #[test]
    fn lnx_60_the_api_says_what_a_linux_runner_is_for() {
        let wanted = |linux, arch: api::Arch| api::RunnerIdentity {
            name: "scan".to_owned(),
            target: Some(api::Target {
                host: "github.com".to_owned(),
                kind: Some(Kind::Repository("acme/web".to_owned())),
            }),
            account: if linux {
                String::new()
            } else {
                "ci".to_owned()
            },
            linux,
            arch: arch.into(),
            ..Default::default()
        };
        use api::Arch::{Arm64, Unspecified, X64};
        for (asked, told) in [(Unspecified, Arm64), (Arm64, Arm64), (X64, X64)] {
            let made = identity(&wanted(true, asked)).unwrap();
            let settings = Settings::new([], [], Run::Running).unwrap();
            let now = std::time::SystemTime::now();
            let runner = Runner::new(made, Mark::new(1), settings, State::Stopped, now, 0);
            assert_eq!(to_api(&runner).identity.unwrap().arch(), told);
        }
        assert!(identity(&wanted(false, Unspecified)).is_ok());
        assert_eq!(identity(&wanted(false, X64)).unwrap_err().field, "arch");
    }

    /// A value for every state and reason, which `status` maps by hand.
    #[test]
    fn run_5_the_api_calls_each_state_and_reason_by_its_name() {
        let web = api::RunnerIdentity {
            name: "web".to_owned(),
            target: Some(api::Target {
                host: "github.com".to_owned(),
                kind: Some(Kind::Repository("acme/web".to_owned())),
            }),
            account: "ci".to_owned(),
            ..Default::default()
        };
        let web = identity(&web).unwrap();
        let wanted = Settings::new([], [], Run::Running).unwrap();
        let names = [
            ("installing", None),
            ("registering", None),
            ("stopped", None),
            ("starting", None),
            ("idle", None),
            ("busy", None),
            ("draining", None),
            ("removing", None),
        ];
        let blocked = Blocked::ALL.map(|reason| ("blocked", Some(reason.name())));
        let failed = Failed::ALL.map(|reason| ("failed", Some(reason.name())));
        for (name, reason) in names.into_iter().chain(blocked).chain(failed) {
            let text = || Some("text".to_owned());
            let state = State::from_parts(name, reason, text(), text()).unwrap();
            let now = std::time::SystemTime::now();
            let runner = Runner::new(web.clone(), Mark::new(1), wanted.clone(), state, now, 0);
            let status = to_api(&runner).status.unwrap();
            assert_eq!(word(status.state().as_str_name(), "RUNNER_STATE_"), name);
            let reasons = [
                word(status.blocked_reason().as_str_name(), "BLOCKED_REASON_"),
                word(status.failed_reason().as_str_name(), "FAILED_REASON_"),
            ];
            let expected = reason.unwrap_or("unspecified");
            assert!(reasons.contains(&expected.to_owned()), "{reasons:?}");
        }
    }
}
