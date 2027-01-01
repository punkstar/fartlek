//! What the model checks in `specs/runners/lifecycle.tla`, against the real code. Each failure in
//! the table "What it found" of `lifecycle.md` that a removal can have is a test here.

use std::fs::{self, Permissions};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::time::Duration;

use fartlek_core::operation::{OperationState, Reason};
use fartlek_core::runner::{Blocked, Failed, Run, State};
use fartlek_github::{GitHub, Listed};
use fartlek_platform::fake::{Call, FakePlatform, When as At};
use fartlek_platform::{Output, RunAs, User};

use super::*;
use crate::adding::tests::{Daemon, Machine, app, machine, nick, web};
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

    /// What GitHub lists under the runner's name, as a client sees it.
    pub async fn listed(&self, runner: &Runner) -> Option<Listed> {
        let (client, app) = (self.client(), app());
        let listed = client.registration(&app, runner.name(), runner.mark());
        listed.await.unwrap()
    }

    pub fn client(&self) -> GitHub {
        GitHub::fake(&self.dir.path().join("github.sock")).unwrap()
    }

    /// The model's `RemovedIsGone`.
    fn assert_gone(&self, daemon: &Daemon, how: &str) {
        assert_eq!(daemon.operations.hub().runners(), [], "{how}");
        assert_eq!(self.fake.service(&web()), None, "{how}");
        for dir in [self.runner_dir(), self.log_dir()] {
            assert!(fs::symlink_metadata(&dir).is_err(), "{how}: {dir:?}");
        }
        assert_eq!(self.fake.owner(&self.runner_dir()), None, "{how}");
        self.assert_nothing_caught(how);
    }

    /// What its service printed itself goes, because it is not on the storage root (STO-27).
    fn everything_that_stays(&self) -> Vec<PathBuf> {
        let mut all = self.everything();
        all.retain(|path| *path != self.dir.path().join("services/web.log"));
        all
    }

    /// Nothing is left of what its service printed itself.
    fn assert_nothing_caught(&self, how: &str) {
        let left = fs::read_dir(self.dir.path().join("services"));
        assert_eq!(left.map_or(0, Iterator::count), 0, "{how}");
    }
}

impl Daemon {
    fn is_there(&self) -> bool {
        self.operations.hub().runner("web").is_some()
    }

    pub async fn look_at_removal(&self, now: bool) -> Result<Arc<Runner>, Problem> {
        self.look_at(now, false).await
    }

    async fn look_at(&self, now: bool, leave_data: bool) -> Result<Arc<Runner>, Problem> {
        self.remover
            .check(&self.operations, "web", now, leave_data)
            .await
    }

    async fn ask(&self, registrations: u32, now: bool, mode: Mode) -> Result<u64, Problem> {
        let removal = Removal {
            registrations,
            now,
            mode,
            leave_data: false,
        };
        self.ask_as(removal).await
    }

    async fn ask_as(&self, removal: Removal) -> Result<u64, Problem> {
        self.remover
            .start(&self.operations, "web", removal, nick())
            .await
    }

    /// Asks for the runner to go and its files to stay (STO-26).
    async fn ask_to_leave_data(&self, mode: Mode) -> Result<u64, Problem> {
        self.look_at(false, true).await?;
        self.ask_as(Removal {
            registrations: self.runner().registrations,
            now: false,
            mode,
            leave_data: true,
        })
        .await
    }

    /// Asks for the runner's removal without looking first.
    pub async fn ask_to_remove(&self, local: bool) -> Result<u64, Problem> {
        let mode = if local { Mode::Local } else { Mode::Confirmed };
        self.ask(self.runner().registrations, true, mode).await
    }

