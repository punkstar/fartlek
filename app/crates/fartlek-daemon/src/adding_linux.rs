//! Adding a Linux runner: its own user (LNX-2), its directory and its permission to be registered, and,
//! if it is to run, starting it. Repairing one that has failed is the same again.
//!
//! Nothing here talks to GitHub, and nobody gives a token: the key keeper registers each machine when
//! it starts (D-020).

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use fartlek_core::Secret;
use fartlek_core::account::Account;
use fartlek_core::operation::{Failure, Operation, Plan, RequestedBy, StepPlan};
use fartlek_core::runner::{Failed, Run, Runner, RunnerName, State};
use fartlek_platform::Platform;
use serde::{Deserialize, Serialize};

use crate::adding::no_directory;
use crate::given::LONGEST_WRITING;
use crate::linux::Linux;
use crate::managed::{ManagedAccounts, Own};
use crate::operations::{Kinds, Operations, Taken, Work};
use crate::packages::Packages;
use crate::problem::Problem;
use crate::programs::{LOCAL_REGISTRATION, TAR, TOUCH};
use crate::runner_files::{MOMENT, RunnerFiles};
use crate::runners::{Runners, kept};
use crate::running::{Services, subject};
use crate::storage::{Storage, not_prepared};

/// They are stored, so they never change.
const ADD: &str = "add-linux-runner";
const REPAIR: &str = "repair-linux-runner";

const USER: &str = "linux.user";
const FILES: &str = "linux.files";
const SERVICE: &str = "linux.service";

/// Adds Linux runners. Clones are the same one.
#[derive(Clone)]
pub struct LinuxAdder {
    pub runners: Runners,
    pub platform: Platform,
    /// Only a pretend runner comes from here.
    pub packages: Packages,
    pub services: Services,
    pub storage: Storage,
    pub managed: ManagedAccounts,
    pub linux: Linux,
}

