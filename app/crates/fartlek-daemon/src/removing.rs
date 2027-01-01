//! Removing a runner from this machine: stopping it, and deleting what there is of it (RUN-62 to
//! RUN-68, RUN-94 to RUN-97).
//!
//! The steps have the names they have in the model of the lifecycle, in `specs/runners/`. What the
//! model calls `mode` is [`Mode`], and what [`Remover::check`] gives the client is the daemon's half
//! of its `look`. The other half is GitHub's, which the daemon cannot ask (D-007).
//!
//! The registration is not dealt with here. The client removes it through GitHub's API before it asks
//! for this (RUN-95), so nothing here is ever given a token, and nothing from the runner's directory
//! is started: a job could have changed it (D-013).
//!
//! From the moment the removal is accepted, the runner's record says that it is being removed, and
//! nothing leads back (RUN-97). None of the steps needs anything that a daemon can lose, so the next
//! daemon goes on with them. If one fails, the next removal goes on from there (RUN-66).
//!
//! If the volume with the runner's files is lost for good, the runner is removed without them (STO-26).
//! Then there is no `rm.dir`, and nothing here looks at where the files were.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

use fartlek_core::Secret;
use fartlek_core::operation::{Failure, Operation, Plan, RequestedBy, StepPlan};
use fartlek_core::runner::{Mode, Runner, RunnerName, own_account};
use fartlek_core::storage::if_lost;
use fartlek_platform::Platform;
use serde::{Deserialize, Serialize};

use crate::given::nobody_s;
use crate::linux::Linux;
use crate::logs;
use crate::managed::{ManagedAccounts, Own};
use crate::operations::{Kinds, Operations, Taken, Work};
use crate::problem::Problem;
use crate::runner_files::RunnerFiles;
use crate::runners::Runners;
use crate::running::{Services, subject};

/// It is stored, so it never changes.
const KIND: &str = "remove-runner";

const STOP: &str = "rm.stop";
const DIR: &str = "rm.dir";
const USER: &str = "rm.user";
const RECORD: &str = "rm.record";

/// Removes runners. Clones are the same one.
#[derive(Clone)]
pub struct Remover {
    runners: Runners,
    platform: Platform,
    services: Services,
    managed: ManagedAccounts,
    linux: Linux,
}

/// What a client asks for.
#[derive(Debug)]
pub struct Removal {
    /// How often the runner had been registered when the client looked (RUN-68).
    pub registrations: u32,
    /// Whether it is removed although it runs a job (RUN-65).
    pub now: bool,
    pub mode: Mode,
    /// Whether its files and its log stay where they are, because their volume is lost (STO-26).
    pub leave_data: bool,
}

impl Remover {
    pub fn new(
        runners: Runners,
        platform: Platform,
        services: Services,
        managed: ManagedAccounts,
        linux: Linux,
    ) -> Self {
        Self {
            runners,
            platform,
            services,
            managed,
            linux,
        }
    }

    pub fn kinds(&self) -> Kinds {
        let this = self.clone();
        let restore = move |request: &str| {
            let request: Request = serde_json::from_str(request).ok()?;
            let name = RunnerName::parse(&request.name).ok()?;
            Some(Arc::new(this.removing(name, request)) as Arc<dyn Work>)
        };
        Kinds::from([(KIND, Box::new(restore) as _)])
    }

    /// Finds out whether a runner can be removed now: the daemon's half of the model's `ClientLook`.
    /// The runner is as it is after the last that it printed.
    pub async fn check(
        &self,
        operations: &Operations,
        name: &str,
        now: bool,
        leave_data: bool,
    ) -> Result<Arc<Runner>, Problem> {
        let runner = self.find(name)?;
        self.check_storage(runner.name(), leave_data).await?;
        let free = operations.claims().check_free(&subject(runner.name()));
        // A drain makes room for what cannot wait.
        let makes_room = now && self.services.listener().drains().has(runner.name());
        if let (Err(Taken(holder)), false) = (free, makes_room) {
            return Err(Problem::Busy(holder));
        }
        let runner = self.idle_enough(runner.name(), now).await?;
        if !leave_data {
            self.can_delete(&runner)?;
        }
        Ok(runner)
    }

