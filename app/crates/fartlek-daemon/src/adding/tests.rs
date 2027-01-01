use std::ffi::OsStr;
use std::fs;
use std::path::PathBuf;

use fartlek_api::daemon::v1 as api;
use fartlek_core::Target;
use fartlek_core::account::{Account, AccountKind, AccountName, UserName};
use fartlek_core::operation::{OperationState, StepState, Subject};
use fartlek_core::runner::{Identity, Settings};
use fartlek_github::Releases;
use fartlek_github::fake::{self as github, FakeGitHub, Fault};
use fartlek_platform::fake::{FakePlatform, When};
use fartlek_platform::{Output, RunAs, ServiceName, ServiceState, ServiceStatus, User};
use fartlek_store::{RunnerAdded, Store};
use tempfile::TempDir;
use tokio::net::UnixListener;

use super::*;
use crate::adding_linux::LinuxAdder;
use crate::hub::{Change, Hub};
use crate::images::Images;
use crate::keeper;
use crate::linux::Linux;
use crate::managed::ManagedAccounts;
use crate::removing::Remover;
use crate::runners::new_mark;
use crate::{pretend_runner, running};

/// A pretend machine with the account `ci`, and a pretend GitHub. Both outlive a daemon. Its
/// services exist only in memory.
pub struct Machine {
    pub fake: FakePlatform,
    pub github: FakeGitHub,
    pub dir: TempDir,
    /// Whether the runners that are added are to run.
    pub run: Run,
}

/// The part of a daemon that adds and runs runners.
pub struct Daemon {
    pub adder: Adder,
    pub linux_adder: LinuxAdder,
    pub remover: Remover,
    pub services: Services,
    pub managed: ManagedAccounts,
    pub operations: Operations,
    pub storage: Storage,
}

/// Its runners are not to run.
pub async fn machine() -> Machine {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakePlatform::new(dir.path()).unwrap();
    fake.add_user("ci");
    let github = FakeGitHub::default();
    pretend_runner::install(&fake, &github, Path::new("/pretend/fartlek"));
    let listener = UnixListener::bind(dir.path().join("github.sock")).unwrap();
    tokio::spawn(github.clone().serve(listener));
    let store = Store::open(dir.path()).await.unwrap();
    let ci = Account {
        name: AccountName::parse("ci").unwrap(),
        kind: AccountKind::Existing,
        user: UserName::parse("ci").unwrap(),
        path: None,
    };
    store.add_account(&ci, false).await.unwrap();
    Machine {
        fake,
        github,
        dir,
        run: Run::Stopped,
    }
}

pub fn app() -> Target {
    Target::parse("pretend-person/app").unwrap()
}

pub fn nick() -> RequestedBy {
    RequestedBy {
        uid: 501,
        name: "nick".to_owned(),
    }
}

fn runner(run: Run) -> Runner {
    runner_called("web", run)
}

fn runner_called(name: &str, run: Run) -> Runner {
    let identity = Identity::new(
        RunnerName::parse(name).unwrap(),
        app(),
        AccountName::parse("ci").unwrap(),
        None,
        None,
    );
    let settings = Settings::new(["xcode"], [("A", "1")], run).unwrap();
    let now = SystemTime::now();
    let mark = new_mark().unwrap();
    Runner::new(identity.unwrap(), mark, settings, State::Installing, now, 0)
}

impl Machine {
    /// Starts a daemon, which goes on with what the last one left.
    pub async fn daemon(&self) -> Daemon {
        let program = PathBuf::from("/pretend/fartlek");
        self.daemon_on(self.fake.platform(), program).await
    }