impl LinuxAdder {
    pub fn kinds(&self) -> Kinds {
        let kind = |kind: &'static str| {
            let this = self.clone();
            let restore = move |request: &str| {
                let request: Request = serde_json::from_str(request).ok()?;
                let name = RunnerName::parse(&request.name).ok()?;
                let work = this.adding(name, kind == REPAIR, request.start);
                Some(Arc::new(work) as Arc<dyn Work>)
            };
            (kind, Box::new(restore) as _)
        };
        Kinds::from([ADD, REPAIR].map(kind))
    }

    /// Finds out whether a new runner could be added now. It changes nothing.
    pub async fn check(&self, operations: &Operations, runner: &Runner) -> Result<(), Problem> {
        let name = runner.name();
        let free = operations.claims().check_free(&subject(name));
        free.map_err(|Taken(holder)| Problem::Busy(holder))?;
        self.check_new(runner).await.map(drop)
    }

    /// Returns the account that the runner would get.
    async fn check_new(&self, runner: &Runner) -> Result<Account, Problem> {
        self.linux.check_ready(runner.identity().target())?;
        self.linux.check_translator(runner.identity().arch())?;
        self.storage.check().await?;
        let (name, account) = (runner.name(), runner.identity().account());
        if self.runners.hub().runner(name.as_str()).is_some() {
            return Err(name.taken().into());
        }
        // Somebody else's, whoever made it.
        if self.runners.hub().account(account).is_some() {
            return Err(account.taken().into());
        }
        no_directory(name, &self.storage.root().runner(name))?;
        self.linux.check_share(&runner.settings.machine)?;
        // It also refuses a user and a home that are there already.
        let known = self.managed.check_creation(account).await?;
        Ok(known.account)
    }

    /// Records a new runner with its account, and starts to add it. All of that happens or nothing.
    pub async fn start(
        &self,
        operations: &Operations,
        runner: Runner,
        requested_by: RequestedBy,
    ) -> Result<u64, Problem> {
        let start = runner.settings.run == Run::Running;
        // Until the runner is recorded, somebody could choose another storage root.
        let stays = self.storage.stays().await;
        let work = self.adding(runner.name().clone(), false, start);
        let this = self.clone();
        // Asked once nothing else can be changing a runner by this name.
        let save = async move |operation: Operation| {
            let _stays = stays;
            let account = this.check_new(&runner).await?;
            let runners = &this.runners;
            let added = runners.start_adding_linux(runner.clone(), account, &operation);
            kept(runners.hub(), &runner, added.await?)
        };
        let work = Arc::new(work);
        operations.start_with(work, None, requested_by, save).await
    }

    /// Finds out whether a runner can be repaired now: only one that has failed can (RUN-49).
    pub async fn check_repair(
        &self,
        operations: &Operations,
        name: &str,
        now: bool,
    ) -> Result<Arc<Runner>, Problem> {
        let runner = self.runners.hub().runner(name);
        let runner = runner.ok_or(Problem::NoSuchRunner)?;
        runner.check_repair(runner.uid, now)?;
        self.storage.check().await?;
        let free = operations.claims().check_free(&subject(runner.name()));
        free.map_err(|Taken(holder)| Problem::Busy(holder))?;
        Ok(runner)
    }

    /// Starts to make a runner anew that has failed. It keeps its user.
    pub async fn repair(
        &self,
        operations: &Operations,
        name: &str,
        now: bool,
        start: bool,
        requested_by: RequestedBy,
    ) -> Result<u64, Problem> {
        let runner = self.check_repair(operations, name, now).await?;
        let name = runner.name().clone();
        let start = start || runner.settings.run == Run::Running;
        let work = Arc::new(self.adding(name.clone(), true, start));
        let this = self.clone();
        // Asked once nothing else can be changing it.
        let save = async move |operation: Operation| {
            let begin = |runner: &mut Runner| {
                runner.check_repair(runner.uid, now)?;
                if start {
                    runner.settings.run = Run::Running;
                }
                runner.enter(State::Installing, SystemTime::now());
                Ok(())
            };
            this.runners.start_changing(&name, begin, &operation).await
        };
        operations.start_with(work, None, requested_by, save).await
    }

    fn adding(&self, name: RunnerName, repair: bool, start: bool) -> AddingLinux {
        let files = RunnerFiles {
            runners: self.runners.clone(),
            platform: self.platform.clone(),
            dir: self.storage.root().runner(&name),
            again: format!(
                "To try again, run `fartlek repair {name}`. To give it up, run `fartlek rm {name}`."
            ),
            name: name.clone(),
        };
        AddingLinux {
            adder: self.clone(),
            files,
            name,
            repair,
            start,
        }
    }
}

/// The request, as it is stored with the operation. What the runner is, is in its own record.
#[derive(Serialize, Deserialize)]
struct Request {
    name: String,
    start: bool,
}

/// One Linux runner being added.
struct AddingLinux {
    adder: LinuxAdder,
    files: RunnerFiles,
    name: RunnerName,
    repair: bool,
    start: bool,
}

impl AddingLinux {
    fn runner(&self) -> Result<Arc<Runner>, Failure> {
        self.adder.runners.required(&self.name)
    }

    async fn change(&self, change: impl FnOnce(&mut Runner) + Send) -> Result<(), Failure> {
        self.adder.runners.change_required(&self.name, change).await
    }

    fn own(&self) -> Result<Own, Failure> {
        let runner = self.runner()?;
        let account = runner.identity().account();
        let again = self.files.again.clone();
        Ok(self.adder.managed.own(account, false, again))
    }