    /// Where a runner's files and its log are.
    pub fn data(&self, name: &RunnerName) -> [PathBuf; 2] {
        [
            self.services.directory(name),
            self.services.log_directory(name),
        ]
    }

    /// Starts to remove a runner: the model's `ReqRemove`. Its record says so together with the
    /// operation's, or neither does.
    pub async fn start(
        &self,
        operations: &Operations,
        name: &str,
        removal: Removal,
        requested_by: RequestedBy,
    ) -> Result<u64, Problem> {
        let Removal {
            registrations,
            now,
            mode,
            leave_data,
        } = removal;
        let runner = self.find(name)?;
        self.check_storage(runner.name(), leave_data).await?;
        if now {
            self.services.make_room(operations, runner.name()).await;
        }
        let name = runner.name().clone();
        let request = Request {
            name: name.to_string(),
            mode: mode.into(),
            leave_data,
            linux: runner.identity().linux(),
        };
        let work = Arc::new(self.removing(name.clone(), request));
        let this = self.clone();
        // Asked once nothing else can be changing it.
        let save = async move |operation: Operation| {
            let runner = this.idle_enough(&name, now).await?;
            if !leave_data {
                this.can_delete(&runner)?;
            }
            let begin = |runner: &mut Runner| {
                runner.check_registration(registrations)?;
                // It may have begun a job since.
                runner.check_removal(now)?;
                runner.removing(mode, SystemTime::now());
                Ok(())
            };
            this.runners.start_changing(&name, begin, &operation).await
        };
        operations.start_with(work, None, requested_by, save).await
    }

    fn find(&self, name: &str) -> Result<Arc<Runner>, Problem> {
        self.runners.hub().runner(name).ok_or(Problem::NoSuchRunner)
    }

    async fn check_storage(&self, name: &RunnerName, leave_data: bool) -> Result<(), Problem> {
        let (storage, command) = (self.services.storage(), command(name));
        let checked = storage.check_removal(leave_data, &command, ITS_FILES);
        checked.await
    }

    /// The runner, if no job of it stands in the way (RUN-65), after the last that it printed.
    async fn idle_enough(&self, name: &RunnerName, now: bool) -> Result<Arc<Runner>, Problem> {
        if self.find(name.as_str())?.is_live() {
            self.services.listener().listen_to_the_end(name).await;
        }
        let runner = self.find(name.as_str())?;
        runner.check_removal(now)?;
        Ok(runner)
    }

    /// Makes sure that what is in the runner's directory can be deleted, for which it has to be known
    /// whose it is (RUN-98).
    fn can_delete(&self, runner: &Runner) -> Result<(), Problem> {
        let dir = self.services.directory(runner.name());
        // Only whether it is there. Root does not look inside.
        if runner.uid.is_some() || std::fs::symlink_metadata(&dir).is_err() {
            return Ok(());
        }
        Err(Problem::NotReady {
            why: nobody_s(&dir),
            next: "Delete that directory yourself, then run the command again.".to_owned(),
        })
    }

    fn files(&self, name: &RunnerName, leave_data: bool) -> RunnerFiles {
        let mut command = command(name);
        if leave_data {
            command += " --leave-data";
        }
        RunnerFiles {
            runners: self.runners.clone(),
            platform: self.platform.clone(),
            name: name.clone(),
            dir: self.services.directory(name),
            again: format!(
                "Put that right, then run `{command}` again. It goes on where this stopped."
            ),
        }
    }

    fn removing(&self, name: RunnerName, request: Request) -> Removing {
        Removing {
            remover: self.clone(),
            files: self.files(&name, request.leave_data),
            log: self.services.log_directory(&name),
            name,
            request,
        }
    }
}

/// The request, as it is stored with the operation. A [`Secret`] would not compile here.
#[derive(Clone, Serialize, Deserialize)]
struct Request {
    name: String,
    mode: StoredMode,
    /// An older daemon did not write it down, and always deleted them.
    #[serde(default)]
    leave_data: bool,
    /// Whether it has an account of its own, which goes with it (LNX-2).
    #[serde(default)]
    linux: bool,
}

/// What of a runner is on the storage root, as a person reads it.
const ITS_FILES: &str = "everything in its directory";

/// The command that removes a runner.
fn command(name: &RunnerName) -> String {
    format!("fartlek rm {name}")
}