    /// Starts one that has other parts of the seam, and whose services run this program.
    pub async fn daemon_on(&self, platform: Platform, program: PathBuf) -> Daemon {
        let store = Store::open(self.dir.path()).await.unwrap();
        let (accounts, runners) = (store.accounts().await, store.runners().await);
        let hub = Hub::new(accounts.unwrap(), runners.unwrap());
        let root = self.dir.path().join("data");
        let releases = || Releases::fake(&self.dir.path().join("github.sock")).unwrap();
        let kind = platform.hardware.kind().unwrap();
        let storage = Storage::open(&store, &platform.volumes, &root).await;
        let storage = storage.unwrap();
        storage.announce_to(&hub);
        let packages = Packages::new(releases(), kind, storage.clone());
        let runners = Runners::new(store.clone(), hub.clone());
        let managed = ManagedAccounts::new(
            store.clone(),
            hub.clone(),
            platform.clone(),
            storage.clone(),
        );
        // As on a real machine. What `linux/tests.rs` puts there makes Linux runners possible.
        let keeper = keeper::Place::new(self.dir.path());
        let linux = Linux::new(
            platform.clone(),
            hub.clone(),
            storage.clone(),
            Some((keeper, Images::new(releases(), storage.clone()))),
            self.dir.path().join("services"),
        );
        let services = Services::new(
            runners.clone(),
            platform.clone(),
            kind,
            storage.clone(),
            linux.clone(),
            program,
            self.dir.path().join("services"),
        );
        let remover = Remover::new(
            runners.clone(),
            platform.clone(),
            services.clone(),
            managed.clone(),
            linux.clone(),
        );
        let linux_adder = LinuxAdder {
            runners: runners.clone(),
            platform: platform.clone(),
            packages: packages.clone(),
            services: services.clone(),
            storage: storage.clone(),
            managed: managed.clone(),
            linux: linux.clone(),
        };
        let adder = Adder::new(
            runners,
            platform,
            packages,
            services.clone(),
            storage.clone(),
        );
        let mut kinds = adder.kinds();
        kinds.extend(linux_adder.kinds());
        kinds.extend(remover.kinds());
        kinds.extend(services.kinds());
        kinds.extend(managed.kinds());
        let operations = Operations::resume(store, hub, &kinds).await;
        Daemon {
            adder,
            linux_adder,
            remover,
            services,
            managed,
            operations: operations.unwrap(),
            storage,
        }
    }

    fn token(&self) -> String {
        self.github.make_registration_token(&app())
    }

    pub fn runner_dir(&self) -> PathBuf {
        self.dir.path().join("data/runners/web")
    }

    /// The id of the user that its runner runs as.
    pub fn uid(&self) -> u32 {
        let mut users = self.fake.users().into_iter();
        users.find(|user| user.name == "ci").unwrap().uid
    }

    pub fn is_on_github(&self) -> bool {
        !self.github.runner_names(&app()).is_empty()
    }

    /// Whether the runner's service has a process.
    pub async fn runs(&self) -> bool {
        let status = self.fake.platform().supervisor.inspect(&web()).await;
        let running = |status: ServiceStatus| status.state == ServiceState::Running;
        status.unwrap().is_some_and(running)
    }

    /// How often a program was run.
    pub fn times(&self, program: &str) -> usize {
        let ran = self.fake.ran();
        let name = OsStr::new(program);
        ran.iter()
            .filter(|ran| {
                ran.program == Path::new(program) || ran.program.file_name() == Some(name)
            })
            .count()
    }

    /// What has to hold once nothing is being done to the runner any more, whatever went wrong
    /// before. Returns the runner.
    async fn check_rest(&self, daemon: &Daemon, how: &str) -> Runner {
        let runner = daemon.runner();
        // The model's `services`: there is one if and only if the runner runs.
        let runs = *runner.state() == State::Starting;
        assert_eq!(self.runs().await, runs, "{how}: {runner:?}");
        assert_eq!(self.fake.service(&web()).is_some(), runs, "{how}");
        let kept = match runner.state() {
            State::Stopped | State::Starting => {
                assert!(self.is_on_github(), "{how}");
                true
            }
            State::Failed { reason, .. } => *reason == Failed::RegistrationInterrupted,
            state => panic!("{how}: it is stuck in {state:?}"),
        };
        // RUN-23: nothing is left of one that was refused. RUN-27: all is left of one that may
        // be registered.
        assert_eq!(self.runner_dir().exists(), kept, "{how}: {runner:?}");
        // The model's `NoSilentOrphan`: a runner that says nothing about GitHub is not there.
        assert!(kept || !self.is_on_github(), "{how}: {runner:?}");
        // RUN-68: GitHub never has a registration that was not counted.
        let counted = runner.registrations;
        assert!(
            counted == 1 || counted == 0 && !self.is_on_github(),
            "{how}"
        );
        // Something else can be done to it now.
        let free = daemon.operations.claims().take(&subject(), None);
        assert!(free.is_ok(), "{how}");
        runner
    }
}

pub fn web() -> ServiceName {
    "web".parse().unwrap()
}

fn subject() -> Subject {
    running::subject(&RunnerName::parse("web").unwrap())
}

impl Daemon {
    async fn add(&self, token: &str, replace: bool) -> Result<u64, Problem> {
        self.add_as(Run::Stopped, token, replace).await
    }