    /// Does what a client does, once.
    async fn try_to_remove(&self, machine: &Machine, now: bool) -> Result<Operation, Problem> {
        let runner = self.look_at_removal(now).await?;
        if runner.on_github
            && let Some(Listed::Own(id)) = machine.listed(&runner).await
        {
            if runner.state().job().is_some() {
                self.stop_now().await;
            }
            machine.client().forget_runner(&app(), id).await.unwrap();
        }
        let id = self.ask(runner.registrations, now, Mode::Confirmed).await;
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
async fn run_94_run_95_a_runner_is_taken_off_github_and_then_off_the_machine() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    let before = machine.fake.ran().len();
    let mut changes = daemon.operations.hub().subscribe().changes;

    let ended = daemon.remove(&machine).await;

    assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
    assert_eq!(steps(&ended), [STOP, DIR, RECORD]);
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
    assert_eq!(states, ["removing", "gone"]);
    let stored = daemon.remover.runners.store().runners().await.unwrap();
    assert_eq!(stored, []);
    // Everything ran under the account's id and in the runner's directory. None of it came from there, where
    // a job could have changed it, and none of it was given anything to know.
    for ran in &machine.fake.ran()[before..] {
        assert_eq!(ran.user, RunAs::Id(machine.uid()));
        assert_eq!(ran.working_dir, machine.runner_dir());
        assert!(!ran.program.starts_with(machine.runner_dir()), "{ran:?}");
        assert_eq!(ran.env, ["PATH"]);
    }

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
            job: Some("a".to_owned()),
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
            assert!(!machine.is_on_github(), "{how}");
        }
    }
}

/// GitHub's half is over when this begins. Whatever goes wrong now, the runner is not one that
/// could be used again, and says so.
#[tokio::test]
async fn run_97_once_its_removal_is_accepted_a_runner_is_removing_until_it_is_gone() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    machine.fake.fail_always(Call::RemoveDirectory);
    let ended = daemon.remove(&machine).await;
    assert_eq!(ended.failed_step.as_deref(), Some(DIR));
    let next = ended.failure.unwrap().next;
    assert!(next.contains("`fartlek rm web`"), "{next}");
    assert_eq!(*daemon.runner().state(), State::Removing);
    assert_eq!(daemon.runner().way_out().command, "fartlek rm web");
    for change in [Asked::Start, Asked::Stop(after_job(Duration::ZERO))] {
        let refused = daemon.change(change).await;
        assert!(matches!(refused, Err(Problem::NotReady { .. })));
    }
    daemon.look().await;
    assert_eq!(machine.fake.service(&web()), None);

    // GitHub was seen to, and need not be asked again. What it has by now is somebody else's.
    assert!(!daemon.look_at_removal(false).await.unwrap().on_github);
    machine.github.add_runner(&app(), "web", &[]).unwrap();
    machine.fake.recover(Call::RemoveDirectory);
    let ended = daemon.remove(&machine).await;
    assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
    machine.assert_gone(&daemon, "the second time");
    assert!(machine.is_on_github(), "that one is not ours");
}

#[tokio::test]
async fn run_63_a_local_removal_leaves_the_registration_which_can_still_be_found() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    let runner = daemon.runner();
    machine.fake.fail_next(Call::RemoveDirectory);
    let id = daemon.ask(1, false, Mode::Local).await.unwrap();
    let ended = daemon.end(id).await;
    assert_eq!(ended.failed_step.as_deref(), Some(DIR), "{ended:?}");
    // Whoever goes on without `--local` finds that GitHub still has it.
    assert!(daemon.look_at_removal(false).await.unwrap().on_github);

    let id = daemon.ask(1, false, Mode::Local).await.unwrap();
    let ended = daemon.end(id).await;
    assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
    assert_eq!(steps(&ended), [STOP, DIR, RECORD]);
    machine.assert_gone(&daemon, "local");
    assert!(matches!(
        machine.listed(&runner).await,
        Some(Listed::Own(_))
    ));
}

/// GitHub forgot the runner, and perhaps lists another machine's by the same name since. The model's
/// `ForeignUntouched` without RUN-96.
#[tokio::test]
async fn run_62_run_96_a_runner_that_github_does_not_know_any_more_is_removed_all_the_same() {
    for another in [false, true] {
        let (machine, daemon) = machine_with_runner(Run::Stopped).await;
        machine.github.lose_runner(&app(), "web");
        if another {
            machine
                .github
                .add_runner(&app(), "web", &["xcode"])
                .unwrap();
        }
        let ended = daemon.remove(&machine).await;
        assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
        machine.assert_gone(&daemon, "forgotten");
        assert_eq!(machine.is_on_github(), another, "that one is not ours");
    }
}