/// The steps are the same for each. It says what the removal was accepted for.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum StoredMode {
    Confirmed,
    Local,
}

impl From<Mode> for StoredMode {
    fn from(mode: Mode) -> Self {
        match mode {
            Mode::Confirmed => Self::Confirmed,
            Mode::Local => Self::Local,
        }
    }
}

/// One runner being removed.
struct Removing {
    remover: Remover,
    name: RunnerName,
    request: Request,
    files: RunnerFiles,
    log: PathBuf,
}

impl Removing {
    async fn require_storage(&self) -> Result<(), Failure> {
        let there = self.remover.services.storage().check().await;
        let again = &self.files.again;
        let if_lost = if_lost(&command(&self.name), ITS_FILES);
        there.map_err(|unavailable| unavailable.failure(&format!("{again} {if_lost}")))
    }

    /// Lets the user of a Linux runner have no more registrations.
    fn forbid(&self) -> Result<(), Failure> {
        let runner = self.remover.runners.required(&self.name)?;
        let Some(uid) = runner.uid.filter(|_| self.request.linux) else {
            return Ok(());
        };
        let forgotten = self.remover.linux.forget(uid);
        forgotten.map_err(|error| {
            let why = format!("the key keeper could not be told that it goes: {error}");
            self.files.failed(why)
        })
    }

    /// The account of a Linux runner. Its name follows from the runner's, whose record may be gone.
    fn own(&self) -> Result<Own, Failure> {
        let account = own_account(&self.name);
        let account = account.map_err(|invalid| self.files.failed(invalid.why))?;
        let again = self.files.again.clone();
        let managed = &self.remover.managed;
        Ok(managed.own(&account, self.request.leave_data, again))
    }

    /// `rm.dir`: deletes the runner's directory, and its log, which is root's (RUN-64, RUN-70).
    async fn delete_files(&self) -> Result<(), Failure> {
        // Without the storage root it would look as if everything were deleted already (STO-22).
        self.require_storage().await?;
        let deleted = self.files.remove_directory().await;
        deleted.map_err(|why| self.files.failed(why))?;
        let log = self.log.clone();
        let deleted = tokio::task::spawn_blocking(move || logs::remove(&log)).await;
        let deleted = deleted.map_err(std::io::Error::other).flatten();
        deleted.map_err(|error| {
            let why = format!("its log in {:?} could not be deleted: {error}", self.log);
            self.files.failed(why)
        })
    }
}

#[tonic::async_trait]
impl Work for Removing {
    fn plan(&self) -> Plan {
        let step = |name, title: &str| StepPlan {
            name,
            title: title.to_owned(),
            needs_secret: false,
            // Nothing leads back (RUN-97).
            can_undo: false,
            settles: false,
        };
        let mut steps = vec![step(STOP, "Stop it and delete its service")];
        if !self.request.leave_data {
            steps.push(step(DIR, "Delete its files and its log"));
        }
        if self.request.linux {
            steps.push(step(USER, "Delete its user"));
        }
        steps.push(step(RECORD, "Forget it"));
        Plan {
            kind: KIND,
            // It holds only text, which always becomes JSON.
            request: serde_json::to_string(&self.request).unwrap_or_default(),
            what: format!("remove the runner {}", self.name),
            subject: subject(&self.name),
            steps,
        }
    }

    async fn run(&self, step: &str, _secret: Option<&Secret>) -> Result<(), Failure> {
        match step {
            STOP => {
                let removed = self.remover.services.remove_for_good(&self.name).await;
                removed.map_err(|failure| self.files.failed(failure.why))?;
                self.forbid()
            }
            DIR => {
                let deleted = self.delete_files().await;
                // It may have gone meanwhile. Then nobody knows what is left.
                self.require_storage().await?;
                deleted
            }
            USER => self.own()?.delete().await,
            RECORD => {
                self.remover.runners.remove(&self.name).await?;
                if self.request.linux {
                    // No runner uses it any more.
                    self.own()?.forget().await?;
                }
                Ok(())
            }
            step => Err(self.files.failed(format!("there is no step {step}"))),
        }
    }

    async fn undo(&self, _step: &str, _because: &Failure) -> Result<(), String> {
        Ok(())
    }
}

#[cfg(test)]
pub mod tests;