    async fn add_as(&self, run: Run, token: &str, replace: bool) -> Result<u64, Problem> {
        let token = Secret::new(token.to_owned()).unwrap();
        self.adder
            .start(&self.operations, runner(run), replace, token, nick())
            .await
    }

    /// Begins to add the runner that every test has.
    pub async fn add_web(&self, machine: &Machine) -> Result<u64, Problem> {
        self.add_as(machine.run, &machine.token(), false).await
    }

    /// Begins to add one more.
    pub async fn add_another(&self, machine: &Machine) -> Result<u64, Problem> {
        let runner = runner_called("another", Run::Running);
        let token = Secret::new(machine.token()).unwrap();
        self.adder
            .start(&self.operations, runner, false, token, nick())
            .await
    }

    pub async fn add_and_wait(&self, machine: &Machine, replace: bool) -> Operation {
        let id = self.add_as(machine.run, &machine.token(), replace).await;
        let id = id.unwrap();
        self.end(id).await
    }

    /// Adds the runner that every test has, with a desktop.
    pub async fn add_with_desktop(&self, machine: &Machine) -> Operation {
        let mut web = runner(machine.run);
        let identity = web.identity().clone().with_gui(true);
        web = Runner::new(
            identity,
            web.mark().clone(),
            web.settings,
            State::Installing,
            SystemTime::now(),
            0,
        );
        let token = Secret::new(machine.token()).unwrap();
        let started = self
            .adder
            .start(&self.operations, web, false, token, nick());
        self.end(started.await.unwrap()).await
    }

    pub async fn end(&self, id: u64) -> Operation {
        let mut subscription = self.operations.hub().subscribe();
        let now = subscription.operations.iter().find(|now| now.id == id);
        let mut now = now.unwrap().clone();
        while !now.state.is_finished() {
            match subscription.changes.recv().await.unwrap() {
                Change::Operation(changed) if changed.id == id => now = changed,
                _ => {}
            }
        }
        Operation::clone(&now)
    }

    pub fn runner(&self) -> Runner {
        let runner = self.operations.hub().runner("web");
        (*runner.expect("a runner")).clone()
    }

    pub fn failed(&self) -> (Failed, String) {
        match self.runner().state() {
            State::Failed { reason, why } => (*reason, why.clone()),
            state => panic!("it is {state:?}"),
        }
    }

    /// Ends it wherever it is. Nothing of it goes on.
    pub async fn die(self) {
        self.operations.stop().await;
    }

    fn work(&self) -> Adding {
        self.adder
            .adding(RunnerName::parse("web").unwrap(), How::Add, false, false)
    }
}

#[tokio::test]
async fn run_14_run_20_run_21_run_98_a_runner_is_unpacked_and_registered_as_its_account() {
    let machine = machine().await;
    let daemon = machine.daemon().await;
    let mut changes = daemon.operations.hub().subscribe().changes;

    let ended = daemon.add_and_wait(&machine, false).await;

    assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
    let steps: Vec<_> = ended.steps.iter().map(|step| &*step.name).collect();
    assert_eq!(steps, ["add.unpack", "add.register", "add.creds"]);
    let mut states = vec![];
    while let Ok(change) = changes.try_recv() {
        if let Change::Runner(runner) = change {
            states.push(runner.state().name());
        }
    }
    // It is announced once more when it is known whose its directory will be.
    states.dedup();
    assert_eq!(states, ["installing", "registering", "stopped"]);
    assert_eq!(
        machine.check_rest(&daemon, "it worked").await.registrations,
        1
    );
    let stored = daemon.adder.runners.store().runners().await.unwrap();
    assert_eq!(stored, [daemon.runner()]);

    let dir = machine.runner_dir();
    // Its record says whose directory that is, also when the user is gone (RUN-98).
    let ci = machine.uid();
    assert_eq!(machine.fake.owner(&dir), Some(ci));
    assert_eq!(daemon.runner().uid, Some(ci));
    for file in [CONFIGURE, ".runner", ".credentials"] {
        assert!(dir.join(file).exists(), "{file}");
    }
    assert_eq!(machine.github.runner_names(&app()), ["web"]);
    let ran = machine.fake.ran();
    for ran in &ran {
        assert_eq!(ran.user, RunAs::User("ci".to_owned()));
        assert_eq!(ran.working_dir, dir);
        // Nothing of the daemon's own environment gets there.
        let mut known = ["HOME", "LOGNAME", "PATH", "USER"].to_vec();
        if ran.program.ends_with(CONFIGURE) {
            known.extend(["LABELS", "NAME", "TOKEN", "UNATTENDED", "URL", "WORK"]);
            assert!(ran.args.is_empty(), "{ran:?}");
        }
        let names = ran.env.iter().map(|name| {
            let input = name.strip_prefix("ACTIONS_RUNNER_INPUT_");
            input.unwrap_or(name)
        });
        let mut names: Vec<_> = names.collect();
        names.sort_unstable();
        known.sort_unstable();
        assert_eq!(names, known);
    }
    assert_eq!(machine.times(CONFIGURE), 1);
}

