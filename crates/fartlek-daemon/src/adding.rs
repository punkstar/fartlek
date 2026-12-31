//! Adding a runner: unpacking GitHub's runner, registering it with GitHub (RUN-14, RUN-20 to
//! RUN-29) and, if it is to run, starting it. Repairing one that has failed, or that cannot enter its
//! directory, is the same again, with a fresh token and in place of whatever there was on this machine
//! (RUN-29, RUN-42, RUN-49). What there was on GitHub, the client has removed by then (RUN-28).
//!
//! The steps have the names they have in `specs/runners/lifecycle.tla`, and end as they do
//! there. The model's `secret` is the registration token, `dir` the runner's directory, `creds`
//! the files in it that make a local registration, and `serial` the runner's registrations.
//!
//! What happens inside the runner's directory is in `runner_files.rs`.

use std::io::ErrorKind;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use fartlek_core::Secret;
use fartlek_core::operation::{Failure, Operation, Plan, Reason, RequestedBy, StepPlan};
use fartlek_core::runner::{
    Failed, Run, Runner, RunnerName, State, check_desktop, registration_inputs,
};
use fartlek_platform::{Environment, Platform, User};
use fartlek_store::RunnerAdded;
use serde::{Deserialize, Serialize};

use crate::accounts::Unusable;
use crate::given::LONGEST_WRITING;
use crate::operations::{Kinds, Operations, Taken, Work};
use crate::packages::Packages;
use crate::problem::Problem;
use crate::programs::{CONFIGURE, TAR, TOUCH};
use crate::runner_files::{MOMENT, Ran, RunnerFiles, last_words};
use crate::runners::{Runners, taken_by_other};
use crate::running::{Services, subject};
use crate::storage::{Storage, not_prepared};

/// They are stored, so they never change.
const ADD: &str = "add-runner";
const REPAIR: &str = "repair-runner";

const UNPACK: &str = "add.unpack";
const REGISTER: &str = "add.register";
const CREDS: &str = "add.creds";
const SERVICE: &str = "add.service";

/// The account's programs write this file once everything is unpacked.
const UNPACKED: &str = ".fartlek-unpacked";

/// How long GitHub's runner may take to register. It tries more than once by itself.
const LONGEST_REGISTERING: Duration = Duration::from_secs(5 * 60);

/// How `config.sh` says that GitHub has a runner with the name already. From
/// `src/Runner.Listener/Configuration/ConfigurationManager.cs` in GitHub's runner. It only
/// chooses the words of the advice.
const NAME_TAKEN: &str = "A runner exists with the same name";

/// The same for a runner group that the organisation does not have.
const NO_GROUP: &str = "Could not find any self-hosted runner group named";

/// Adds runners. Clones are the same one.
#[derive(Clone)]
pub struct Adder {
    runners: Runners,
    platform: Platform,
    packages: Packages,
    services: Services,
    storage: Storage,
}

impl Adder {
    pub fn new(
        runners: Runners,
        platform: Platform,
        packages: Packages,
        services: Services,
        storage: Storage,
    ) -> Self {
        Self {
            runners,
            platform,
            packages,
            services,
            storage,
        }
    }

    #[cfg(test)]
    pub fn packages(&self) -> &Packages {
        &self.packages
    }

