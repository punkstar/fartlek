//! What the model checks in `specs/runners/lifecycle.tla`, against the real code. Each failure in
//! the table "What it found" of `lifecycle.md` that a removal can have is a test here.

use std::fs::{self, Permissions};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

use fartlek_core::operation::{OperationState, StepState};
use fartlek_core::runner::{Blocked, Failed, Run, Way};
use fartlek_github::fake::{Call as GitHubCall, Fault};
use fartlek_platform::User;
use fartlek_platform::fake::{FakePlatform, When as At};

use super::*;
use crate::adding::tests::{Daemon, Machine, app, files_in, machine, nick, web};
use crate::hub::Change;
use crate::listening::tests::{busy, heard, line, started};
use crate::programs::{DELETE_ALL, FIND, LOCAL_REGISTRATION};
use crate::running::Change as Asked;
use crate::running::tests::after_job;

/// A machine with the runner `web`, which is registered.
pub async fn machine_with_runner(run: Run) -> (Machine, Daemon) {
    let machine = Machine {
        run,
        ..machine().await
    };
    let daemon = machine.daemon().await;
    let added = daemon.add_and_wait(&machine, false).await;
    assert_eq!(added.state, OperationState::Succeeded, "{added:?}");
    (machine, daemon)
}

impl Machine {
    pub fn log_dir(&self) -> PathBuf {
        self.dir.path().join("data/logs/web")
    }

    pub fn has_registration(&self) -> bool {
        let mut files = LOCAL_REGISTRATION.into_iter();
        files.all(|file| self.runner_dir().join(file).exists())
    }

    /// The model's `RemovedIsGone`.
    fn assert_gone(&self, daemon: &Daemon, how: &str) {
        assert_eq!(daemon.operations.hub().runners(), [], "{how}");
        assert_eq!(self.fake.service(&web()), None, "{how}");
        for dir in [self.runner_dir(), self.log_dir()] {
            assert!(fs::symlink_metadata(&dir).is_err(), "{how}: {dir:?}");
        }
        assert_eq!(self.fake.owner(&self.runner_dir()), None, "{how}");
    }
}

impl Daemon {
    fn is_there(&self) -> bool {
        self.operations.hub().runner("web").is_some()
    }

    pub async fn look_at_removal(&self, now: bool) -> Result<(Arc<Runner>, Held), Problem> {
        self.remover.check(&self.operations, "web", now).await
    }

    async fn ask(
        &self,
        registrations: u32,
        now: bool,
        mode: Option<Mode>,
        token: Option<String>,
    ) -> Result<u64, Problem> {
        let removal = Removal {
            registrations,
            now,
            mode,
            token: token.map(|token| Secret::new(token).unwrap()),
        };
        self.remover
            .start(&self.operations, "web", removal, nick())
            .await
    }

    /// Does what a client does, once. GitHub answers it whatever is wrong with the runner's own
    /// calls.
    async fn try_to_remove(&self, machine: &Machine, now: bool) -> Result<Operation, Problem> {
        let (runner, held) = self.look_at_removal(now).await?;
        let (mode, token) = match held.way(machine.is_on_github()) {
            Way::GetToken => {
                let token = machine.github.make_removal_token(&app());
                (Mode::Token, Some(token))
            }
            Way::ForgetFirst => {
                assert!(machine.github.lose_runner(&app(), "web"));
                (Mode::Confirmed, None)
            }
            Way::Nothing => (Mode::Confirmed, None),
        };
        let id = self.ask(runner.registrations, now, Some(mode), token).await;
        Ok(self.end(id?).await)
    }

    pub async fn remove(&self, machine: &Machine) -> Operation {
        self.try_to_remove(machine, false).await.unwrap()
    }
}

fn steps(operation: &Operation) -> Vec<&str> {
    operation.steps.iter().map(|step| &*step.name).collect()
}

fn failed(reason: Failed) -> State {
    State::Failed {
        reason,
        why: "it broke".to_owned(),
    }
}

