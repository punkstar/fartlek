//! Adding a runner: unpacking GitHub's runner, registering it with GitHub (RUN-14, RUN-20 to
//! RUN-25) and, if it is to run, starting it.
//!
//! The steps have the names they have in `specs/runners/lifecycle.tla`, and end as they do
//! there. The model's `secret` is the registration token, `dir` the runner's directory, `creds`
//! the files in it that make a local registration, and `serial` the runner's registrations.
//!
//! Root creates the runner's directory, gives it to the account, and in the end removes it once
//! it is empty. Everything inside it is done by programs that run as the account, even looking
//! whether a file is there. A job could have put anything in the place of any file.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use fartlek_core::Secret;
use fartlek_core::operation::{Failure, Operation, Plan, Reason, RequestedBy, StepPlan};
use fartlek_core::runner::{Failed, Run, Runner, RunnerName, State, registration_inputs};
use fartlek_platform::{Command, Environment, MOST_OUTPUT, Output, Platform};
use fartlek_store::RunnerAdded;
use serde::{Deserialize, Serialize};

use crate::accounts::{Unusable, usable_user};
use crate::files::own_directory;
use crate::operations::{Kinds, Operations, Work};
use crate::packages::Packages;
use crate::problem::Problem;
use crate::programs::{CONFIGURE, DELETE_ALL, FIND, LOCAL_REGISTRATION, TAR, TEST, TOUCH};
use crate::runners::Runners;
use crate::running::{Services, subject};

const KIND: &str = "add-runner";

const UNPACK: &str = "add.unpack";
const REGISTER: &str = "add.register";
const CREDS: &str = "add.creds";
const SERVICE: &str = "add.service";

/// The account's programs write this file once everything is unpacked.
const UNPACKED: &str = ".fartlek-unpacked";

/// Accounts may pass through to their own runners, and not see whose others there are.
const RUNNERS_MODE: u32 = 0o711;

/// The only directories in which the account's programs find others while they install a
/// runner. What its jobs get is another matter.
const PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";

/// How long a program may take that only looks at or marks something.
const MOMENT: Duration = Duration::from_secs(30);
/// How long unpacking and deleting may take.
const LONGEST_WRITING: Duration = Duration::from_secs(10 * 60);
/// How long GitHub's runner may take to register. It tries more than once by itself.
const LONGEST_REGISTERING: Duration = Duration::from_secs(5 * 60);

/// The most that is repeated of what a program said, in characters.
const LONGEST_QUOTE: usize = 300;

/// How `config.sh` says that GitHub has a runner with the name already. From
/// `src/Runner.Listener/Configuration/ConfigurationManager.cs` in GitHub's runner. It only
/// chooses the words of the advice.
const NAME_TAKEN: &str = "A runner exists with the same name";

/// Adds runners. Clones are the same one.
#[derive(Clone)]
pub struct Adder {
    runners: Runners,
    platform: Platform,
    packages: Packages,
    services: Services,
    /// Where the runners' directories are.
    dir: PathBuf,
}

impl Adder {
    pub fn new(
        runners: Runners,
        platform: Platform,
        packages: Packages,
        services: Services,
        storage_root: &Path,
    ) -> Self {
        Self {
            runners,
            platform,
            packages,
            services,
            dir: storage_root.join("runners"),
        }
    }

    pub fn kinds(&self) -> Kinds {
        let this = self.clone();
        let restore = move |request: &str| {
            let request: Request = serde_json::from_str(request).ok()?;
            let name = RunnerName::parse(&request.name).ok()?;
            let adding = this.adding(name, request.replace, request.start);
            Some(Arc::new(adding) as Arc<dyn Work>)
        };
        Kinds::from([(KIND, Box::new(restore) as _)])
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
        // Not to leave a runner behind that failed for a reason that was known before.
        self.user(&runner).await?;
        let start = runner.settings.run == Run::Running;
        let work = self.adding(runner.name().clone(), replace, start);
        let runners = self.runners.clone();
        let save = async move |operation: Operation| match runners
            .start_adding(runner.clone(), &operation)
            .await?
        {
            RunnerAdded::Added => Ok(()),
            RunnerAdded::NameTaken => Err(runner.name().taken().into()),
            RunnerAdded::NoSuchAccount => Err(Problem::NoSuchAccount),
        };
        operations
            .start_with(Arc::new(work), Some(token), requested_by, save)
            .await
    }