/// Each step is run again, as after a daemon that died without recording that it was done.
#[tokio::test]
async fn run_44_a_step_that_took_effect_does_nothing_the_second_time() {
    let machine = machine().await;
    let daemon = machine.daemon().await;
    let store = daemon.adder.runners.clone();
    assert_eq!(
        store.record(runner(Run::Stopped)).await,
        Ok(RunnerAdded::Added)
    );
    let token = Secret::new(machine.token()).unwrap();
    let work = daemon.work();
    for step in [UNPACK, REGISTER, CREDS] {
        let mut after = vec![];
        for _ in 0..2 {
            work.run(step, Some(&token)).await.unwrap();
            after.push((daemon.runner(), files_in(&machine.runner_dir())));
        }
        assert_eq!(after[0], after[1], "{step}");
    }
    assert_eq!((machine.times(TAR), machine.times(CONFIGURE)), (1, 1));
    assert_eq!(machine.check_rest(&daemon, "twice").await.registrations, 1);
    // An undoing can be run again too.
    let refused = work.files.failed("GitHub said no".to_owned());
    work.change(|runner| runner.enter(State::Registering, SystemTime::now()))
        .await
        .unwrap();
    for step in [REGISTER, REGISTER, UNPACK, UNPACK] {
        work.undo(step, &refused).await.unwrap();
    }
    assert_eq!(daemon.failed().0, Failed::RegistrationRefused);
    assert!(!machine.runner_dir().exists());
}

pub fn files_in(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut found = vec![];
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files_in(&path));
        } else if path.is_file() {
            found.push((path.clone(), fs::read(&path).unwrap()));
        }
    }
    found.sort();
    found
}

/// Both ways to add a runner, with a call failing before and after it took effect.
fn every_way() -> impl Iterator<Item = (Run, When)> {
    let runs = [Run::Stopped, Run::Running].into_iter();
    runs.flat_map(|run| [(run, When::Before), (run, When::After)])
}

/// Where a runner ends that was added without anything going wrong.
fn goal(run: Run) -> State {
    match run {
        Run::Running => State::Starting,
        Run::Stopped => State::Stopped,
    }
}

/// Fails every call that adding a runner makes of the operating system, one at a time, before
/// and after the call took effect.
#[tokio::test]
async fn run_23_run_27_run_44_whichever_call_fails_the_runner_ends_where_it_can_be_left() {
    for (run, when) in every_way() {
        let mut ends = vec![];
        for calls in 0.. {
            let how = format!("{run:?}, {when:?} call {calls}");
            let machine = Machine {
                run,
                ..machine().await
            };
            let daemon = machine.daemon().await;
            machine.fake.fail_after_calls(calls, when);
            let id = match daemon.add_as(run, &machine.token(), false).await {
                Ok(id) => id,
                Err(problem) => {
                    assert!(matches!(problem, Problem::Platform(_)), "{problem:?}");
                    // It was refused at once, so there is no record of it.
                    assert_eq!(daemon.operations.hub().runners(), [], "{how}");
                    continue;
                }
            };
            let ended = daemon.end(id).await;
            let worked = ended.state == OperationState::Succeeded;
            assert_eq!(worked, machine.fake.forget_countdown(), "{how}: {ended:?}");
            let runner = machine.check_rest(&daemon, &how).await;
            assert_eq!(worked, *runner.state() == goal(run), "{how}");
            if worked {
                break;
            }
            if *runner.state() == State::Stopped {
                // It is registered, and only its service could not be started. Nothing that was
                // done before is undone.
                assert_eq!(runner.settings.run, Run::Stopped, "{how}");
                let states: Vec<_> = ended.steps.iter().map(|step| step.state).collect();
                let done = StepState::Done;
                assert_eq!(states, [done, done, done, StepState::Undone], "{how}");
                let next = ended.failure.unwrap().next;
                assert!(next.contains("`fartlek start web`"), "{next}");
            }
            ends.push(runner.state().reason());
        }
        let mut expected = vec![
            Some(Failed::InstallationFailed.name()),
            Some(Failed::RegistrationInterrupted.name()),
        ];
        if run == Run::Running {
            expected.push(None);
        }
        for end in expected {
            assert!(ends.contains(&end), "{run:?}, {when:?}: {ends:?}");
        }
    }
}