    /// Makes sure that the runner has its directory, and that its user can have registrations.
    async fn give_files(&self) -> Result<(), Failure> {
        if self.repair {
            self.adder.services.remove(&self.name).await?;
        }
        let runner = self.runner()?;
        let user = self.files.user(&runner).await;
        let user = user.map_err(|unusable| unusable.failure(&self.name, &self.files.again))?;
        let prepared = self.adder.storage.prepare();
        prepared.map_err(|error| not_prepared(error, &self.files.again))?;
        if self.repair {
            let removed = self.files.remove_directory().await;
            removed.map_err(|why| self.files.failed(why))?;
        }
        let failed = |why: &str, error: &dyn std::fmt::Display| {
            tracing::error!(runner = %self.name, "{error}");
            self.files.failed(why.to_owned())
        };
        // Stored first, so that a directory never belongs to somebody whom nobody wrote down, and
        // so that no registration is ever left on GitHub unnoticed.
        self.change(|runner| {
            runner.uid = Some(user.uid);
            runner.on_github = true;
        })
        .await?;
        let given = self.adder.platform.directories.give(&self.files.dir, &user);
        let given = given.await;
        given.map_err(|error| failed("its directory cannot be used", &error))?;
        if self.adder.linux.is_pretend() {
            self.pretend().await?;
        }
        let allowed = self.adder.linux.allow(&runner, user.uid);
        allowed.map_err(|error| failed("the key keeper cannot be told of it", &error))?;
        self.change(|runner| {
            if !self.start {
                runner.stopped(SystemTime::now());
            }
        })
        .await
    }

    /// A pretend Linux runner is the same program that any other pretend runner is.
    async fn pretend(&self) -> Result<(), Failure> {
        let package = self.adder.packages.get(None).await?;
        let args = ["-xzf".into(), package.path().into()];
        let what = "unpacking the pretend runner";
        self.files.must(what, TAR, &args, LONGEST_WRITING).await?;
        for file in LOCAL_REGISTRATION {
            let what = "registering the pretend runner";
            self.files.must(what, TOUCH, &[file.into()], MOMENT).await?;
        }
        Ok(())
    }
}

#[tonic::async_trait]
impl Work for AddingLinux {
    fn plan(&self) -> Plan {
        let step = |name, title: &str, settles| StepPlan {
            name,
            title: title.to_owned(),
            needs_secret: false,
            can_undo: true,
            settles,
        };
        let (kind, verb) = match self.repair {
            true => (REPAIR, "repair"),
            false => (ADD, "add"),
        };
        let mut steps = vec![
            step(USER, "Make a hidden user for it", false),
            // From here on it is a runner like any other, also if it cannot be started.
            step(FILES, "Let it register its Linux machines", true),
        ];
        if self.start {
            steps.push(step(SERVICE, "Start its service", false));
        }
        let request = Request {
            name: self.name.to_string(),
            start: self.start,
        };
        Plan {
            kind,
            // It holds only a text and a yes or no, which always become JSON.
            request: serde_json::to_string(&request).unwrap_or_default(),
            what: format!("{verb} the Linux runner {}", self.name),
            subject: subject(&self.name),
            steps,
        }
    }

    async fn run(&self, step: &str, _secret: Option<&Secret>) -> Result<(), Failure> {
        let (storage, again) = (&self.adder.storage, &self.files.again);
        if matches!(step, USER | FILES) {
            let there = storage.check().await;
            there.map_err(|unavailable| unavailable.failure(again))?;
        }
        let done = match step {
            USER => self.own()?.create().await,
            FILES => self.give_files().await,
            SERVICE => {
                let started = self.adder.services.start(&self.name).await;
                return started.map_err(|failure| Failure {
                    next: format!(
                        "It is stopped. To start it, run `fartlek start {}`.",
                        self.name
                    ),
                    ..failure
                });
            }
            step => Err(self.files.failed(format!("there is no step {step}"))),
        };
        match (done, storage.check().await) {
            (Err(failure), Err(unavailable)) => Err(unavailable.explains(failure, again)),
            (done, _) => done,
        }
    }

    /// Nothing that was made is deleted: a repair goes on with it, and a removal deletes all of it.
    async fn undo(&self, step: &str, because: &Failure) -> Result<(), String> {
        if step == SERVICE {
            let removed = self.adder.services.stop(&self.name).await;
            return removed.map_err(|failure| failure.why);
        }
        let state = State::Failed {
            reason: Failed::InstallationFailed,
            why: because.why.clone(),
        };
        // It goes on trying, because a runner that is being added by nothing would be stuck.
        loop {
            let state = state.clone();
            let fail = self.change(|runner| {
                if !matches!(runner.state(), State::Failed { .. }) {
                    runner.enter(state, SystemTime::now());
                }
            });
            if fail.await.is_ok() || self.runner().is_err() {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    }
}