    fn adding(&self, name: RunnerName, replace: bool, start: bool) -> Adding {
        Adding {
            adder: self.clone(),
            dir: self.dir.join(name.as_str()),
            name,
            replace,
            start,
        }
    }

    async fn user(&self, runner: &Runner) -> Result<fartlek_platform::User, Unusable> {
        let account = runner.identity().account();
        usable_user(&*self.platform.accounts, self.runners.hub(), account).await
    }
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
    replace: bool,
    start: bool,
    dir: PathBuf,
}

/// What became of a program that was to run as the account.
enum Ran {
    ToItsEnd(Output),
    /// It did nothing.
    Never(Failure),
    /// Nobody knows what it did. Completes "because …".
    Perhaps(String),
}

impl Adding {
    fn runner(&self) -> Result<Arc<Runner>, Failure> {
        let runner = self.adder.runners.hub().runner(self.name.as_str());
        runner.ok_or_else(|| Failure {
            reason: Reason::Internal,
            why: "the runner's record is gone".to_owned(),
            next: "Add it again with `fartlek add`.".to_owned(),
        })
    }

    async fn change(&self, change: impl Fn(&mut Runner) + Send) -> Result<(), Failure> {
        let mut runner = (*self.runner()?).clone();
        change(&mut runner);
        self.adder.runners.save(runner).await.map_err(|error| {
            tracing::error!(runner = %self.name, "{error}");
            Failure {
                reason: Reason::Internal,
                why: "the daemon could not use its database".to_owned(),
                next: "The daemon's log says what went wrong.".to_owned(),
            }
        })
    }

    /// Runs a program in the runner's directory as the runner's account, and never as root.
    async fn run_as_account(
        &self,
        program: impl Into<PathBuf> + Send,
        args: &[OsString],
        inputs: Environment,
        longest: Duration,
    ) -> Ran {
        let user = match self.runner() {
            Err(failure) => return Ran::Never(failure),
            Ok(runner) => self.adder.user(&runner).await,
        };
        let user = match user {
            Err(unusable) => return Ran::Never(self.unusable(unusable)),
            Ok(user) => user,
        };
        let mut env = inputs;
        env.set("HOME", user.home.to_string_lossy());
        env.set("USER", &user.name);
        env.set("LOGNAME", &user.name);
        env.set("PATH", PATH);
        let command = Command {
            user: user.name,
            program: program.into(),
            args: args.to_vec(),
            env,
            working_dir: self.dir.clone(),
        };
        let running = self.adder.platform.exec.run(command);
        match tokio::time::timeout(longest, running).await {
            Ok(Ok(output)) => Ran::ToItsEnd(output),
            Ok(Err(error @ fartlek_platform::Error::Failed { .. })) => {
                tracing::error!(runner = %self.name, "{error}");
                Ran::Perhaps("the operating system did not say how it ended".to_owned())
            }
            Ok(Err(error)) => {
                let why = error.to_string().trim_end_matches('.').to_owned();
                Ran::Never(self.failed(format!("the daemon could not run it: {why}")))
            }
            Err(_) => Ran::Perhaps(format!(
                "it was not done after {} minutes",
                longest.as_secs().div_ceil(60)
            )),
        }
    }

    /// Runs one of the system's programs, all of which can be run again whatever became of them.
    /// `what` completes "because … failed".
    async fn run_tool(
        &self,
        what: &str,
        program: &str,
        args: &[OsString],
        longest: Duration,
    ) -> Result<Output, Failure> {
        let ran = self.run_as_account(program, args, Environment::new(), longest);
        match ran.await {
            Ran::ToItsEnd(output) => Ok(output),
            Ran::Never(failure) => Err(failure),
            Ran::Perhaps(why) => Err(self.failed(format!("{what} failed: {why}"))),
        }
    }