/// Kills the daemon at every call that adding a runner makes, before and after the call took
/// effect. These are the model's `Crash` and `Restart`.
#[tokio::test]
async fn run_27_dmn_42_dmn_43_wherever_the_daemon_dies_the_next_one_settles_it() {
    for (run, when) in every_way() {
        let mut on_github = vec![];
        let mut went_on = 0;
        // The first two are made before anything is recorded.
        for calls in 2.. {
            let how = format!("{run:?}, {when:?} call {calls}");
            let machine = machine().await;
            let daemon = machine.daemon().await;
            let reached = machine.fake.hang_after_calls(calls, when);
            let added = daemon.add_as(run, &machine.token(), false).await;
            let id = added.unwrap();
            tokio::select! {
                _ = reached => {}
                ended = daemon.end(id) => {
                    assert_eq!(ended.state, OperationState::Succeeded);
                    break;
                }
            }
            let was = daemon.runner().state().clone();
            daemon.die().await;

            let daemon = machine.daemon().await;
            let ended = daemon.end(id).await;

            let runner = machine.check_rest(&daemon, &how).await;
            if ended.state == OperationState::Succeeded {
                // The token was not needed any more, so it went on.
                assert_eq!(ended.steps[2].state, StepState::Done, "{how}");
                assert_eq!(*runner.state(), State::Starting, "{how}");
                went_on += 1;
                continue;
            }
            let failure = ended.failure.unwrap();
            assert_eq!(failure.reason, Reason::SecretLost, "{how}");
            assert!(failure.next.contains("`fartlek repair web`"), "{failure:?}");
            let interrupted = match ended.steps[1].state {
                StepState::Pending => Failed::InstallationFailed,
                _ => Failed::RegistrationInterrupted,
            };
            assert_eq!(daemon.failed().0, interrupted, "{how}");
            assert_eq!(
                was == State::Registering,
                runner.registrations == 1,
                "{how}"
            );
            on_github.push(machine.is_on_github());
        }
        // Both can be, and the daemon cannot tell which.
        assert!(on_github.contains(&true) && on_github.contains(&false));
        // Looking at the service, making it and starting it are calls of their own.
        assert!(run == Run::Stopped || went_on >= 3, "only {went_on}");
    }
}

/// The same while what a refused registration left is being removed.
#[tokio::test]
async fn run_23_dmn_42_a_daemon_that_dies_while_cleaning_up_is_followed_by_one_that_goes_on() {
    for when in [When::Before, When::After] {
        let mut refused = 0;
        for calls in 2.. {
            let how = format!("{when:?} call {calls}");
            let machine = machine().await;
            let daemon = machine.daemon().await;
            machine
                .github
                .fault_next(github::Call::RegisterRunner, Fault::Hide);
            let reached = machine.fake.hang_after_calls(calls, when);
            let id = daemon.add(&machine.token(), false).await.unwrap();
            tokio::select! {
                _ = reached => {}
                _ = daemon.end(id) => break,
            }
            daemon.die().await;
            let daemon = machine.daemon().await;
            daemon.end(id).await;
            machine.check_rest(&daemon, &how).await;
            refused += usize::from(daemon.failed().0 == Failed::RegistrationRefused);
        }
        assert!(refused >= 3, "{when:?}: only {refused}");
    }
}

#[tokio::test]
async fn run_23_a_refused_registration_leaves_nothing_and_says_what_github_said() {
    let machine = machine().await;
    let daemon = machine.daemon().await;
    machine
        .github
        .fault_next(github::Call::RegisterRunner, Fault::Hide);
    let ended = daemon.add_and_wait(&machine, false).await;
    assert_eq!(ended.failed_step.as_deref(), Some(REGISTER));
    let (reason, why) = daemon.failed();
    assert_eq!(reason, Failed::RegistrationRefused);
    assert_eq!(why, ended.failure.unwrap().why);
    assert_eq!(
        why,
        "GitHub's runner could not register with pretend-person/app: Response status code does \
         not indicate success: 404"
    );
    machine.check_rest(&daemon, "refused").await;
}