#[tokio::test]
async fn run_60_run_61_a_runner_is_taken_off_github_and_then_off_the_machine() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    let before = machine.fake.ran().len();
    let mut changes = daemon.operations.hub().subscribe().changes;

    let ended = daemon.remove(&machine).await;

    assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
    assert_eq!(steps(&ended), [STOP, DEREG, DEREG2, DIR, RECORD]);
    machine.assert_gone(&daemon, "removed");
    assert!(!machine.is_on_github());
    let mut states = vec![];
    while let Ok(change) = changes.try_recv() {
        match change {
            Change::Runner(runner) => states.push(runner.state().name()),
            Change::RunnerDeleted(name) => {
                assert_eq!(name.as_str(), "web");
                states.push("gone");
            }
            _ => {}
        }
    }
    states.dedup();
    assert_eq!(states, ["starting", "removing", "gone"]);
    let stored = daemon.remover.runners.store().runners().await.unwrap();
    assert_eq!(stored, []);
    // Everything ran as the account, and in the runner's directory.
    for ran in &machine.fake.ran()[before..] {
        assert_eq!(
            (&*ran.user, &ran.working_dir),
            ("ci", &machine.runner_dir())
        );
    }
    let mut script = machine.fake.ran().into_iter();
    let script = script.rfind(|ran| ran.program.ends_with(CONFIGURE));
    let script = script.unwrap();
    assert_eq!(script.args, ["remove"]);
    let inputs = script.env.iter().filter(|name| name.contains("INPUT"));
    let inputs: Vec<_> = inputs.collect();
    let expected = ["TOKEN", "UNATTENDED"].map(|name| format!("ACTIONS_RUNNER_INPUT_{name}"));
    assert_eq!(inputs, expected.iter().collect::<Vec<_>>());

    // Its name is free, and nothing of it is left in the next one.
    let again = daemon.add_and_wait(&machine, false).await;
    assert_eq!(again.state, OperationState::Succeeded, "{again:?}");
    assert_eq!(daemon.runner().registrations, 1);
}

/// Every state there is, with and without a registration on this machine and on GitHub.
#[tokio::test]
async fn run_66_a_runner_is_removed_from_every_state_that_it_can_be_in() {
    let mut states = vec![
        State::Installing,
        State::Registering,
        State::Stopped,
        State::Starting,
        State::Idle,
        busy("a"),
        State::Draining {
            job: "a".to_owned(),
        },
        State::Removing,
    ];
    states.extend(Blocked::ALL.map(State::Blocked));
    states.extend(Failed::ALL.map(failed));
    for state in states {
        for (here, on_github) in [(true, true), (true, false), (false, true), (false, false)] {
            let how = format!("{state:?}, here: {here}, on GitHub: {on_github}");
            let (machine, daemon) = machine_with_runner(Run::Running).await;
            let mut runner = daemon.runner();
            runner.enter(state.clone(), SystemTime::now());
            daemon.put(runner).await;
            if !here {
                fs::remove_file(machine.runner_dir().join(".runner")).unwrap();
            }
            if !on_github {
                machine.github.lose_runner(&app(), "web");
            }
            let ended = daemon.try_to_remove(&machine, true).await.unwrap();
            assert_eq!(ended.state, OperationState::Succeeded, "{how}: {ended:?}");
            machine.assert_gone(&daemon, &how);
            // One that is being removed was dealt with. What GitHub lists is another machine's.
            let is_ours = state != State::Removing;
            assert_eq!(machine.is_on_github(), on_github && !is_ours, "{how}");
        }
    }
}

/// GitHub answers the client, and then not the runner's own script.
#[tokio::test]
async fn run_63_run_69_without_github_nothing_is_deleted_and_the_runner_goes_on() {
    for run in [Run::Running, Run::Stopped] {
        let (machine, daemon) = machine_with_runner(run).await;
        let before = (daemon.runner(), files_in(&machine.runner_dir()));
        machine
            .github
            .fault_next(GitHubCall::UnregisterRunner, Fault::Fail);
        let ended = daemon.remove(&machine).await;
        let failure = ended.failure.clone().unwrap();
        assert_eq!(ended.failed_step.as_deref(), Some(DEREG));
        assert!(failure.why.contains("503"), "{failure:?}");
        for command in ["`fartlek rm web`", "`fartlek rm web --local`"] {
            assert!(failure.next.contains(command), "{failure:?}");
        }
        assert!(machine.is_on_github());
        assert_eq!(files_in(&machine.runner_dir()), before.1);
        // It was only stopped. Whoever looks after the runners starts it again.
        assert!(!machine.runs().await);
        daemon.look().await;
        assert_eq!(machine.runs().await, run == Run::Running);
        let after = daemon.runner();
        assert_eq!(after.settings, before.0.settings);
        assert_eq!(after.state(), before.0.state());

        // Once GitHub is back, the same command works.
        let ended = daemon.remove(&machine).await;
        assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
        machine.assert_gone(&daemon, "GitHub is back");
        assert!(!machine.is_on_github());
    }
}