    pub fn kinds(&self) -> Kinds {
        let kind = |kind: &'static str| {
            let this = self.clone();
            let restore = move |request: &str| {
                let request: Request = serde_json::from_str(request).ok()?;
                let name = RunnerName::parse(&request.name).ok()?;
                let how = match kind {
                    REPAIR => How::Repair,
                    _ => How::Add,
                };
                let work = this.adding(name, how, request.replace, request.start);
                Some(Arc::new(work) as Arc<dyn Work>)
            };
            (kind, Box::new(restore) as _)
        };
        Kinds::from([ADD, REPAIR].map(kind))
    }

    /// Finds out whether a new runner could be added now. It changes nothing.
    pub async fn check(&self, operations: &Operations, runner: &Runner) -> Result<(), Problem> {
        self.storage.check().await?;
        let name = runner.name();
        let work = self.adding(name.clone(), How::Add, false, false);
        let user = work.files.user(runner).await?;
        self.check_desktop(runner, &user).await?;
        let free = operations.claims().check_free(&subject(name));
        free.map_err(|Taken(holder)| Problem::Busy(holder))?;
        if self.runners.hub().runner(name.as_str()).is_some() {
            return Err(name.taken().into());
        }
        no_directory(name, &work.files.dir)
    }

    /// Makes sure that a new runner can have a desktop if it is to have one (GUI-3).
    async fn check_desktop(&self, runner: &Runner, user: &User) -> Result<(), Problem> {
        let identity = runner.identity();
        if !identity.gui() {
            return Ok(());
        }
        let known = self.runners.hub().account(identity.account());
        let is_managed = known.is_some_and(|known| known.account.managed().is_some());
        check_desktop(identity.account(), is_managed)?;
        // They need not be signed in now. But where nobody can say, it would never start.
        self.platform.sessions.is_signed_in(user.uid).await?;
        Ok(())
    }

    /// Records a new runner and starts to add it. Both happen or neither.
    pub async fn start(
        &self,
        operations: &Operations,
        runner: Runner,
        replace: bool,
        token: Secret,
        requested_by: RequestedBy,
    ) -> Result<u64, Problem> {
        let start = runner.settings.run == Run::Running;
        // Until the runner is recorded, somebody could choose another storage root.
        let stays = self.storage.stays().await;
        self.storage.check().await?;
        let work = self.adding(runner.name().clone(), How::Add, replace, start);
        // Not to leave a runner behind that failed for a reason that was known before.
        let user = work.files.user(&runner).await?;
        self.check_desktop(&runner, &user).await?;
        let runners = self.runners.clone();
        let dir = work.files.dir.clone();
        // Asked once nothing else can be changing a runner by this name.
        let save = async move |operation: Operation| {
            let _stays = stays;
            let name = runner.name();
            // The directory of a runner that has a record is its own, and then the name is taken.
            if runners.hub().runner(name.as_str()).is_none() {
                no_directory(name, &dir)?;
            }
            match runners.start_adding(runner.clone(), &operation).await? {
                RunnerAdded::Added => Ok(()),
                RunnerAdded::NameTaken => Err(name.taken().into()),
                clash @ (RunnerAdded::NameOfPool | RunnerAdded::PoolOfRunner) => {
                    Err(taken_by_other(&runner, clash).into())
                }
                RunnerAdded::NoSuchAccount => Err(Problem::NoSuchAccount),
                RunnerAdded::AccountNotReady => Err(Problem::account_not_ready(
                    runners.hub(),
                    runner.identity().account(),
                )),
            }
        };
        operations
            .start_with(Arc::new(work), Some(token), requested_by, save)
            .await
    }

    /// Finds out whether a runner can be repaired now. The runner is as it is after the last that it
    /// printed.
    pub async fn check_repair(
        &self,
        operations: &Operations,
        name: &str,
        now: bool,
    ) -> Result<Arc<Runner>, Problem> {
        let find = || self.runners.hub().runner(name);
        let runner = find().ok_or(Problem::NoSuchRunner)?;
        // First, because it may be that nothing is wrong with it, whatever else goes on (DMN-45).
        self.repairable(runner.name(), now).await?;
        self.storage.check().await?;
        let free = operations.claims().check_free(&subject(runner.name()));
        // A drain makes room for what cannot wait.
        let makes_room = now && self.services.listener().drains().has(runner.name());
        if let (Err(Taken(holder)), false) = (free, makes_room) {
            return Err(Problem::Busy(holder));
        }
        find().ok_or(Problem::NoSuchRunner)
    }

    /// Makes sure that a runner can be repaired, and returns the id that its account's user has now.
    async fn repairable(&self, name: &RunnerName, now: bool) -> Result<u32, Problem> {
        let find = || self.runners.hub().runner(name.as_str());
        if find().ok_or(Problem::NoSuchRunner)?.is_live() {
            self.services.listener().listen_to_the_end(name).await;
        }
        let runner = find().ok_or(Problem::NoSuchRunner)?;
        let work = self.adding(name.clone(), How::Repair, false, false);
        let uid = match work.files.user(&runner).await {
            Ok(user) => Ok(user.uid),
            // Then nobody knows whether something is wrong with it.
            Err(unusable @ Unusable::Platform(_)) => return Err(unusable.into()),
            Err(unusable) => Err(unusable),
        };
        runner.check_repair(uid.as_ref().ok().copied(), now)?;
        Ok(uid?)
    }

    /// Starts to register a runner again that has failed, or that cannot enter its directory (RUN-28,
    /// RUN-42, RUN-49).
    pub async fn repair(
        &self,
        operations: &Operations,
        name: &str,
        repair: Repair,
        token: Secret,
        requested_by: RequestedBy,
    ) -> Result<u64, Problem> {
        let Repair {
            replace,
            now,
            start,
        } = repair;
        let runner = self.check_repair(operations, name, now).await?;
        let name = runner.name().clone();
        if now {
            self.services.make_room(operations, &name).await;
        }
        let start = start || runner.settings.run == Run::Running;
        let work = self.adding(name.clone(), How::Repair, replace, start);
        let this = self.clone();
        // Asked once nothing else can be changing it.
        let save = async move |operation: Operation| {
            let uid = this.repairable(&name, now).await?;
            let begin = |runner: &mut Runner| {
                // It may have begun a job since.
                runner.check_repair(Some(uid), now)?;
                if start {
                    runner.settings.run = Run::Running;
                }
                runner.enter(State::Installing, SystemTime::now());
                Ok(())
            };
            this.runners.start_changing(&name, begin, &operation).await
        };
        operations
            .start_with(Arc::new(work), Some(token), requested_by, save)
            .await
    }

    fn adding(&self, name: RunnerName, how: How, replace: bool, start: bool) -> Adding {
        let files = RunnerFiles {
            runners: self.runners.clone(),
            platform: self.platform.clone(),
            dir: self.storage.root().runner(&name),
            again: format!("To try again, run `fartlek repair {name}`."),
            name: name.clone(),
        };
        Adding {
            adder: self.clone(),
            files,
            name,
            how,
            replace,
            start,
        }
    }
}