#[tokio::test]
async fn run_22_a_name_that_github_has_is_taken_over_only_if_that_was_asked_for() {
    for replace in [false, true] {
        let machine = machine().await;
        let theirs = machine.github.add_runner(&app(), "web", &[]);
        assert!(theirs.is_some());
        let daemon = machine.daemon().await;
        let ended = daemon.add_and_wait(&machine, replace).await;
        assert_eq!(machine.github.runner_names(&app()), ["web"], "still one");
        if replace {
            assert_eq!(ended.state, OperationState::Succeeded);
            continue;
        }
        let (reason, why) = daemon.failed();
        assert_eq!(reason, Failed::RegistrationRefused);
        let expected = "GitHub already has a runner called `web` for pretend-person/app";
        assert_eq!(why, expected);
        assert!(!machine.runner_dir().exists());
    }
}

/// GitHub's runner can fail after GitHub has registered it, for example because the machine's
/// clock is wrong. Its credentials are there then.
#[tokio::test]
async fn run_23_run_27_a_script_that_fails_too_late_is_not_taken_for_a_refusal() {
    let machine = machine().await;
    let github = machine.github.clone();
    machine.fake.add_script(CONFIGURE, move |_, command| {
        let github = github.clone();
        async move {
            github.add_runner(&app(), "web", &[]);
            fs::write(command.working_dir.join(".credentials"), "").unwrap();
            Output {
                code: Some(1),
                stdout: vec![],
                stderr: b"The clock is wrong.\n".to_vec(),
            }
        }
    });
    let daemon = machine.daemon().await;
    let ended = daemon.add_and_wait(&machine, false).await;
    assert_eq!(ended.failure.unwrap().reason, Reason::OutcomeUnknown);
    let (reason, why) = daemon.failed();
    assert_eq!(reason, Failed::RegistrationInterrupted);
    assert!(why.ends_with("registering: The clock is wrong"), "{why}");
    machine.check_rest(&daemon, "too late").await;
}

/// One that says it is done and is not.
#[tokio::test]
async fn run_27_a_registration_that_is_not_on_this_machine_is_no_success() {
    let machine = machine().await;
    machine.fake.add_script(CONFIGURE, |_, _| async {
        Output {
            code: Some(0),
            stdout: vec![],
            stderr: vec![],
        }
    });
    let daemon = machine.daemon().await;
    let ended = daemon.add_and_wait(&machine, false).await;
    assert_eq!(ended.failed_step.as_deref(), Some(CREDS));
    assert_eq!(daemon.failed().0, Failed::RegistrationInterrupted);
    machine.check_rest(&daemon, "nothing written").await;
}

/// What a user may do can change at any time after it became an account.
#[tokio::test]
async fn run_14_acc_10_acc_12_nothing_runs_as_a_user_who_got_too_many_rights() {
    let rights: [fn(&mut User); 2] = [|user| user.uid = 0, |user| user.in_control_group = true];
    for change in rights {
        let changed = move |fake: &FakePlatform| {
            let mut users = fake.users().into_iter();
            let mut ci = users.find(|user| user.name == "ci").unwrap();
            change(&mut ci);
            fake.put_user(ci);
        };
        let before = machine().await;
        changed(&before.fake);
        let daemon = before.daemon().await;
        let refused = daemon.add(&before.token(), false).await;
        assert!(matches!(refused, Err(Problem::Refused(_))), "{refused:?}");
        assert_eq!(daemon.operations.hub().runners(), []);
        assert_eq!(before.fake.ran(), []);

        // While the runner is being unpacked.
        let during = machine().await;
        during.fake.add_program(TAR, move |fake, _| {
            changed(&fake);
            async {
                Output {
                    code: Some(0),
                    stdout: vec![],
                    stderr: vec![],
                }
            }
        });
        let daemon = during.daemon().await;
        let ended = daemon.add_and_wait(&during, false).await;
        assert_eq!(ended.state, OperationState::Failed);
        let last = during.fake.ran().pop().unwrap();
        assert_eq!(last.program, Path::new(TAR), "nothing ran after that");
        assert_eq!(daemon.failed().0, Failed::InstallationFailed);
        assert!(!during.is_on_github());
    }
}

#[tokio::test]
async fn acc_13_a_runner_is_not_added_for_a_user_who_is_gone() {
    let machine = machine().await;
    machine.fake.remove_user("ci");
    let daemon = machine.daemon().await;
    let refused = daemon.add(&machine.token(), false).await;
    let status = refused.unwrap_err().status("add it");
    let error = api::Error::from_status(&status).unwrap();
    assert_eq!(error.reason(), api::Reason::NoSuchUser);
    assert_eq!(daemon.operations.hub().runners(), []);
}