/// The same for one that was listening, whose record would say so for ever.
#[tokio::test]
async fn run_69_a_runner_that_was_idle_is_started_again_when_its_removal_gives_up() {
    let mut web = heard().await;
    assert_eq!(web.hear(line("Listening for Jobs")).await, State::Idle);
    let fail = Fault::Fail;
    web.machine
        .github
        .fault_next(GitHubCall::UnregisterRunner, fail);
    let ended = web.daemon.remove(&web.machine).await;
    assert_eq!(ended.state, OperationState::Failed);
    assert_eq!(*web.daemon.runner().state(), State::Starting);
    web.daemon.look().await;
    assert!(web.machine.runs().await);
}

#[tokio::test]
async fn run_63_a_local_removal_needs_nothing_of_github_and_says_what_stays_there() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    let fail = Fault::Fail;
    machine
        .github
        .fault_always(GitHubCall::UnregisterRunner, fail);
    let id = daemon.ask(1, false, Some(Mode::Local), None).await.unwrap();
    let ended = daemon.end(id).await;
    assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
    assert_eq!(steps(&ended), [STOP, DEREG, DIR, RECORD]);
    let title = &ended.steps[1].title;
    assert_eq!(title, "Leave GitHub's registration with pretend-person/app");
    machine.assert_gone(&daemon, "local");
    assert!(machine.is_on_github());
}

/// GitHub forgets the runner after the client has looked, or it did long ago and lists another
/// machine's runner with the same name.
#[tokio::test]
async fn run_62_a_runner_that_github_does_not_know_any_more_is_removed_all_the_same() {
    for another in [false, true] {
        let (machine, daemon) = machine_with_runner(Run::Stopped).await;
        let (_, held) = daemon.look_at_removal(false).await.unwrap();
        assert_eq!(held, Held::Here);
        machine.github.lose_runner(&app(), "web");
        if another {
            machine.github.add_runner(&app(), "web", &[]).unwrap();
        }
        let token = machine.github.make_removal_token(&app());
        let id = daemon.ask(1, false, Some(Mode::Token), Some(token)).await;
        let ended = daemon.end(id.unwrap()).await;
        assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
        machine.assert_gone(&daemon, "forgotten");
        assert_eq!(machine.is_on_github(), another, "that one is not ours");
    }
}

/// The model's `NoSilentOrphan` without RUN-67. GitHub's script says that it succeeded when it had
/// nothing to go by, and then the registration would be left there with nobody told.
#[tokio::test]
async fn run_67_a_registration_that_the_script_cannot_take_back_is_not_left_behind_silently() {
    for file in LOCAL_REGISTRATION {
        let (machine, daemon) = machine_with_runner(Run::Stopped).await;
        let (_, held) = daemon.look_at_removal(false).await.unwrap();
        assert_eq!(held, Held::Here);
        // After the client looked.
        fs::remove_file(machine.runner_dir().join(file)).unwrap();
        let token = Some(machine.github.make_removal_token(&app()));
        let id = daemon.ask(1, false, Some(Mode::Token), token).await;
        let ended = daemon.end(id.unwrap()).await;
        assert_eq!(ended.failed_step.as_deref(), Some(DEREG), "{ended:?}");
        assert!(machine.runner_dir().exists() && machine.is_on_github());
        assert_eq!(machine.times(CONFIGURE), 1, "only to register");

        // It looks again, and then GitHub is asked to forget it first.
        let (_, held) = daemon.look_at_removal(false).await.unwrap();
        assert_eq!(held, Held::Missing);
        let ended = daemon.remove(&machine).await;
        assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
        assert!(!machine.is_on_github());
        machine.assert_gone(&daemon, file);
    }
}