    async fn must(
        &self,
        what: &str,
        program: &str,
        args: &[OsString],
        longest: Duration,
    ) -> Result<(), Failure> {
        let output = self.run_tool(what, program, args, longest).await?;
        if output.success() {
            return Ok(());
        }
        let said = last_words(&output, None).unwrap_or("it did not say why".to_owned());
        Err(self.failed(format!("{what} failed: {said}")))
    }

    /// Whether a file is in the runner's directory, as the account sees it.
    async fn has(&self, file: &str) -> Result<bool, Failure> {
        let what = format!("looking for {file}");
        let args = ["-f".into(), file.into()];
        match self.run_tool(&what, TEST, &args, MOMENT).await?.code {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => Err(self.failed(format!("{what} failed"))),
        }
    }

    /// `add.unpack`: makes sure that the runner's directory is there and has everything in it.
    async fn unpack(&self) -> Result<(), Failure> {
        let runner = self.runner()?;
        let user = self.adder.user(&runner).await;
        let user = user.map_err(|unusable| self.unusable(unusable))?;
        // The package is not deleted for as long as this exists.
        let package = self.adder.packages.get(None).await.map_err(|error| {
            let next = error.next_step();
            Failure {
                next: format!("{next} {}", self.repair()),
                ..error.into()
            }
        })?;
        // The storage root has to be there by now, because the package is in it.
        own_directory(&self.adder.dir, RUNNERS_MODE).map_err(|error| {
            tracing::error!(runner = %self.name, "{error}");
            self.failed(format!("{:?} cannot be used", self.adder.dir))
        })?;
        let directories = &self.adder.platform.directories;
        let given = directories.give(&self.dir, &user.name).await;
        given.map_err(|error| {
            tracing::error!(runner = %self.name, "{error}");
            self.failed(format!("its directory {:?} cannot be used", self.dir))
        })?;
        // A runner that was unpacked may have updated itself since, so it is not done again.
        if self.has(UNPACKED).await? {
            return Ok(());
        }
        let args = ["-xzf".into(), package.path().into()];
        self.must("unpacking GitHub's runner", TAR, &args, LONGEST_WRITING)
            .await?;
        let what = "marking GitHub's runner as unpacked";
        self.must(what, TOUCH, &[UNPACKED.into()], MOMENT).await
    }