/// Whatever is where the runner's directory would be. A link may also lead nowhere.
#[tokio::test]
async fn run_48_run_46_a_name_whose_directory_belongs_to_no_runner_is_refused() {
    type Plant = fn(&Path);
    let plants: [Plant; 4] = [
        |dir| {
            fs::create_dir(dir).unwrap();
            fs::write(dir.join("work"), "a week of it").unwrap();
        },
        |dir| fs::create_dir(dir).unwrap(),
        |dir| std::os::unix::fs::symlink("/nowhere", dir).unwrap(),
        |dir| fs::write(dir, "a file").unwrap(),
    ];
    for (index, plant) in plants.into_iter().enumerate() {
        for replace in [false, true] {
            let how = format!("{index}, {replace}");
            let machine = machine().await;
            let daemon = machine.daemon().await;
            let dir = machine.runner_dir();
            fs::create_dir_all(dir.parent().unwrap()).unwrap();
            plant(&dir);
            // It may even be the account's, as when the daemon has lost its database.
            if index == 0 {
                let work = fs::read(dir.join("work")).unwrap();
                fs::remove_file(dir.join("work")).unwrap();
                let user = machine.fake.platform().accounts.user("ci").await;
                let user = user.unwrap().unwrap();
                let directories = machine.fake.platform().directories;
                directories.give(&dir, &user).await.unwrap();
                fs::write(dir.join("work"), work).unwrap();
            }
            let before = look_at(&dir);

            let refused = daemon.add(&machine.token(), replace).await.unwrap_err();

            let Problem::Invalid(refused) = refused else {
                panic!("{how}: {refused:?}");
            };
            assert_eq!(refused.field, "name");
            let named = format!("{dir:?}");
            assert!(refused.why.contains(&named), "{refused:?}");
            assert!(refused.next.starts_with("Move or delete it first"));
            assert_eq!(look_at(&dir), before, "{how}");
            assert_eq!(daemon.operations.hub().runners(), [], "{how}");
            let stored = daemon.adder.runners.store();
            assert_eq!(stored.runners().await, Ok(vec![]), "{how}");
            assert_eq!(stored.operations().await, Ok(vec![]), "{how}");
            assert_eq!(machine.fake.ran(), [], "{how}");
            assert!(!machine.is_on_github());
            // Once it is out of the way, the name is free.
            fs::rename(&dir, machine.dir.path().join("moved")).unwrap();
            let ended = daemon.add_and_wait(&machine, false).await;
            assert_eq!(ended.state, OperationState::Succeeded, "{how}: {ended:?}");
        }
    }
}

/// What is at a path, and in it if it is a directory. It does not follow a link.
fn look_at(path: &Path) -> (u64, u32, i64, Vec<(PathBuf, Vec<u8>)>) {
    use std::os::unix::fs::MetadataExt;
    let found = fs::symlink_metadata(path).unwrap();
    let files = match found.is_dir() {
        true => files_in(path),
        false => vec![],
    };
    (found.ino(), found.mode(), found.mtime_nsec(), files)
}

/// It comes after the runner was accepted, while GitHub's runner is being fetched. The runner was
/// never given a directory then, and neither it nor what clears up after it may touch this one.
#[tokio::test]
async fn run_48_run_46_a_directory_that_comes_later_is_not_taken_over_either() {
    for work in [true, false] {
        let machine = machine().await;
        let daemon = machine.daemon().await;
        let store = daemon.adder.runners.clone();
        let added = store.record(runner(Run::Stopped)).await;
        assert_eq!(added, Ok(RunnerAdded::Added));
        let dir = machine.runner_dir();
        fs::create_dir_all(&dir).unwrap();
        if work {
            fs::write(dir.join("work"), "a week of it").unwrap();
        }
        let before = look_at(&dir);

        let adding = daemon.work();
        let failure = adding.run(UNPACK, None).await.unwrap_err();
        assert!(failure.why.contains(&format!("{dir:?}")), "{failure:?}");
        let next = "Move or delete it first. To try again, run `fartlek repair web`.";
        assert_eq!(failure.next, next);
        // Twice, as after a daemon that died in the middle.
        for _ in 0..2 {
            adding.undo(UNPACK, &failure).await.unwrap();
        }

        assert_eq!(look_at(&dir), before);
        assert_eq!(daemon.failed().0, Failed::InstallationFailed);
        assert_eq!(daemon.runner().uid, None);
        assert_eq!(machine.fake.ran(), []);
    }
}