/// The files can also go between the daemon's own look and the script's.
#[tokio::test]
async fn run_67_the_script_is_not_believed_when_it_had_nothing_to_go_by() {
    let (machine, daemon) = machine_with_runner(Run::Stopped).await;
    machine.fake.add_script(CONFIGURE, |_, _| async {
        Output {
            code: Some(0),
            stdout: format!("{NOTHING_TO_REMOVE} Skipping removing runner from the server.\n")
                .into(),
            stderr: vec![],
        }
    });
    let ended = daemon.remove(&machine).await;
    assert_eq!(ended.failed_step.as_deref(), Some(DEREG), "{ended:?}");
    assert!(machine.runner_dir().exists());
    assert_eq!(*daemon.runner().state(), State::Stopped);
}

/// A name that another machine's runner has. This one never got it, so GitHub's runner is not
/// this one, and is left alone.
#[tokio::test]
async fn run_67_another_machine_s_runner_is_not_taken_for_one_that_was_refused() {
    let machine = machine().await;
    machine.github.add_runner(&app(), "web", &[]).unwrap();
    let daemon = machine.daemon().await;
    daemon.add_and_wait(&machine, false).await;
    assert_eq!(daemon.failed().0, Failed::RegistrationRefused);
    let (_, held) = daemon.look_at_removal(false).await.unwrap();
    assert_eq!(held, Held::Nothing);
    let ended = daemon.remove(&machine).await;
    assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
    machine.assert_gone(&daemon, "refused");
    assert!(machine.is_on_github(), "it is the other machine's");
}

/// The model's `NoSilentOrphan` without RUN-68.
#[tokio::test]
async fn run_68_a_removal_that_means_an_earlier_registration_is_refused() {
    let (machine, daemon) = machine_with_runner(Run::Stopped).await;
    let mut runner = daemon.runner();
    runner.registrations += 1;
    daemon.put(runner).await;
    for mode in [Mode::Confirmed, Mode::Local, Mode::Token] {
        let token = (mode == Mode::Token).then(|| machine.github.make_removal_token(&app()));
        let refused = daemon.ask(1, true, Some(mode), token).await;
        assert!(matches!(refused, Err(Problem::RunnerChanged)), "{mode:?}");
    }
    assert!(machine.has_registration() && machine.is_on_github());
    assert_eq!(
        daemon.remove(&machine).await.state,
        OperationState::Succeeded
    );
}

#[tokio::test]
async fn run_65_a_runner_that_runs_a_job_is_removed_only_with_now() {
    let mut web = heard().await;
    // Nobody has listened to this yet.
    web.print(line("Listening for Jobs") + &started("a"));
    let refused = web.daemon.look_at_removal(false).await;
    assert!(matches!(refused, Err(Problem::RunnerBusy { .. })));
    let asked = web.daemon.ask(1, false, Some(Mode::Local), None).await;
    assert!(matches!(asked, Err(Problem::RunnerBusy { .. })));
    assert!(web.machine.runs().await);
    assert_eq!(*web.daemon.runner().state(), busy("a"));

    let ended = web.daemon.try_to_remove(&web.machine, true).await.unwrap();
    assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
    web.machine.assert_gone(&web.daemon, "with now");
    // The history outlives the runner, and nothing in it runs any more.
    let jobs = web.jobs().await;
    assert_eq!(jobs.len(), 1);
    assert!(jobs[0].1.is_some(), "{jobs:?}");
}

/// It begins between the request and the moment at which the runner is stopped.
#[tokio::test]
async fn run_52_run_65_a_job_that_comes_before_the_runner_is_stopped_is_not_cancelled() {
    let mut web = heard().await;
    assert_eq!(web.hear(line("Listening for Jobs")).await, State::Idle);
    web.print(started("a"));
    let removing = Removing {
        name: RunnerName::parse("web").unwrap(),
        files: web.daemon.remover.files(web.daemon.runner().name()),
        log: web.machine.log_dir(),
        remover: web.daemon.remover.clone(),
        request: Request {
            name: "web".to_owned(),
            target: app().to_string(),
            mode: StoredMode::Local,
            now: false,
        },
    };
    let failure = removing.run(STOP, None).await.unwrap_err();
    assert_eq!(failure.reason, Reason::RunnerBusy);
    assert!(web.machine.runs().await);
    assert_eq!(*web.daemon.runner().state(), busy("a"));
}