/// How a client wants a runner repaired.
#[derive(Clone, Copy, Debug, Default)]
pub struct Repair {
    /// Whether the name may be taken from something else (RUN-28).
    pub replace: bool,
    /// Whether it is repaired although it runs a job (RUN-49).
    pub now: bool,
    /// Whether it is to run afterwards, also if it is meant to be stopped now.
    pub start: bool,
}

/// Refuses a name whose directory is there although no runner has the name (RUN-48).
fn no_directory(name: &RunnerName, dir: &Path) -> Result<(), Problem> {
    match is_there(dir)? {
        true => Err(name.directory_taken(dir).into()),
        false => Ok(()),
    }
}

/// Whether there is anything at the place of a runner's directory or of a home, also a link that leads nowhere. That is all root
/// asks. It does not look inside (RUN-47).
pub fn is_there(dir: &Path) -> fartlek_platform::Result<bool> {
    match std::fs::symlink_metadata(dir) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(fartlek_platform::Error::Failed {
            what: format!("find out whether {dir:?} is there"),
            why: error.to_string(),
        }),
    }
}

/// What becomes of what there is already.
#[derive(Clone, Copy, PartialEq, Eq)]
enum How {
    /// There is nothing.
    Add,
    /// All of it is deleted first (RUN-29).
    Repair,
}

/// The request, as it is stored with the operation. What the runner is, is in its own record. A
/// [`Secret`] would not compile here.
#[derive(Serialize, Deserialize)]
struct Request {
    name: String,
    replace: bool,
    /// Whether it ends with the runner running: the model's `thenRun`. An older daemon that did
    /// not say never started one.
    #[serde(default)]
    start: bool,
}

/// One runner being added.
struct Adding {
    adder: Adder,
    name: RunnerName,
    how: How,
    /// Whether the name may be taken from something else that GitHub has under it: the model's
    /// `replace`. Only if the person said so (RUN-22, RUN-28).
    replace: bool,
    start: bool,
    files: RunnerFiles,
}

impl Adding {
    fn runner(&self) -> Result<Arc<Runner>, Failure> {
        self.adder.runners.required(&self.name)
    }

    async fn change(&self, change: impl FnOnce(&mut Runner) + Send) -> Result<(), Failure> {
        self.adder.runners.change_required(&self.name, change).await
    }