/// Plants a token and looks for it everywhere: in what the daemon keeps and says, and in the
/// arguments of all it ran. The daemon's log is searched in the CLI's tests.
#[tokio::test]
async fn run_21_dmn_35_the_token_reaches_the_script_and_nothing_else() {
    let machine = machine().await;
    let token = machine.token();
    let given = Arc::new(std::sync::Mutex::new(None));
    let saw = given.clone();
    // As careless as a program can be: it prints the token, in every place.
    machine.fake.add_script(CONFIGURE, move |_, command| {
        let token = command.env.get("ACTIONS_RUNNER_INPUT_TOKEN");
        let token = token.unwrap().to_owned();
        *saw.lock().unwrap() = Some(token.clone());
        async move {
            Output {
                code: Some(1),
                stdout: token.clone().into(),
                stderr: format!("bad token {token}\nGitHub refused '{token}'.").into(),
            }
        }
    });
    let daemon = machine.daemon().await;
    let id = daemon.add(&token, false).await.unwrap();
    let ended = daemon.end(id).await;

    assert_eq!(given.lock().unwrap().as_ref(), Some(&token));
    let (_, why) = daemon.failed();
    assert!(why.ends_with("GitHub refused '[secret]'"), "{why}");
    let subscription = daemon.operations.hub().subscribe();
    let seen = format!(
        "{ended:?} {:?} {:?} {:?}",
        subscription.operations,
        subscription.runners,
        machine.fake.ran()
    );
    assert!(!seen.contains(&token), "{seen}");
    for (path, content) in files_in(machine.dir.path()) {
        let found = content.windows(token.len()).any(|w| w == token.as_bytes());
        assert!(!found, "it is in {path:?}");
    }
}

/// That is why a job can write the `.env` of every runner that shares its account, and of no other.
#[tokio::test]
async fn acc_31_acc_44_every_runner_of_an_account_has_a_directory_that_all_its_jobs_can_change() {
    let machine = machine().await;
    let daemon = machine.daemon().await;
    daemon.add_and_wait(&machine, false).await;
    let another = daemon.add_another(&machine).await.unwrap();
    assert_eq!(daemon.end(another).await.state, OperationState::Succeeded);
    let another = machine.runner_dir().with_file_name("another");
    let ci = Some(machine.uid());
    assert_eq!(machine.fake.owner(&machine.runner_dir()), ci);
    assert_eq!(machine.fake.owner(&another), ci);
}

/// Six at once, which is more than work at the same time. They share one download, and one that fails
/// stops none of the others.
#[tokio::test]
async fn run_12_run_26_run_92_the_runners_of_a_pool_are_added_side_by_side() {
    let machine = machine().await;
    let daemon = machine.daemon().await;
    machine.github.add_runner(&app(), "web-3", &[]).unwrap();
    let base = RunnerName::parse("web").unwrap();
    let (names, pool) = fartlek_core::runner::expand(&base, 6).unwrap();
    let mut ids = vec![];
    for name in &names {
        let mut runner = runner_called(name.as_str(), Run::Stopped);
        let identity = runner.identity();
        let (target, account) = (identity.target().clone(), identity.account().clone());
        let identity = Identity::new(name.clone(), target, account, None, pool.clone());
        let (settings, since) = (runner.settings.clone(), runner.since());
        let mark = runner.mark().clone();
        runner = Runner::new(
            identity.unwrap(),
            mark,
            settings,
            State::Installing,
            since,
            0,
        );
        let token = Secret::new(machine.token()).unwrap();
        let started = daemon
            .adder
            .start(&daemon.operations, runner, false, token, nick());
        ids.push(started.await.unwrap());
    }
    for (name, id) in names.iter().zip(ids) {
        let state = daemon.end(id).await.state;
        let expected = match name.as_str() {
            "web-3" => OperationState::Failed,
            _ => OperationState::Succeeded,
        };
        assert_eq!(state, expected, "{name}");
    }
    let asked = machine.github.asked();
    let downloads = asked
        .iter()
        .filter(|asked| asked.call == github::Call::Download);
    assert_eq!(downloads.count(), 1);
    let runners = daemon.operations.hub().runners();
    let marks: std::collections::BTreeSet<_> = runners
        .iter()
        .map(|runner| runner.mark().as_str())
        .collect();
    assert_eq!(marks.len(), 6);
    assert!(
        runners
            .iter()
            .all(|runner| runner.identity().pool() == pool.as_ref())
    );
}