#[tokio::test]
async fn run_65_now_takes_the_place_of_a_stop_that_waits() {
    let mut web = heard().await;
    web.hear(line("Listening for Jobs") + &started("a")).await;
    let stop = Asked::Stop(after_job(Duration::from_secs(3600)));
    let drain = web.daemon.change(stop).await.unwrap();
    while !matches!(web.daemon.runner().state(), State::Draining { .. }) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // Without it, the stop is in the way.
    let refused = web.daemon.look_at_removal(false).await;
    assert!(matches!(refused, Err(Problem::Busy(Some(id))) if id == drain));

    let ended = web.daemon.try_to_remove(&web.machine, true).await.unwrap();
    assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
    let drained = web.daemon.end(drain).await;
    assert_eq!(drained.failure.unwrap().reason, Reason::Replaced);
    web.machine.assert_gone(&web.daemon, "in place of a stop");
}

/// The model's `RemovedIsGone` without RUN-45: the runner would be started again in the middle.
#[tokio::test]
async fn run_45_nobody_starts_a_runner_while_it_is_being_removed() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    let slow = Fault::Slow(Duration::from_secs(1));
    machine
        .github
        .fault_next(GitHubCall::UnregisterRunner, slow);
    let token = Some(machine.github.make_removal_token(&app()));
    let id = daemon.ask(1, false, Some(Mode::Token), token).await;
    let id = id.unwrap();
    while machine.runs().await {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    for _ in 0..3 {
        daemon.look().await;
        assert!(!machine.runs().await);
    }
    assert_eq!(daemon.end(id).await.state, OperationState::Succeeded);
    machine.assert_gone(&daemon, "looked at meanwhile");
}

/// The ways to ask for a removal, with what each leaves on GitHub.
const WAYS: [Mode; 3] = [Mode::Token, Mode::Confirmed, Mode::Local];

/// Gets a runner to the point at which this is what a client asks for.
fn prepare(machine: &Machine, mode: Mode) -> Option<String> {
    match mode {
        Mode::Token => Some(machine.github.make_removal_token(&app())),
        Mode::Confirmed => {
            machine.github.lose_runner(&app(), "web");
            None
        }
        Mode::Local => None,
    }
}

/// What has to hold whenever a removal has ended early, and that a person who keeps trying succeeds
/// from there: the model's `Gone`. Returns whether the first try had passed the point of no return.
async fn check_rest(machine: &Machine, daemon: &Daemon, mode: Mode, how: &str) -> bool {
    let free = daemon
        .operations
        .claims()
        .check_free(&subject(&RunnerName::parse("web").unwrap()));
    assert!(free.is_ok(), "{how}");
    let mut passed = true;
    if daemon.is_there() {
        let runner = daemon.runner();
        passed = *runner.state() == State::Removing;
        let how = format!("{how}: {runner:?}");
        if !passed {
            // RUN-69: nothing is lost. The script itself deletes the registration here, together
            // with the one on GitHub, and then dies before anybody hears of it.
            assert_eq!(runner.settings.run, Run::Running, "{how}");
            assert!(machine.runner_dir().join(CONFIGURE).exists(), "{how}");
            assert!(machine.log_dir().exists(), "{how}");
            if machine.is_on_github() {
                assert!(machine.has_registration(), "{how}");
            }
            daemon.look().await;
            assert!(machine.runs().await, "{how}");
        } else {
            assert_eq!(machine.fake.service(&web()), None, "{how}");
        }
        let ended = daemon.remove(machine).await;
        assert_eq!(ended.state, OperationState::Succeeded, "{how}: {ended:?}");
    }
    machine.assert_gone(daemon, how);
    // NoSilentOrphan. A client that finds it interrupted before the registration is dealt with
    // takes it off GitHub, also if the first try was to leave it there.
    assert!(
        !machine.is_on_github() || mode == Mode::Local && passed,
        "{how}"
    );
    passed
}