    /// `add.unpack`: makes sure that the runner's directory is there and has everything in it.
    async fn unpack(&self) -> Result<(), Failure> {
        if self.how == How::Repair {
            // One that has failed has no service, and any other is not to go on while it is repaired
            // (RUN-49). What it runs is about to be deleted.
            self.adder.services.remove(&self.name).await?;
        }
        let runner = self.runner()?;
        let user = self.files.user(&runner).await;
        let user = user.map_err(|unusable| self.unusable(unusable))?;
        // The package is not deleted for as long as this exists.
        let package = self.adder.packages.get(None).await.map_err(|error| {
            let next = error.next_step();
            Failure {
                next: format!("{next} {}", self.files.again),
                ..error.into()
            }
        })?;
        let prepared = self.adder.storage.prepare();
        prepared.map_err(|error| not_prepared(error, &self.files.again))?;
        if self.how == How::Repair {
            // Nothing of it is trusted or needed. The script refuses to register where there is a
            // registration, and jobs could have changed the script that gets the token (RUN-29). The
            // directory goes too, because the account's user may be another one by now.
            let removed = self.files.remove_directory().await;
            removed.map_err(|why| self.files.failed(why))?;
        } else if runner.uid.is_none() {
            // This has made no directory yet. One that came while the package was being fetched is
            // no more this runner's than one that was there before (RUN-48).
            self.require_free()?;
        }
        // Stored first, so that a directory never belongs to somebody whom nobody wrote down.
        self.change(|runner| runner.uid = Some(user.uid)).await?;
        let directories = &self.adder.platform.directories;
        let given = directories.give(&self.files.dir, &user).await;
        given.map_err(|error| {
            tracing::error!(runner = %self.name, "{error}");
            self.files
                .failed(format!("its directory {:?} cannot be used", self.files.dir))
        })?;
        // A runner that was unpacked may have updated itself since, so it is not done again.
        if self.files.has(UNPACKED).await? {
            return Ok(());
        }
        let args = ["-xzf".into(), package.path().into()];
        self.files
            .must("unpacking GitHub's runner", TAR, &args, LONGEST_WRITING)
            .await?;
        let what = "marking GitHub's runner as unpacked";
        self.files
            .must(what, TOUCH, &[UNPACKED.into()], MOMENT)
            .await
    }

    fn require_free(&self) -> Result<(), Failure> {
        let dir = &self.files.dir;
        let there = is_there(dir).map_err(|error| {
            tracing::error!(runner = %self.name, "{error}");
            self.files.failed(format!("{dir:?} cannot be looked at"))
        })?;
        if !there {
            return Ok(());
        }
        let taken = self.name.directory_taken(dir);
        Err(Failure {
            next: format!("Move or delete it first. {}", self.files.again),
            ..self.files.failed(taken.why)
        })
    }

    /// Removes the directory that this runner was given. If it never was given one, whatever is there
    /// is somebody else's and stays (RUN-46). While the storage root is not there, nothing can be
    /// removed. What is left is this runner's, and goes when it is repaired or removed.
    async fn remove_own_directory(&self) -> Result<(), String> {
        if self.adder.storage.check().await.is_err() {
            return Ok(());
        }
        match self.runner().map_err(|failure| failure.why)?.uid {
            Some(_) => self.files.remove_directory().await,
            None => Ok(()),
        }
    }

    /// Leaves nothing of it on this machine. A runner that had not failed may still have its service.
    async fn remove_what_is_there(&self) -> Result<(), String> {
        if self.how == How::Repair {
            let removed = self.adder.services.remove(&self.name).await;
            removed.map_err(|failure| failure.why)?;
        }
        self.remove_own_directory().await
    }

