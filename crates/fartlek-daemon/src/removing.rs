//! Removing a runner: stopping it, dealing with its registration, and deleting what is on this
//! machine (RUN-60 to RUN-69).
//!
//! The steps have the names they have in `specs/runners/lifecycle.tla`. What the model calls
//! `mode` is [`Mode`], its `secret` is the removal token, and its `look` is what [`Remover::check`]
//! tells the client. The client looks at GitHub, because the daemon cannot (D-007).
//!
//! Until `rm.dereg` has dealt with the registration, nothing is changed that cannot be put back:
//! the runner is only stopped. Its record still says what it was, so whatever ends the removal
//! there, also the death of the daemon, leaves a runner that is started again if it was running
//! (RUN-69). After that the record says that it is being removed, and nothing leads back. If a step
//! fails then, the next removal goes on from there, whatever it was asked with (RUN-66).

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use fartlek_core::Secret;
use fartlek_core::operation::{Failure, Operation, Plan, Reason, RequestedBy, StepPlan};
use fartlek_core::runner::{Held, Mode, Runner, RunnerName, State};
use fartlek_platform::{Environment, Output, Platform};
use serde::{Deserialize, Serialize};

use crate::logs;
use crate::operations::{Kinds, Operations, Taken, Work};
use crate::problem::Problem;
use crate::programs::CONFIGURE;
use crate::runner_files::{Ran, RunnerFiles, last_words};
use crate::runners::Runners;
use crate::running::{Services, subject};

/// It is stored, so it never changes.
const KIND: &str = "remove-runner";

const STOP: &str = "rm.stop";
const DEREG: &str = "rm.dereg";
const DEREG2: &str = "rm.dereg2";
const DIR: &str = "rm.dir";
const RECORD: &str = "rm.record";

/// How long GitHub's runner may take to take its registration back. It tries more than once by
/// itself.
const LONGEST_DEREGISTERING: Duration = Duration::from_secs(5 * 60);

/// What `config.sh remove` prints when the files are not there that say what to take back. It then
/// deletes nothing on GitHub, and succeeds all the same. This and the next are from
/// `src/Runner.Listener/Configuration/ConfigurationManager.cs` and
/// `src/Runner.Common/RunnerDotcomServer.cs` in GitHub's runner.
const NOTHING_TO_REMOVE: &str = "Cannot connect to server, because config files are missing.";

/// How the line begins that it prints when GitHub does not know the runner. It then fails.
const NOT_KNOWN: &str = "Http response code: NotFound from 'DELETE ";

/// Removes runners. Clones are the same one.
#[derive(Clone)]
pub struct Remover {
    runners: Runners,
    platform: Platform,
    services: Services,
}

/// What a client asks for.
#[derive(Debug)]
pub struct Removal {
    /// How often the runner had been registered when the client looked (RUN-68).
    pub registrations: u32,
    /// Whether it is removed although it runs a job (RUN-65).
    pub now: bool,
    /// `None` is enough for a runner whose registration was dealt with before.
    pub mode: Option<Mode>,
    /// The removal token, for [`Mode::Token`].
    pub token: Option<Secret>,
}

impl Remover {
    pub fn new(runners: Runners, platform: Platform, services: Services) -> Self {
        Self {
            runners,
            platform,
            services,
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

    /// Finds out whether a runner can be removed now, and what this machine has of its
    /// registration: the model's `ClientLook`. The runner is as it was before the files were looked
    /// at, so if it is registered again meanwhile, the removal is refused (RUN-68).
    pub async fn check(
        &self,
        operations: &Operations,
        name: &str,
        now: bool,
    ) -> Result<(Arc<Runner>, Held), Problem> {
        let runner = self.find(name)?;
        let free = operations.claims().check_free(&subject(runner.name()));
        // A drain makes room for what cannot wait.
        let makes_room = now && self.services.listener().drains().has(runner.name());
        if let (Err(Taken(holder)), false) = (free, makes_room) {
            return Err(Problem::Busy(holder));
        }
        let runner = self.idle_enough(runner.name(), now).await?;
        let files = self.files(runner.name());
        let has_files = self.can_delete(&files, &runner).await?;
        let held = if !runner.on_github {
            Held::Nothing
        } else if has_files
            && files.is_registered().await.map_err(|failure| {
                tracing::error!(runner = %runner.name(), "{}", failure.why);
                Problem::NotReady {
                    why: failure.why,
                    next: "Run the command again.".to_owned(),
                }
            })?
        {
            Held::Here
        } else {
            Held::Missing
        };
        Ok((runner, held))
    }

    /// Starts to remove a runner: the model's `ReqRemove`.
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
            token,
        } = removal;
        let runner = self.find(name)?;
        if now {
            self.services.make_room(operations, runner.name()).await;
        }
        let name = runner.name().clone();
        let request = Request {
            name: name.to_string(),
            target: runner.identity().target().to_string(),
            mode: mode.unwrap_or(Mode::Confirmed).into(),
            now,
        };
        let work = Arc::new(self.removing(name.clone(), request));
        let this = self.clone();
        // Asked once nothing else can be changing it.
        let save = async move |operation: Operation| {
            let runner = this.idle_enough(&name, now).await?;
            runner.check_registration(registrations)?;
            if mode.is_none() && *runner.state() != State::Removing {
                return Err(Problem::from(fartlek_core::Invalid {
                    field: "registration",
                    why: "it does not say what becomes of the runner's registration".to_owned(),
                    next: "Look at the runner first, and at GitHub.".to_owned(),
                }));
            }
            this.can_delete(&this.files(&name), &runner).await?;
            Ok(this.runners.store().save_operation(&operation).await?)
        };
        operations.start_with(work, token, requested_by, save).await
    }