/// Fails each call that a removal makes of the operating system, one at a time, before and after it
/// took effect.
#[tokio::test]
async fn run_44_run_66_run_69_whichever_call_fails_the_next_removal_goes_on_from_there() {
    for (mode, when) in WAYS
        .into_iter()
        .flat_map(|way| [(way, At::Before), (way, At::After)])
    {
        let mut ends = vec![];
        for calls in 0.. {
            let how = format!("{mode:?}, {when:?} call {calls}");
            let (machine, daemon) = machine_with_runner(Run::Running).await;
            let token = prepare(&machine, mode);
            machine.fake.fail_after_calls(calls, when);
            let id = daemon.ask(1, false, Some(mode), token).await;
            let worked = match id {
                Ok(id) => {
                    let ended = daemon.end(id).await;
                    ended.state == OperationState::Succeeded
                }
                Err(problem) => {
                    assert!(matches!(problem, Problem::Platform(_)), "{problem:?}");
                    false
                }
            };
            let untouched = machine.fake.forget_countdown();
            // One of the calls only makes deleting easier, and one that fails before it did
            // anything is the only one that is told apart.
            assert!(worked || !untouched, "{how}");
            ends.push(check_rest(&machine, &daemon, mode, &how).await);
            if untouched {
                break;
            }
        }
        // Both happen, or the loop looked at too little.
        assert!(ends.contains(&true) && ends.contains(&false), "{mode:?}");
        assert!(ends.is_sorted(), "{mode:?}: there is a way back: {ends:?}");
    }
}

/// Kills the daemon at each of those calls: the model's `Crash` and `Restart`. Without DMN-43 a
/// removal that lost its token would wait for ever, and `Gone` would fail.
#[tokio::test]
async fn run_66_run_69_dmn_42_dmn_43_wherever_the_daemon_dies_the_runner_can_be_removed() {
    for (mode, when) in WAYS
        .into_iter()
        .flat_map(|way| [(way, At::Before), (way, At::After)])
    {
        let mut went_on = 0;
        let mut gave_up = 0;
        // The first few are made before anything is recorded.
        for calls in 2.. {
            let how = format!("{mode:?}, {when:?} call {calls}");
            let (machine, daemon) = machine_with_runner(Run::Running).await;
            let token = prepare(&machine, mode);
            let reached = machine.fake.hang_after_calls(calls, when);
            let id = daemon.ask(1, false, Some(mode), token).await.unwrap();
            tokio::select! {
                _ = reached => {}
                ended = daemon.end(id) => {
                    assert_eq!(ended.state, OperationState::Succeeded, "{how}");
                    break;
                }
            }
            daemon.die().await;

            let daemon = machine.daemon().await;
            let ended = daemon.end(id).await;
            if ended.state == OperationState::Succeeded {
                machine.assert_gone(&daemon, &how);
                went_on += 1;
            } else {
                let failure = ended.failure.unwrap();
                assert_eq!(failure.reason, Reason::SecretLost, "{how}");
                assert!(failure.next.contains("`fartlek rm web`"), "{failure:?}");
                let dereg = &ended.steps[1];
                assert_ne!(dereg.state, StepState::Done, "{how}");
                gave_up += 1;
            }
            check_rest(&machine, &daemon, mode, &how).await;
        }
        // Only a token is lost with the daemon.
        assert_eq!(gave_up > 0, mode == Mode::Token, "{mode:?}");
        assert!(went_on >= 3, "{mode:?}: only {went_on}");
    }
}

/// Each step is run again, as after a daemon that died without recording that it was done.
#[tokio::test]
async fn run_44_a_step_that_took_effect_does_nothing_the_second_time() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    let request = Request {
        name: "web".to_owned(),
        target: app().to_string(),
        mode: StoredMode::Confirmed,
        now: false,
    };
    let name = RunnerName::parse("web").unwrap();
    let removing = daemon.remover.removing(name, request);
    for step in [STOP, DEREG, DEREG2, DIR, RECORD] {
        for _ in 0..2 {
            removing.run(step, None).await.unwrap();
        }
    }
    machine.assert_gone(&daemon, "twice");
}