    /// `add.register`: has GitHub's runner register itself. The token goes to its script, through
    /// the environment, and nowhere else (RUN-21).
    async fn register(&self, token: Option<&Secret>) -> Result<(), Failure> {
        let token = token.ok_or_else(|| self.files.failed("there is no token".to_owned()))?;
        // Only this step puts the runner in this state. So a registration that is there now was
        // made by this step, the last time it ran.
        if *self.runner()?.state() == State::Registering && self.files.is_registered().await? {
            return Ok(());
        }
        // Stored first, so that GitHub never knows of a registration that was not counted.
        self.change(|runner| runner.start_registering(SystemTime::now()))
            .await?;
        let mut inputs = Environment::new();
        for (name, value) in registration_inputs(&*self.runner()?, self.replace) {
            inputs.set(name, value);
        }
        inputs.set("ACTIONS_RUNNER_INPUT_TOKEN", token.expose());
        let script = self.files.dir.join(CONFIGURE);
        let ran = self
            .files
            .run_as_account(script, &[], inputs, LONGEST_REGISTERING);
        let output = match ran.await {
            Ran::ToItsEnd(output) => output,
            Ran::Never(failure) => return Err(failure),
            Ran::Perhaps(why) => {
                return Err(self.unknown(format!("GitHub's runner was registering, and {why}")));
            }
        };
        if output.success() {
            return Ok(());
        }
        let said = last_words(&output, Some(token));
        let said = said.unwrap_or("it did not say why".to_owned());
        // It can also fail after GitHub has registered it. Then its credentials are there.
        let refused =
            output.code.is_some() && matches!(self.files.has_any_registration().await, Ok(false));
        if !refused {
            return Err(self.unknown(format!(
                "GitHub's runner failed while it was registering: {said}"
            )));
        }
        let runner = self.runner()?;
        let target = runner.identity().target();
        let name = &self.name;
        if said.starts_with(NAME_TAKEN) {
            return Err(Failure {
                why: format!("GitHub already has a runner called `{name}` for {target}"),
                next: format!(
                    "To take its name over, run `fartlek repair {name} --replace`. To leave it \
                     alone, run `fartlek rm {name}` and add this runner with another name."
                ),
                ..self.files.failed(String::new())
            });
        }
        if let Some(group) = runner.identity().group()
            && said.starts_with(NO_GROUP)
        {
            return Err(Failure {
                why: format!("{target} has no runner group called `{group}`"),
                // A runner's group never changes (RUN-2).
                next: format!(
                    "Make that group on GitHub and run `fartlek repair {name}`. Or run `fartlek rm \
                     {name}` and add this runner again with a group that {target} has."
                ),
                ..self.files.failed(String::new())
            });
        }
        Err(self.files.failed(format!(
            "GitHub's runner could not register with {target}: {said}"
        )))
    }

    /// `add.creds`: makes sure that the registration is on this machine. The script has written
    /// it, or there is none.
    async fn finish(&self) -> Result<(), Failure> {
        match self.files.is_registered().await {
            Ok(true) => {}
            Ok(false) => {
                let why = "GitHub's runner said that it was registered, and did not write down its \
                           registration";
                return Err(self.unknown(why.to_owned()));
            }
            Err(failure) => return Err(self.unknown(failure.why)),
        }
        self.change(|runner| {
            // One that is to run is not done yet.
            if !self.start {
                runner.stopped(SystemTime::now());
            }
        })
        .await
    }

    /// `add.service`: starts it. It is registered by now, and stays that whatever happens here.
    async fn serve(&self) -> Result<(), Failure> {
        let started = self.adder.services.start(&self.name).await;
        started.map_err(|failure| Failure {
            next: format!(
                "It is registered, and stopped. To start it, run `fartlek start {}`.",
                self.name
            ),
            ..failure
        })
    }