    /// `add.register`: has GitHub's runner register itself. The token goes to its script, through
    /// the environment, and nowhere else (RUN-21).
    async fn register(&self, token: Option<&Secret>) -> Result<(), Failure> {
        let token = token.ok_or_else(|| self.failed("there is no token".to_owned()))?;
        // Only this step puts the runner in this state. So a registration that is there now was
        // made by this step, the last time it ran.
        if *self.runner()?.state() == State::Registering && self.is_registered().await? {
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
        let script = self.dir.join(CONFIGURE);
        let ran = self.run_as_account(script, &[], inputs, LONGEST_REGISTERING);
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
            output.code.is_some() && matches!(self.has_any_registration().await, Ok(false));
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
                    "To take its name over, run `fartlek repair {name}`. To leave it alone, run \
                     `fartlek rm {name}` and add this runner with another name."
                ),
                ..self.failed(String::new())
            });
        }
        Err(self.failed(format!(
            "GitHub's runner could not register with {target}: {said}"
        )))
    }

    /// `add.creds`: makes sure that the registration is on this machine. The script has written
    /// it, or there is none.
    async fn finish(&self) -> Result<(), Failure> {
        match self.is_registered().await {
            Ok(true) => {}
            Ok(false) => {
                let why = "GitHub's runner said that it was registered, and did not write down its \
                           registration";
                return Err(self.unknown(why.to_owned()));
            }
            Err(failure) => return Err(self.unknown(failure.why)),
        }
        // One that is to run is not done yet.
        if self.start {
            return Ok(());
        }
        self.change(|runner| runner.stopped(SystemTime::now()))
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

    /// Whether the whole local registration is there.
    async fn is_registered(&self) -> Result<bool, Failure> {
        for file in LOCAL_REGISTRATION {
            if !self.has(file).await? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    async fn has_any_registration(&self) -> Result<bool, Failure> {
        for file in LOCAL_REGISTRATION {
            if self.has(file).await? {
                return Ok(true);
            }
        }
        Ok(false)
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

    /// Removes the directory and all that is in it, if it is there. The account deletes what is
    /// in it, and root only the empty directory.
    async fn remove_directory(&self) -> Result<(), String> {
        let directories = &self.adder.platform.directories;
        let remove = async || {
            let removed = directories.remove_empty(&self.dir).await;
            removed.map_err(|error| error.to_string().trim_end_matches('.').to_owned())
        };
        if remove().await? {
            return Ok(());
        }
        let args = DELETE_ALL.map(OsString::from);
        let what = "deleting what was unpacked";
        let deleted = self.must(what, FIND, &args, LONGEST_WRITING).await;
        deleted.map_err(|failure| failure.why)?;
        match remove().await? {
            true => Ok(()),
            false => Err(format!("something is still in {:?}", self.dir)),
        }
    }

    fn repair(&self) -> String {
        format!("To try again, run `fartlek repair {}`.", self.name)
    }

    fn failed(&self, why: String) -> Failure {
        Failure {
            reason: Reason::StepFailed,
            why,
            next: self.repair(),
        }
    }

    fn unknown(&self, why: String) -> Failure {
        Failure {
            reason: Reason::OutcomeUnknown,
            next: self.after_interruption(),
            why,
        }
    }

    /// What helps when GitHub may or may not have registered the runner (RUN-25).
    fn after_interruption(&self) -> String {
        let name = &self.name;
        format!(
            "GitHub may have registered it. To register it again under the same name, run \
             `fartlek repair {name}`. To remove it, run `fartlek rm {name}`."
        )
    }

    fn unusable(&self, unusable: Unusable) -> Failure {
        unusable.failure(&self.name, &self.repair())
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
        let mut steps = vec![
            step(UNPACK, "Download and unpack GitHub's runner", true),
            step(REGISTER, "Register it with GitHub", true),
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
            kind: KIND,
            // It holds only a text and a yes or no, which always become JSON.
            request: serde_json::to_string(&request).unwrap_or_default(),
            what: format!("add the runner {}", self.name),
            subject: subject(&self.name),
            steps,
        }
    }

    async fn run(&self, step: &str, secret: Option<&Secret>) -> Result<(), Failure> {
        match step {
            UNPACK => self.unpack().await,
            REGISTER => self.register(secret).await,
            CREDS => self.finish().await,
            SERVICE => self.serve().await,
            step => Err(self.failed(format!("there is no step {step}"))),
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
            // The directory may hold the only thing that can take the registration back, so it
            // stays (RUN-25).
            (
                UNPACK,
                State::Failed {
                    reason: Failed::RegistrationInterrupted,
                    ..
                },
            ) => Ok(()),
            (UNPACK, State::Failed { .. }) => self.remove_directory().await,
            (UNPACK, _) => {
                let why = match because.reason {
                    Reason::SecretLost => "the daemon stopped while it was being installed",
                    _ => &because.why,
                };
                self.fail(Failed::InstallationFailed, why).await;
                self.remove_directory().await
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

/// The last thing a program said, fit to be put in a sentence. What a program prints is up to
/// whoever wrote it, so this keeps no control characters and not much text. The secret that the
/// program was given is taken out first, while it is still in one piece.
fn last_words(output: &Output, secret: Option<&Secret>) -> Option<String> {
    [&output.stderr, &output.stdout]
        .into_iter()
        .find_map(|printed| {
            let text = String::from_utf8_lossy(printed);
            let text = match secret {
                Some(secret) => secret.remove_from(&text),
                None => text.into_owned(),
            };
            // Only the end was kept, and it may begin in the middle of the secret.
            let whole = match printed.len() < MOST_OUTPUT {
                true => &*text,
                false => text.split_once('\n')?.1,
            };
            let line = whole
                .lines()
                .map(str::trim)
                .rfind(|line| !line.is_empty())?;
            let line = line.replace(char::is_control, "");
            let quote: String = line.chars().take(LONGEST_QUOTE).collect();
            Some(quote.trim_end_matches('.').to_owned())
        })
}

#[cfg(test)]
pub mod tests;