/// The real program, as the account would run it. `spared` is what it may not delete.
fn real_find(machine: &Machine, spared: Option<&Path>) {
    let spared = spared.map(Path::to_owned);
    machine.fake.add_program(FIND, move |_, command| {
        let mut find = std::process::Command::new(FIND);
        find.current_dir(&command.working_dir);
        let is_delete = command.args == DELETE_ALL;
        match (&spared, is_delete) {
            (Some(spared), true) => {
                // This test may run as anybody, so nothing is really beyond its rights.
                let spared = spared.strip_prefix(&command.working_dir).unwrap();
                let spared = Path::new(".").join(spared);
                find.args([".", "-depth", "-mindepth", "1", "!", "-path"]);
                find.arg(&spared).args(["!", "-path"]);
                find.arg(spared.join("*")).arg("-delete");
            }
            _ => _ = find.args(&command.args),
        }
        let done = find.output().unwrap();
        let refused = is_delete && spared.is_some();
        async move {
            Output {
                code: if refused { Some(1) } else { done.status.code() },
                stdout: done.stdout,
                stderr: match refused {
                    true => b"find: ./_work/theirs: Permission denied\n".to_vec(),
                    false => done.stderr,
                },
            }
        }
    });
}

/// A job can leave anything behind. Here these are links to a file and to a directory outside, one
/// in the place of what the daemon looks for, and directories that are closed to their own owner.
#[tokio::test]
async fn run_64_a_link_that_a_job_planted_is_not_followed() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    real_find(&machine, None);
    let outside = tempfile::tempdir().unwrap();
    let precious = outside.path().join("precious");
    fs::write(&precious, "keep me").unwrap();
    fs::set_permissions(&precious, Permissions::from_mode(0o400)).unwrap();
    fs::set_permissions(outside.path(), Permissions::from_mode(0o750)).unwrap();
    let work = machine.runner_dir().join("_work");
    fs::create_dir_all(work.join("closed/inside")).unwrap();
    symlink(&precious, work.join("file")).unwrap();
    symlink(outside.path(), work.join("directory")).unwrap();
    symlink(outside.path(), work.join("closed/inside/directory")).unwrap();
    symlink(
        &precious,
        machine.runner_dir().join(".fartlek-unpacked.new"),
    )
    .unwrap();
    for closed in ["closed/inside", "closed"] {
        fs::set_permissions(work.join(closed), Permissions::from_mode(0o500)).unwrap();
    }

    let ended = daemon.remove(&machine).await;
    assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
    machine.assert_gone(&daemon, "with links");
    assert_eq!(fs::read(&precious).unwrap(), b"keep me");
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o7777;
    assert_eq!((mode(&precious), mode(outside.path())), (0o400, 0o750));
}

/// Something in the runner's directory is not the account's to delete. Root could, and must not.
#[tokio::test]
async fn run_64_run_66_root_does_not_delete_what_the_account_cannot() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("precious"), "").unwrap();
    let theirs = machine.runner_dir().join("_work/theirs");
    fs::create_dir_all(&theirs).unwrap();
    fs::write(theirs.join("file"), "").unwrap();
    symlink(outside.path(), theirs.join("link")).unwrap();
    real_find(&machine, Some(&theirs));

    let ended = daemon.remove(&machine).await;
    assert_eq!(ended.failed_step.as_deref(), Some(DIR), "{ended:?}");
    let failure = ended.failure.unwrap();
    assert!(failure.why.contains("Permission denied"), "{failure:?}");
    assert!(failure.next.contains("`fartlek rm web`"), "{failure:?}");
    assert!(theirs.join("file").exists() && theirs.join("link").exists());
    assert!(outside.path().join("precious").exists());
    // It cannot go back, and says so until it is gone.
    assert_eq!(*daemon.runner().state(), State::Removing);
    assert!(!machine.is_on_github());
    daemon.look().await;
    assert_eq!(machine.fake.service(&web()), None);

    // Whatever GitHub lists by its name by now is not this runner.
    machine.github.add_runner(&app(), "web", &[]).unwrap();
    let (_, held) = daemon.look_at_removal(false).await.unwrap();
    assert_eq!(held, Held::Nothing);
    fs::remove_dir_all(&theirs).unwrap();
    real_find(&machine, None);
    let ended = daemon.end(daemon.ask(1, false, None, None).await.unwrap());
    assert_eq!(ended.await.state, OperationState::Succeeded);
    machine.assert_gone(&daemon, "put right");
    assert!(machine.is_on_github());
}