/// A name that another machine's runner has. This one never got it.
#[tokio::test]
async fn run_96_another_machine_s_runner_is_not_taken_for_one_that_was_refused() {
    let machine = machine().await;
    machine.github.add_runner(&app(), "web", &[]).unwrap();
    let daemon = machine.daemon().await;
    daemon.add_and_wait(&machine, false).await;
    assert_eq!(daemon.failed().0, Failed::RegistrationRefused);
    // GitHub is asked, because its answer to the registration could have been lost.
    let runner = daemon.look_at_removal(false).await.unwrap();
    assert!(runner.on_github);
    assert_eq!(machine.listed(&runner).await, Some(Listed::Another));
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
    for mode in WAYS {
        let refused = daemon.ask(1, true, mode).await;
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
    let asked = web.daemon.ask(1, false, Mode::Local).await;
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

/// It begins between the client's look and the request.
#[tokio::test]
async fn run_52_run_65_a_job_that_comes_before_the_removal_is_accepted_is_not_cancelled() {
    let mut web = heard().await;
    assert_eq!(web.hear(line("Listening for Jobs")).await, State::Idle);
    web.daemon.look_at_removal(false).await.unwrap();
    web.print(started("a"));
    let refused = web.daemon.ask(1, false, Mode::Confirmed).await;
    assert!(matches!(refused, Err(Problem::RunnerBusy { .. })));
    assert!(web.machine.runs().await);
    assert_eq!(*web.daemon.runner().state(), busy("a"));
}

/// Whoever asks for it at once need not have stopped it, and then the daemon does.
#[tokio::test]
async fn run_65_run_94_a_job_that_is_cancelled_by_the_removal_ends_in_the_history() {
    let mut web = heard().await;
    web.hear(line("Listening for Jobs") + &started("a")).await;
    let id = web.daemon.ask(1, true, Mode::Local).await.unwrap();
    assert_eq!(web.daemon.end(id).await.state, OperationState::Succeeded);
    web.machine.assert_gone(&web.daemon, "with now");
    let jobs = web.jobs().await;
    assert!(jobs.len() == 1 && jobs[0].1.is_some(), "{jobs:?}");
}

#[tokio::test]
async fn dmn_45_run_65_now_takes_the_place_of_a_stop_that_waits() {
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

/// The model's `RemovedIsGone`: the runner is not started again in the middle.
#[tokio::test]
async fn run_45_run_97_nobody_starts_a_runner_while_it_is_being_removed() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    let (go_on, wait) = tokio::sync::watch::channel(false);
    machine.fake.add_program(FIND, move |_, command| {
        let mut wait = wait.clone();
        async move {
            wait.wait_for(|go_on| *go_on).await.unwrap();
            let find = std::process::Command::new(FIND)
                .current_dir(&command.working_dir)
                .args(&command.args)
                .status();
            Output {
                code: find.unwrap().code(),
                stdout: vec![],
                stderr: vec![],
            }
        }
    });
    let id = daemon.ask(1, false, Mode::Local).await.unwrap();
    while machine.runs().await {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    for _ in 0..3 {
        daemon.look().await;
        assert!(!machine.runs().await);
        assert_eq!(*daemon.runner().state(), State::Removing);
    }
    go_on.send(true).unwrap();
    assert_eq!(daemon.end(id).await.state, OperationState::Succeeded);
    machine.assert_gone(&daemon, "looked at meanwhile");
}

/// The ways to ask for a removal.
const WAYS: [Mode; 2] = [Mode::Confirmed, Mode::Local];

/// Gets a runner to the point at which this is what a client asks for.
fn prepare(machine: &Machine, mode: Mode) {
    if mode == Mode::Confirmed {
        assert!(machine.github.lose_runner(&app(), "web"));
    }
}

/// What has to hold whenever a removal has ended early, and that a person who keeps trying succeeds
/// from there: the model's `Gone`.
async fn check_rest(machine: &Machine, daemon: &Daemon, mode: Mode, how: &str) {
    let free = daemon
        .operations
        .claims()
        .check_free(&subject(&RunnerName::parse("web").unwrap()));
    assert!(free.is_ok(), "{how}");
    let was_there = daemon.is_there();
    if was_there {
        assert_eq!(*daemon.runner().state(), State::Removing, "{how}");
        // It goes on without `--local`, also if the first try was with it.
        let ended = daemon.remove(machine).await;
        assert_eq!(ended.state, OperationState::Succeeded, "{how}: {ended:?}");
    }
    machine.assert_gone(daemon, how);
    // NoSilentOrphan: it is there only if it was to be left there.
    let left = mode == Mode::Local && !was_there;
    assert_eq!(machine.is_on_github(), left, "{how}");
}

/// Fails each call that a removal makes of the operating system, one at a time, before and after it
/// took effect.
#[tokio::test]
async fn run_44_run_66_run_97_whichever_call_fails_the_next_removal_goes_on_from_there() {
    for (mode, when) in WAYS
        .into_iter()
        .flat_map(|way| [(way, At::Before), (way, At::After)])
    {
        let mut failed = 0;
        for calls in 0.. {
            let how = format!("{mode:?}, {when:?} call {calls}");
            let (machine, daemon) = machine_with_runner(Run::Running).await;
            prepare(&machine, mode);
            machine.fake.fail_after_calls(calls, when);
            // It is accepted without a call of the operating system, so all of them come after the
            // point at which nothing leads back.
            let id = daemon.ask(1, false, mode).await.unwrap();
            let worked = daemon.end(id).await.state == OperationState::Succeeded;
            let untouched = machine.fake.forget_countdown();
            // One of the calls only makes deleting easier, and one that fails before it did
            // anything is the only one that is told apart.
            assert!(worked || !untouched, "{how}");
            check_rest(&machine, &daemon, mode, &how).await;
            if untouched {
                break;
            }
            failed += usize::from(!worked);
        }
        // Or the loop looked at too little.
        assert!(failed >= 3, "{mode:?}: only {failed}");
    }
}

/// Kills the daemon at each of those calls: the model's `Crash` and `Restart`. A removal needs
/// nothing that is lost with the daemon, so the next one always finishes it.
#[tokio::test]
async fn run_66_run_97_dmn_42_wherever_the_daemon_dies_the_next_one_removes_the_runner() {
    for (mode, when) in WAYS
        .into_iter()
        .flat_map(|way| [(way, At::Before), (way, At::After)])
    {
        let mut went_on = 0;
        for calls in 0.. {
            let how = format!("{mode:?}, {when:?} call {calls}");
            let (machine, daemon) = machine_with_runner(Run::Running).await;
            prepare(&machine, mode);
            let reached = machine.fake.hang_after_calls(calls, when);
            let id = daemon.ask(1, false, mode).await.unwrap();
            tokio::select! {
                _ = reached => {}
                ended = daemon.end(id) => {
                    assert_eq!(ended.state, OperationState::Succeeded, "{how}");
                    break;
                }
            }
            assert_eq!(*daemon.runner().state(), State::Removing, "{how}");
            daemon.die().await;

            let daemon = machine.daemon().await;
            let ended = daemon.end(id).await;
            assert_eq!(ended.state, OperationState::Succeeded, "{how}: {ended:?}");
            check_rest(&machine, &daemon, mode, &how).await;
            went_on += 1;
        }
        assert!(went_on >= 3, "{mode:?}: only {went_on}");
    }
}

/// Each step is run again, as after a daemon that died without recording that it was done.
#[tokio::test]
async fn run_44_a_step_that_took_effect_does_nothing_the_second_time() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    let request = Request {
        name: "web".to_owned(),
        mode: StoredMode::Confirmed,
        leave_data: false,
        linux: false,
    };
    let name = RunnerName::parse("web").unwrap();
    let removing = daemon.remover.removing(name, request);
    for step in [STOP, DIR, RECORD] {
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
    assert!(!daemon.look_at_removal(false).await.unwrap().on_github);
    fs::remove_dir_all(&theirs).unwrap();
    real_find(&machine, None);
    let ended = daemon.remove(&machine).await;
    assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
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

/// Whatever became of the account's user, the files are deleted under the id that they were given
/// to, and never as root.
#[tokio::test]
async fn run_64_run_98_a_runner_is_removed_whatever_became_of_its_user() {
    let changes: [fn(&FakePlatform); 4] = [
        |fake| fake.remove_user("ci"),
        // Somebody made a new one with the same name.
        |fake| change_ci(fake, |user| user.uid += 100),
        |fake| change_ci(fake, |user| user.uid = 0),
        |fake| change_ci(fake, |user| user.in_control_group = true),
    ];
    for change in changes {
        for mode in WAYS {
            let (machine, daemon) = machine_with_runner(Run::Running).await;
            let owner = RunAs::Id(machine.uid());
            prepare(&machine, mode);
            change(&machine.fake);
            let before = machine.fake.ran().len();
            daemon.look_at_removal(false).await.unwrap();
            let id = daemon.ask(1, false, mode).await.unwrap();
            let ended = daemon.end(id).await;
            assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
            machine.assert_gone(&daemon, "without its user");
            let ran = machine.fake.ran().split_off(before);
            assert!(!ran.is_empty() && ran.iter().all(|ran| ran.user == owner));
        }
    }
}

/// Only a record from before the ids were written down can be like this.
#[tokio::test]
async fn run_98_a_directory_that_nobody_wrote_down_an_owner_for_is_left_to_a_person() {
    let (machine, daemon) = machine_with_runner(Run::Stopped).await;
    let mut runner = daemon.runner();
    runner.uid = None;
    daemon.put(runner).await;
    // Before anything is taken off GitHub.
    let refused = daemon.look_at_removal(false).await;
    assert!(matches!(refused, Err(Problem::NotReady { .. })));
    let refused = daemon.ask(1, false, Mode::Local).await;
    assert!(matches!(refused, Err(Problem::NotReady { .. })));
    assert_eq!(*daemon.runner().state(), State::Stopped);
    fs::remove_dir_all(machine.runner_dir()).unwrap();
    let ended = daemon.remove(&machine).await;
    assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
    machine.assert_gone(&daemon, "deleted by hand");
}

fn change_ci(machine: &FakePlatform, change: fn(&mut User)) {
    let mut users = machine.users().into_iter();
    let mut ci = users.find(|user| user.name == "ci").unwrap();
    change(&mut ci);
    machine.put_user(ci);
}

/// What is at its path once a volume is lost: nothing, or what would be deleted in its place.
fn lose_volume(machine: &Machine, something_there: bool) {
    machine.unplug();
    if something_there {
        for dir in [machine.runner_dir(), machine.log_dir()] {
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("theirs"), "").unwrap();
        }
    }
}

#[tokio::test]
async fn sto_26_sto_21_without_its_volume_a_runner_goes_and_no_file_is_touched() {
    for mode in WAYS {
        for something_there in [false, true] {
            let how = format!("{mode:?}, {something_there}");
            let (machine, daemon) = machine_with_runner(Run::Running).await;
            // Nothing it wrote was ever read, so nobody knows yet where its log begins.
            fs::write(machine.log_dir().join("left"), "").unwrap();
            prepare(&machine, mode);
            lose_volume(&machine, something_there);
            let (files, ran) = (machine.everything_that_stays(), machine.fake.ran());

            let id = daemon.ask_to_leave_data(mode).await.unwrap();
            let ended = daemon.end(id).await;

            assert_eq!(ended.state, OperationState::Succeeded, "{how}: {ended:?}");
            // What is left out has no other name instead.
            assert_eq!(steps(&ended), [STOP, RECORD], "{how}");
            assert!(!daemon.is_there(), "{how}");
            assert_eq!(machine.fake.service(&web()), None, "{how}");
            let stored = daemon.remover.runners.store().runners().await.unwrap();
            assert_eq!(stored, [], "{how}");
            daemon.look().await;
            assert_eq!(machine.everything(), files, "{how}");
            assert_eq!(machine.fake.ran(), ran, "{how}");
            assert_eq!(machine.is_on_github(), mode == Mode::Local, "{how}");
        }
    }
}

/// Then nothing has to be left behind, and the message names the command that leaves nothing. Without
/// the volume it is the other way round.
#[tokio::test]
async fn sto_26_data_is_left_only_while_the_storage_root_is_not_there() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    let before = (daemon.runner(), machine.everything());
    let leave = Removal {
        registrations: 1,
        now: true,
        mode: Mode::Local,
        leave_data: true,
    };
    for refused in [
        daemon.look_at(true, true).await.map(drop),
        daemon.ask_as(leave).await.map(drop),
    ] {
        let Err(Problem::StorageAvailable(command)) = refused else {
            panic!("{refused:?}");
        };
        assert_eq!(command, "fartlek rm web");
    }
    assert_eq!((daemon.runner(), machine.everything()), before);

    machine.unplug();
    for refused in [
        daemon.look_at_removal(true).await.map(drop),
        daemon.ask_to_remove(true).await.map(drop),
    ] {
        let Err(Problem::StorageUnavailable(unavailable)) = refused else {
            panic!("{refused:?}");
        };
        let next = unavailable.next;
        assert!(next.contains("`fartlek rm web --leave-data`"), "{next}");
    }
}

/// Fails each call that it makes, and kills the daemon at each. The same command finishes it.
#[tokio::test]
async fn sto_26_run_66_wherever_it_stops_the_same_command_finishes_it() {
    for dies in [false, true] {
        for when in [At::Before, At::After] {
            let mut stopped = 0;
            for calls in 0.. {
                let how = format!("dies: {dies}, {when:?} call {calls}");
                let (machine, daemon) = machine_with_runner(Run::Running).await;
                machine.unplug();
                // As its owner would see it, before the look that comes with that.
                daemon.storage.check().await.unwrap_err();
                let files = machine.everything_that_stays();
                let mut reached = None;
                let untouched;
                match dies {
                    true => reached = Some(machine.fake.hang_after_calls(calls, when)),
                    false => machine.fake.fail_after_calls(calls, when),
                }
                let id = daemon.ask_to_leave_data(Mode::Local).await.unwrap();
                let daemon = match reached {
                    None => {
                        daemon.end(id).await;
                        untouched = machine.fake.forget_countdown();
                        daemon
                    }
                    Some(reached) => {
                        let died = tokio::select! {
                            reached = reached => reached.is_ok(),
                            _ = daemon.end(id) => false,
                        };
                        daemon.die().await;
                        untouched = machine.fake.forget_countdown();
                        let next = machine.daemon().await;
                        // It goes on by itself, and knows that the files are to stay.
                        next.end(id).await;
                        assert!(!next.is_there(), "{how}");
                        stopped += usize::from(died);
                        next
                    }
                };
                if daemon.is_there() {
                    stopped += 1;
                    assert_eq!(*daemon.runner().state(), State::Removing, "{how}");
                    let id = daemon.ask_to_leave_data(Mode::Local).await.unwrap();
                    let ended = daemon.end(id).await;
                    assert_eq!(ended.state, OperationState::Succeeded, "{how}");
                }
                assert!(!daemon.is_there(), "{how}");
                assert_eq!(machine.fake.service(&web()), None, "{how}");
                assert_eq!(machine.everything(), files, "{how}");
                if untouched {
                    break;
                }
            }
            // Or the loop looked at too little.
            assert!(stopped >= 1, "dies: {dies}, {when:?}");
        }
    }
}

/// An ordinary removal had begun when the volume was lost. Its message names the way out.
#[tokio::test]
async fn sto_26_run_97_a_removal_that_lost_its_volume_is_finished_without_it() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    machine.fake.fail_next(Call::RemoveDirectory);
    assert_eq!(
        daemon.remove(&machine).await.failed_step.as_deref(),
        Some(DIR)
    );
    let data = machine.data();
    machine.fake.act_after_calls(0, At::Before, move |fake| {
        fake.take_volume_away(&data).unwrap();
    });
    let id = daemon.ask(1, false, Mode::Confirmed).await.unwrap();
    let failure = daemon.end(id).await.failure.expect("it needs its volume");
    let next = failure.next;
    assert!(next.contains("`fartlek rm web --leave-data`"), "{next}");
    let id = daemon.ask_to_leave_data(Mode::Confirmed).await.unwrap();
    assert_eq!(daemon.end(id).await.state, OperationState::Succeeded);
    assert!(!daemon.is_there());
}

/// An older daemon stored no more than this, and it meant that the files go.
#[test]
fn dmn_42_sto_26_a_stored_removal_deletes_the_files_unless_it_says_otherwise() {
    let old = r#"{"name":"web","mode":"local"}"#;
    let request: Request = serde_json::from_str(old).unwrap();
    assert!(!request.leave_data);
}

/// The names of the steps and the modes are the model's.
#[test]
fn run_94_the_steps_are_the_ones_in_the_model() {
    let model = include_str!("../../../../../specs/runners/lifecycle.tla");
    for step in [STOP, DIR, RECORD] {
        assert!(model.contains(&format!("\"{step}\"")), "{step}");
    }
    let modes = model.lines().find(|line| line.starts_with("Modes =="));
    for mode in WAYS {
        let name = serde_json::to_string(&StoredMode::from(mode)).unwrap();
        assert!(modes.unwrap().contains(&name), "{name}");
    }
}