    fn find(&self, name: &str) -> Result<Arc<Runner>, Problem> {
        self.runners.hub().runner(name).ok_or(Problem::NoSuchRunner)
    }

    /// The runner, if no job of it stands in the way (RUN-65), after the last that it printed.
    async fn idle_enough(&self, name: &RunnerName, now: bool) -> Result<Arc<Runner>, Problem> {
        if !now && self.find(name.as_str())?.is_live() {
            self.services.listener().listen(name).await;
        }
        let runner = self.find(name.as_str())?;
        runner.check_removal(now)?;
        Ok(runner)
    }

    /// Makes sure that what is in the runner's directory can be deleted, which only its account may
    /// do (RUN-64). Returns whether there is a directory.
    async fn can_delete(&self, files: &RunnerFiles, runner: &Runner) -> Result<bool, Problem> {
        // Only whether it is there. Root does not look inside.
        if std::fs::symlink_metadata(&files.dir).is_err() {
            return Ok(false);
        }
        files.user(runner).await?;
        Ok(true)
    }

    fn files(&self, name: &RunnerName) -> RunnerFiles {
        RunnerFiles {
            runners: self.runners.clone(),
            platform: self.platform.clone(),
            name: name.clone(),
            dir: self.services.directory(name),
            again: format!(
                "Put that right, then run `fartlek rm {name}` again. It goes on where this stopped."
            ),
        }
    }