/// A link in the place of the log's directory, and one inside it.
#[test]
fn run_64_a_log_is_deleted_by_name_and_no_link_is_followed() {
    let dir = tempfile::tempdir().unwrap();
    let outside = dir.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("precious"), "").unwrap();
    let log = dir.path().join("log");
    fs::create_dir(&log).unwrap();
    fs::write(log.join("1"), "").unwrap();
    symlink(&outside, log.join("2")).unwrap();
    logs::remove(&log).unwrap();
    assert!(!log.exists());
    logs::remove(&log).unwrap();
    symlink(&outside, &log).unwrap();
    logs::remove(&log).unwrap_err();
    assert!(outside.join("precious").exists());
}

/// Nobody but the account may delete its files, so without its user nothing is begun.
#[tokio::test]
async fn run_64_acc_10_acc_12_acc_13_nothing_is_begun_that_the_account_cannot_finish() {
    let changes: [fn(&FakePlatform); 3] = [
        |fake| fake.remove_user("ci"),
        |fake| change_ci(fake, |user| user.uid = 0),
        |fake| change_ci(fake, |user| user.in_control_group = true),
    ];
    for change in changes {
        let (machine, daemon) = machine_with_runner(Run::Running).await;
        change(&machine.fake);
        let before = machine.fake.ran().len();
        let refused = daemon.look_at_removal(true).await;
        let expected = |problem| matches!(problem, Problem::UserGone(_) | Problem::Refused(_));
        assert!(expected(refused.unwrap_err()));
        for mode in WAYS {
            let token = prepare(&machine, mode);
            let refused = daemon.ask(1, true, Some(mode), token).await;
            assert!(expected(refused.unwrap_err()), "{mode:?}");
        }
        assert!(machine.runs().await && machine.has_registration());
        assert_eq!(machine.fake.ran().len(), before);
    }
    // One that has no files needs nobody.
    let machine = machine().await;
    let hide = Fault::Hide;
    machine.github.fault_next(GitHubCall::RegisterRunner, hide);
    let daemon = machine.daemon().await;
    daemon.add_and_wait(&machine, false).await;
    machine.fake.remove_user("ci");
    let ended = daemon.remove(&machine).await;
    assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
    machine.assert_gone(&daemon, "without files");
}

fn change_ci(machine: &FakePlatform, change: fn(&mut User)) {
    let mut users = machine.users().into_iter();
    let mut ci = users.find(|user| user.name == "ci").unwrap();
    change(&mut ci);
    machine.put_user(ci);
}

/// Plants a token and looks for it everywhere, as the test for registering does.
#[tokio::test]
async fn run_61_dmn_35_the_removal_token_reaches_the_script_and_nothing_else() {
    let (machine, daemon) = machine_with_runner(Run::Stopped).await;
    let given = Arc::new(std::sync::Mutex::new(None));
    let saw = given.clone();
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
    let token = machine.github.make_removal_token(&app());
    let id = daemon.ask(1, false, Some(Mode::Token), Some(token.clone()));
    let ended = daemon.end(id.await.unwrap()).await;
    assert_eq!(given.lock().unwrap().as_ref(), Some(&token));
    let why = &ended.failure.as_ref().unwrap().why;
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

/// The names of the steps and the modes are the model's.
#[test]
fn run_60_the_steps_are_the_ones_in_the_model() {
    let model = include_str!("../../../../specs/runners/lifecycle.tla");
    for step in [STOP, DEREG, DEREG2, DIR, RECORD] {
        assert!(model.contains(&format!("\"{step}\"")), "{step}");
    }
    let modes = model.lines().find(|line| line.starts_with("Modes =="));
    for mode in WAYS {
        let name = serde_json::to_string(&StoredMode::from(mode)).unwrap();
        assert!(modes.unwrap().contains(&name), "{name}");
    }
}