    /// Records that the runner has failed. It goes on trying, because a runner that is being
    /// added by nothing would be stuck.
    async fn fail(&self, reason: Failed, why: &str) {
        let state = State::Failed {
            reason,
            why: why.to_owned(),
        };
        let fail = |runner: &mut Runner| runner.enter(state.clone(), SystemTime::now());
        while self.change(fail).await.is_err() && self.runner().is_ok() {
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    }

    fn unknown(&self, why: String) -> Failure {
        Failure {
            reason: Reason::OutcomeUnknown,
            next: self.after_interruption(),
            why,
        }
    }

    /// What helps when GitHub may or may not have registered the runner (RUN-27).
    fn after_interruption(&self) -> String {
        let name = &self.name;
        format!(
            "GitHub may have registered it. To register it again under the same name, run \
             `fartlek repair {name}`. To remove it, run `fartlek rm {name}`."
        )
    }

    fn unusable(&self, unusable: crate::accounts::Unusable) -> Failure {
        unusable.failure(&self.name, &self.files.again)
    }
}

#[tonic::async_trait]
impl Work for Adding {
    fn plan(&self) -> Plan {
        // The model holds its secret until the local registration is there, and so does this. A
        // daemon that dies before that cannot go on with any of them (DMN-43).
        let step = |name, title: &str, can_undo| StepPlan {
            name,
            title: title.to_owned(),
            needs_secret: true,
            can_undo,
            settles: false,
        };
        let (kind, verb, unpack, register) = match self.how {
            How::Repair => (
                REPAIR,
                "repair",
                "Install GitHub's runner anew",
                "Register it with GitHub again",
            ),
            How::Add => (
                ADD,
                "add",
                "Download and unpack GitHub's runner",
                "Register it with GitHub",
            ),
        };
        let mut steps = vec![
            step(UNPACK, unpack, true),
            step(REGISTER, register, true),
            StepPlan {
                // From here on it is a runner like any other, also if it cannot be started.
                settles: true,
                ..step(CREDS, "Check its registration", false)
            },
        ];
        if self.start {
            steps.push(StepPlan {
                needs_secret: false,
                ..step(SERVICE, "Start its service", true)
            });
        }
        let request = Request {
            name: self.name.to_string(),
            replace: self.replace,
            start: self.start,
        };
        Plan {
            kind,
            // It holds only a text and a yes or no, which always become JSON.
            request: serde_json::to_string(&request).unwrap_or_default(),
            what: format!("{verb} the runner {}", self.name),
            subject: subject(&self.name),
            steps,
        }
    }

    async fn run(&self, step: &str, secret: Option<&Secret>) -> Result<(), Failure> {
        let (storage, again) = (&self.adder.storage, &self.files.again);
        // Before anything of the runner is touched, and before GitHub hears of it.
        if matches!(step, UNPACK | REGISTER) {
            let there = storage.check().await;
            there.map_err(|unavailable| unavailable.failure(again))?;
        }
        let done = match step {
            UNPACK => self.unpack().await,
            REGISTER => self.register(secret).await,
            CREDS => self.finish().await,
            // Without the storage root, it is blocked, which is no failure.
            SERVICE => return self.serve().await,
            step => Err(self.files.failed(format!("there is no step {step}"))),
        };
        match (done, storage.check().await) {
            (Err(failure), Err(unavailable)) => Err(unavailable.explains(failure, again)),
            (done, _) => done,
        }
    }

    async fn undo(&self, step: &str, because: &Failure) -> Result<(), String> {
        let state = self.runner().map(|runner| runner.state().clone());
        let state = state.map_err(|failure| failure.why)?;
        match (step, state) {
            (SERVICE, _) => {
                let removed = self.adder.services.stop(&self.name).await;
                removed.map_err(|failure| failure.why)
            }
            // What happened is recorded already, by this same undoing before the daemon died.
            (REGISTER, State::Failed { .. }) => Ok(()),
            (REGISTER, _) => {
                let (reason, why) = match because.reason {
                    Reason::StepFailed => (Failed::RegistrationRefused, &*because.why),
                    Reason::SecretLost => (
                        Failed::RegistrationInterrupted,
                        "the daemon stopped while GitHub was registering it, so GitHub may or may \
                         not know it",
                    ),
                    _ => (Failed::RegistrationInterrupted, &*because.why),
                };
                self.fail(reason, why).await;
                Ok(())
            }
            // GitHub may have registered it, and nobody has looked yet, so nothing is lost
            // (RUN-27).
            (
                UNPACK,
                State::Failed {
                    reason: Failed::RegistrationInterrupted,
                    ..
                },
            ) => Ok(()),
            (UNPACK, State::Failed { .. }) => self.remove_what_is_there().await,
            (UNPACK, _) => {
                let why = match because.reason {
                    Reason::SecretLost => "the daemon stopped while it was being installed",
                    _ => &because.why,
                };
                self.fail(Failed::InstallationFailed, why).await;
                self.remove_what_is_there().await
            }
            _ => Ok(()),
        }
    }

    fn after_lost_secret(&self) -> Option<String> {
        let name = &self.name;
        let next = format!("Run `fartlek repair {name}`, which goes on with a new token.");
        Some(next)
    }
}

#[cfg(test)]
mod repairing;
#[cfg(test)]
pub mod tests;