    fn removing(&self, name: RunnerName, request: Request) -> Removing {
        Removing {
            remover: self.clone(),
            files: self.files(&name),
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
    /// For the words. The runner's record goes before the operation has ended.
    target: String,
    mode: StoredMode,
    now: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum StoredMode {
    Token,
    Confirmed,
    Local,
}

impl From<Mode> for StoredMode {
    fn from(mode: Mode) -> Self {
        match mode {
            Mode::Token => Self::Token,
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
    fn runner(&self) -> Result<Arc<Runner>, Failure> {
        self.remover.runners.required(&self.name)
    }

    async fn change(&self, change: impl FnOnce(&mut Runner) + Send) -> Result<(), Failure> {
        let runners = &self.remover.runners;
        runners.change_required(&self.name, change).await
    }

    /// A failure while nothing is lost yet.
    fn gave_up(&self, why: String) -> Failure {
        let name = &self.name;
        Failure {
            reason: Reason::StepFailed,
            why,
            next: format!(
                "Nothing on this machine was deleted, and the runner is left as it was. To try \
                 again, run `fartlek rm {name}`. To remove it from this machine whatever GitHub \
                 has, run `fartlek rm {name} --local`."
            ),
        }
    }

    /// `rm.stop`: makes sure that the runner has no service.
    async fn stop(&self) -> Result<(), Failure> {
        let checked = self.remover.idle_enough(&self.name, self.request.now);
        if let Err(problem) = checked.await {
            return Err(match problem {
                // It began one since the operation started.
                Problem::RunnerBusy { why, next } => Failure {
                    reason: Reason::RunnerBusy,
                    why,
                    next,
                },
                _ => self.runner().err().unwrap_or_else(|| {
                    self.gave_up("the daemon could not see what the runner does".to_owned())
                }),
            });
        }
        self.remover.services.remove(&self.name).await?;
        // It is still one that is meant to run, if it was, and does not do anything now. If the
        // removal ends before the registration is dealt with, that is what gets it started again.
        self.change(|runner| runner.died(SystemTime::now())).await
    }

    /// `rm.dereg` with a token: has GitHub's runner take its registration back. The token goes to
    /// its script, through the environment, and nowhere else (RUN-61).
    async fn deregister(&self, token: Option<&Secret>) -> Result<(), Failure> {
        let runner = self.runner()?;
        // An earlier removal got further than this.
        if *runner.state() == State::Removing {
            return Ok(());
        }
        let gave_up = |failure: Failure| self.gave_up(failure.why);
        let token = token.ok_or_else(|| self.gave_up("there is no token".to_owned()))?;
        // Without its files the script would delete nothing on GitHub, and say that it succeeded.
        if !self.files.is_registered().await.map_err(gave_up)? {
            return Err(self.registration_is_gone());
        }
        let mut inputs = Environment::new();
        // Without this it could ask, and wait for an answer.
        inputs.set("ACTIONS_RUNNER_INPUT_UNATTENDED", "true");
        inputs.set("ACTIONS_RUNNER_INPUT_TOKEN", token.expose());
        let script = self.files.dir.join(CONFIGURE);
        let args = [OsString::from("remove")];
        let ran = self
            .files
            .run_as_account(script, &args, inputs, LONGEST_DEREGISTERING);
        let target = &self.request.target;
        let output = match ran.await {
            Ran::ToItsEnd(output) => output,
            Ran::Never(failure) => return Err(gave_up(failure)),
            Ran::Perhaps(why) => {
                return Err(self.gave_up(format!(
                    "GitHub's runner was taking back its registration with {target}, and {why}"
                )));
            }
        };
        if printed(&output, NOTHING_TO_REMOVE) {
            return Err(self.registration_is_gone());
        }
        // That GitHub does not know it is as good (RUN-62).
        if output.success() || printed(&output, NOT_KNOWN) {
            return Ok(());
        }
        let said = last_words(&output, Some(token));
        let said = said.unwrap_or("it did not say why".to_owned());
        Err(self.gave_up(format!(
            "GitHub's runner could not take back its registration with {target}: {said}"
        )))
    }

    fn registration_is_gone(&self) -> Failure {
        self.gave_up(
            "the files are gone from this machine that its registration could be taken back with"
                .to_owned(),
        )
    }

    /// The registration was dealt with. From here on the removal cannot go back.
    ///
    /// The model deletes the local registration here. It goes with the directory, right after this,
    /// and nothing looks at it any more once the record says that the runner is being removed.
    async fn settle(&self) -> Result<(), Failure> {
        self.change(|runner| runner.removing(SystemTime::now()))
            .await
    }

    /// `rm.dir`: deletes the runner's directory, and its log, which is root's (RUN-64, RUN-70).
    async fn delete_files(&self) -> Result<(), Failure> {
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

/// Whether one of the lines that a program printed begins like this.
fn printed(output: &Output, start: &str) -> bool {
    let has = |printed: &[u8]| {
        let text = String::from_utf8_lossy(printed);
        text.lines()
            .any(|line| line.trim_start().starts_with(start))
    };
    has(&output.stdout) || has(&output.stderr)
}

#[tonic::async_trait]
impl Work for Removing {
    fn plan(&self) -> Plan {
        let target = &self.request.target;
        let step = |name, title: String| StepPlan {
            name,
            title,
            needs_secret: false,
            // The runner's record says what it was, and that is enough to get it started again.
            can_undo: false,
            settles: false,
        };
        let dereg = |title| StepPlan {
            settles: true,
            ..step(DEREG, title)
        };
        let mut steps = vec![step(STOP, "Stop it".to_owned())];
        match self.request.mode {
            StoredMode::Token => steps.extend([
                StepPlan {
                    needs_secret: true,
                    ..dereg(format!("Take back its registration with {target}"))
                },
                step(DEREG2, "Record that it is registered no more".to_owned()),
            ]),
            StoredMode::Confirmed => {
                steps.push(dereg("Record that it is registered no more".to_owned()));
            }
            StoredMode::Local => {
                steps.push(dereg(format!("Leave GitHub's registration with {target}")));
            }
        }
        steps.extend([
            step(DIR, "Delete its files and its log".to_owned()),
            step(RECORD, "Forget it".to_owned()),
        ]);
        Plan {
            kind: KIND,
            // It holds only text and a yes or no, which always become JSON.
            request: serde_json::to_string(&self.request).unwrap_or_default(),
            what: format!("remove the runner {}", self.name),
            subject: subject(&self.name),
            steps,
        }
    }

    async fn run(&self, step: &str, secret: Option<&Secret>) -> Result<(), Failure> {
        match step {
            STOP => self.stop().await,
            DEREG if self.request.mode == StoredMode::Token => self.deregister(secret).await,
            DEREG | DEREG2 => self.settle().await,
            DIR => self.delete_files().await,
            RECORD => self.remover.runners.remove(&self.name).await,
            step => Err(self.gave_up(format!("there is no step {step}"))),
        }
    }

    async fn undo(&self, _step: &str, _because: &Failure) -> Result<(), String> {
        Ok(())
    }

    fn after_lost_secret(&self) -> Option<String> {
        let name = &self.name;
        Some(format!(
            "No files were deleted. Run `fartlek rm {name}` again."
        ))
    }
}

#[cfg(test)]
pub mod tests;
