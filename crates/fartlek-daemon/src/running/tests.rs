use std::os::unix::fs::{MetadataExt, PermissionsExt};

use fartlek_core::operation::{Operation, OperationState};
use fartlek_core::runner::{EnvName, Run};
use fartlek_platform::fake::When as At;
use fartlek_platform::{ProcessIds, RESTART_DELAY};

use super::*;
use crate::accounts::Accounts;
use crate::adding::tests::{Daemon, Machine, machine, nick, web};

/// How often a runner that dies at once is started before it is given up on.
const TOO_OFTEN: u32 = 5;

const STOP_NOW: Change = Change::Stop(When::Now);

/// Every change that there is.
fn changes() -> [Change; 5] {
    let when = [When::Now, after_job(Duration::from_secs(3600))];
    let [now, later] = when;
    [
        Change::Start,
        Change::Stop(now),
        Change::Stop(later),
        Change::Restart(now),
        Change::Restart(later),
    ]
}

pub fn after_job(limit: Duration) -> When {
    When::AfterItsJob(Wait::starting_now(limit))
}

async fn machine_with_runner(run: Run) -> (Machine, Daemon) {
    let machine = Machine {
        run,
        ..machine().await
    };
    let daemon = machine.daemon().await;
    let added = daemon.add_and_wait(&machine, false).await;
    assert_eq!(added.state, OperationState::Succeeded, "{added:?}");
    (machine, daemon)
}

impl Daemon {
    pub async fn change(&self, change: Change) -> Result<u64, Problem> {
        self.services
            .change(&self.operations, "web", change, nick())
            .await
    }

    pub async fn change_and_wait(&self, change: Change) -> Operation {
        let id = self.change(change).await.unwrap();
        self.end(id).await
    }

    pub async fn look(&self) {
        self.services.look(&self.operations).await;
    }

    /// Lets the daemon notice at once who is there.
    async fn look_at_accounts(&self, machine: &Machine) {
        let users = machine.fake.platform().accounts;
        let store = self.services.0.runners.store().clone();
        Accounts::new(users, store, &self.operations).look().await;
    }

    pub async fn stop_now(&self) {
        let ended = self.change_and_wait(STOP_NOW).await;
        assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
    }

    pub async fn start_again(&self) {
        let ended = self.change_and_wait(Change::Start).await;
        assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
    }

    /// Records a runner as it is here.
    pub async fn put(&self, runner: Runner) {
        let name = runner.name().clone();
        let runners = &self.services.0.runners;
        runners.change(&name, |now| *now = runner).await.unwrap();
    }

    fn state(&self) -> State {
        self.runner().state().clone()
    }
}

fn runs_after(change: Change) -> bool {
    !matches!(change, Change::Stop(_))
}

/// What has to hold once nothing is being done to a runner, whatever went wrong: it has a
/// service if and only if it is meant to run.
async fn check_rest(machine: &Machine, daemon: &Daemon, how: &str) {
    let runner = daemon.runner();
    let runs = runner.state().rec() == Rec::Running;
    assert_eq!(runner.settings.run == Run::Running, runs, "{how}");
    assert_eq!(machine.runs().await, runs, "{how}: {runner:?}");
    assert_eq!(machine.fake.service(&web()).is_some(), runs, "{how}");
    let stored = daemon.services.0.runners.store().runners().await.unwrap();
    assert_eq!(stored, [runner], "{how}");
    let free = daemon.operations.claims().take(&stored_subject(), None);
    assert!(free.is_ok(), "{how}");
}

fn stored_subject() -> Subject {
    subject(&RunnerName::parse("web").unwrap())
}

#[tokio::test]
async fn run_30_run_31_run_33_a_service_runs_the_shim_as_the_account_with_a_clean_environment() {
    let (machine, _daemon) = machine_with_runner(Run::Running).await;
    let service = machine.fake.service(&web()).unwrap();
    assert_eq!(service.user, "ci");
    assert_eq!(service.program, std::path::Path::new("/pretend/fartlek"));
    assert_eq!(service.args, ["shim", "web"]);
    let data = machine.dir.path().join("data");
    assert_eq!(service.working_dir, data.join("runners/web"));
    assert_eq!(service.output, data.join("logs/web/service.log"));
    // All of it, so nothing is there that this process or its caller had.
    let env: Vec<_> = service.env.iter().collect();
    let home = machine.dir.path().join("homes/ci");
    let log = data.join("logs/web");
    let listed = "A,HOME,LANG,LOGNAME,PATH,SHELL,TMPDIR,USER";
    let path = "/opt/homebrew/bin:/opt/homebrew/sbin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin";
    let expected = [
        ("A", "1"),
        ("FARTLEK_RUNNER_ENV", listed),
        ("FARTLEK_RUNNER_LOG", log.to_str().unwrap()),
        ("HOME", home.to_str().unwrap()),
        ("LANG", "en_US.UTF-8"),
        ("LOGNAME", "ci"),
        ("PATH", path),
        ("SHELL", "/bin/zsh"),
        ("TMPDIR", "/tmp"),
        ("USER", "ci"),
    ];
    assert_eq!(env, expected);
}

#[tokio::test]
async fn run_70_run_74_a_log_is_the_account_s_to_write_in_a_directory_that_is_not() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    let logs = machine.dir.path().join("data/logs");
    let log = logs.join("web");
    let mode = |path: &std::path::Path| fs::symlink_metadata(path).unwrap().permissions().mode();
    let own = |path: &std::path::Path| fs::metadata(path).unwrap().uid();
    for dir in [&logs, &log] {
        assert_eq!(mode(dir) & 0o7777, 0o711);
        assert_eq!(own(dir), ProcessIds::current().uid);
    }
    let files = || fs::read_dir(&log).unwrap().map(|file| file.unwrap().path());
    assert_eq!(files().count(), 5);
    for file in files() {
        assert_eq!(mode(&file) & 0o7777, 0o600);
        fs::write(file, "a line").unwrap();
    }
    fs::write(log.join("service.log"), "from before").unwrap();
    daemon.change_and_wait(STOP_NOW).await;
    daemon.change_and_wait(Change::Start).await;
    // The log goes on, and what the service manager wrote begins again.
    assert_eq!(files().count(), 5);
    for file in files() {
        assert_eq!(fs::read(file).unwrap(), b"a line");
    }
}

#[tokio::test]
async fn run_3_a_changed_variable_is_there_after_the_next_start() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    let mut runner = daemon.runner();
    let name = EnvName::parse("A").unwrap();
    runner.settings.env.insert(name, "2".to_owned());
    daemon.put(runner).await;
    let value = || {
        let service = machine.fake.service(&web()).unwrap();
        service.env.get("A").unwrap().to_owned()
    };
    // Starting one that runs changes nothing.
    let again = daemon.change_and_wait(Change::Start).await;
    assert_eq!(again.state, OperationState::Succeeded);
    assert_eq!(value(), "1");
    daemon.change_and_wait(STOP_NOW).await;
    daemon.change_and_wait(Change::Start).await;
    assert_eq!(value(), "2");
}

#[tokio::test]
async fn run_30_run_44_starting_and_stopping_twice_is_the_same_as_once() {
    let (machine, daemon) = machine_with_runner(Run::Stopped).await;
    check_rest(&machine, &daemon, "added").await;
    for change in changes() {
        for time in 1..=2 {
            let ended = daemon.change_and_wait(change).await;
            assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
            assert_eq!(machine.runs().await, runs_after(change));
            check_rest(&machine, &daemon, &format!("{change:?} {time}")).await;
        }
    }
}

/// Fails every call that starting and stopping make of the operating system.
#[tokio::test]
async fn run_44_whichever_call_fails_a_runner_is_as_it_was_or_as_it_should_be() {
    for change in changes() {
        for when in [At::Before, At::After] {
            let mut failures = 0;
            for calls in 0.. {
                let how = format!("{change:?}, {when:?} call {calls}");
                let before = match change {
                    Change::Start => Run::Stopped,
                    Change::Stop(_) | Change::Restart(_) => Run::Running,
                };
                let (machine, daemon) = machine_with_runner(before).await;
                machine.fake.fail_after_calls(calls, when);
                let ended = daemon.change_and_wait(change).await;
                let worked = ended.state == OperationState::Succeeded;
                assert_eq!(worked, machine.fake.forget_countdown(), "{how}: {ended:?}");
                if !matches!(change, Change::Restart(_)) {
                    assert_eq!(daemon.runner().settings.run == before, !worked, "{how}");
                }
                if change != Change::Start && !worked {
                    // Nobody knows whether it took effect. The runner is meant to run, so the
                    // next look sees to that.
                    daemon.look().await;
                }
                check_rest(&machine, &daemon, &how).await;
                if worked {
                    break;
                }
                failures += 1;
                // Trying again works.
                daemon.change_and_wait(change).await;
                assert_eq!(machine.runs().await, runs_after(change), "{how}");
                check_rest(&machine, &daemon, &how).await;
            }
            let least = match change {
                Change::Start => 3,
                Change::Stop(_) => 1,
                Change::Restart(_) => 4,
            };
            assert!(failures >= least, "{change:?}, {when:?}: {failures}");
        }
    }
}

/// The model's `Crash`, with a service that was made just before the daemon died, or not.
#[tokio::test]
async fn run_44_dmn_42_wherever_the_daemon_dies_the_next_one_finishes_it() {
    for change in changes() {
        for when in [At::Before, At::After] {
            for calls in 0.. {
                let how = format!("{change:?}, {when:?} call {calls}");
                let before = match change {
                    Change::Start => Run::Stopped,
                    Change::Stop(_) | Change::Restart(_) => Run::Running,
                };
                let (machine, daemon) = machine_with_runner(before).await;
                let reached = machine.fake.hang_after_calls(calls, when);
                let id = daemon.change(change).await.unwrap();
                tokio::select! {
                    _ = reached => {}
                    _ = daemon.end(id) => {
                        assert!(calls > 0, "{how}");
                        break;
                    }
                }
                daemon.die().await;
                let daemon = machine.daemon().await;
                let ended = daemon.end(id).await;
                assert_eq!(ended.state, OperationState::Succeeded, "{how}: {ended:?}");
                assert_eq!(machine.runs().await, runs_after(change), "{how}");
                // The model's `OneService`: one that is there is used, and not made again.
                assert_eq!(
                    machine
                        .fake
                        .platform()
                        .supervisor
                        .list()
                        .await
                        .unwrap()
                        .len(),
                    usize::from(runs_after(change)),
                    "{how}"
                );
                check_rest(&machine, &daemon, &how).await;
            }
        }
    }
}

#[tokio::test]
async fn dmn_41_a_runner_that_is_not_ready_is_neither_started_nor_stopped() {
    let (machine, daemon) = machine_with_runner(Run::Stopped).await;
    let absent = daemon
        .services
        .change(&daemon.operations, "absent", Change::Start, nick());
    assert!(matches!(absent.await, Err(Problem::NoSuchRunner)));

    let claim = daemon
        .operations
        .claims()
        .take(&stored_subject(), Some(7))
        .unwrap();
    let busy = daemon.change(Change::Start).await;
    assert!(matches!(busy, Err(Problem::Busy(Some(7)))), "{busy:?}");
    drop(claim);

    let lost = State::Failed {
        reason: Failed::RegistrationLost,
        why: "GitHub forgot it".to_owned(),
    };
    for (state, command) in [
        (lost, "fartlek repair web"),
        (State::Removing, "fartlek rm web"),
    ] {
        let mut runner = daemon.runner();
        runner.enter(state, SystemTime::now());
        daemon.put(runner).await;
        for change in [Change::Start, STOP_NOW] {
            let Err(Problem::NotReady { next, .. }) = daemon.change(change).await else {
                panic!("it was not refused");
            };
            assert!(next.contains(command), "{next}");
        }
    }
    assert!(machine.fake.service(&web()).is_none());
}

#[tokio::test]
async fn run_42_a_runner_without_its_files_is_not_started() {
    let (machine, daemon) = machine_with_runner(Run::Stopped).await;
    fs::remove_dir_all(machine.dir.path().join("data/runners/web")).unwrap();
    let ended = daemon.change_and_wait(Change::Start).await;
    let failure = ended.failure.unwrap();
    assert!(failure.next.contains("`fartlek repair web`"), "{failure:?}");
    check_rest(&machine, &daemon, "no files").await;
}

/// Kills the runner's process as often as it is started, and lets the time pass after which the
/// service manager starts it again.
async fn die(machine: &Machine, daemon: &Daemon, times: u32) {
    for _ in 0..times {
        assert!(machine.fake.kill_service(&web()));
        daemon.look().await;
        tokio::time::advance(RESTART_DELAY).await;
    }
}

#[tokio::test(start_paused = true)]
async fn run_35_a_runner_that_keeps_dying_is_given_up_on_and_can_be_started_again() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    die(&machine, &daemon, TOO_OFTEN - 1).await;
    assert_eq!(daemon.state(), State::Starting);
    die(&machine, &daemon, 1).await;
    let (reason, why) = daemon.failed();
    assert_eq!(reason, Failed::KeepsDying);
    assert_eq!(why, "GitHub's runner ended 5 times within 10 minutes");
    assert_eq!(machine.fake.service(&web()), None);
    let way_out = daemon.runner().way_out();
    assert_eq!(way_out.command, "fartlek start web");

    let ended = daemon.change_and_wait(Change::Start).await;
    assert_eq!(ended.state, OperationState::Succeeded);
    // It starts from nothing.
    die(&machine, &daemon, TOO_OFTEN - 1).await;
    assert_eq!(daemon.state(), State::Starting);
    check_rest(&machine, &daemon, "started again").await;
}

#[tokio::test(start_paused = true)]
async fn run_35_a_runner_that_dies_now_and_then_goes_on() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    for _ in 0..TOO_OFTEN * 3 {
        die(&machine, &daemon, 1).await;
        tokio::time::advance(Duration::from_secs(150)).await;
    }
    assert_eq!(daemon.state(), State::Starting);
    check_rest(&machine, &daemon, "now and then").await;
}

/// The daemon looks by itself, and it does not count again what an earlier one counted.
#[tokio::test(start_paused = true)]
async fn run_35_dmn_6_a_new_daemon_goes_on_looking_after_a_runner() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    die(&machine, &daemon, TOO_OFTEN - 1).await;
    daemon.die().await;
    assert!(
        machine.runs().await,
        "the runner does not depend on the daemon"
    );

    let daemon = machine.daemon().await;
    daemon.services.keep_looking(&daemon.operations);
    tokio::time::sleep(LOOK_EVERY * 2).await;
    for deaths in 1..=TOO_OFTEN {
        assert_eq!(daemon.state(), State::Starting, "{deaths}");
        assert!(machine.fake.kill_service(&web()));
        tokio::time::sleep(RESTART_DELAY + LOOK_EVERY).await;
    }
    assert_eq!(daemon.failed().0, Failed::KeepsDying);
}

/// Whether the user goes before the runner is started or while it runs.
#[tokio::test]
async fn run_36_run_6_a_runner_without_its_user_is_blocked_until_the_user_is_back() {
    let missing = State::Blocked(Blocked::AccountMissing);
    for before in [Run::Stopped, Run::Running] {
        let (machine, daemon) = machine_with_runner(before).await;
        machine.fake.remove_user("ci");
        if before == Run::Stopped {
            let ended = daemon.change_and_wait(Change::Start).await;
            assert_eq!(ended.state, OperationState::Succeeded, "it is no error");
        }
        daemon.look_at_accounts(&machine).await;
        daemon.look().await;
        assert_eq!(daemon.state(), missing);
        assert_eq!(daemon.runner().settings.run, Run::Running);
        assert_eq!(machine.fake.service(&web()), None);

        machine.fake.add_user("ci");
        daemon.look_at_accounts(&machine).await;
        daemon.look().await;
        assert_eq!(daemon.state(), State::Starting);
        check_rest(&machine, &daemon, "the user is back").await;

        // One that was told to stop meanwhile does not come back.
        machine.fake.remove_user("ci");
        daemon.look_at_accounts(&machine).await;
        daemon.change_and_wait(STOP_NOW).await;
        machine.fake.add_user("ci");
        daemon.look_at_accounts(&machine).await;
        daemon.look().await;
        assert_eq!(daemon.state(), State::Stopped);
        check_rest(&machine, &daemon, "it was stopped").await;
    }
}

/// Nothing blocks a runner for this reason yet (F-041), so it is put in that state here.
#[tokio::test]
async fn run_36_starting_a_runner_without_its_storage_succeeds_and_leaves_it_blocked() {
    let (machine, daemon) = machine_with_runner(Run::Stopped).await;
    let blocked = State::Blocked(Blocked::StorageUnavailable);
    let mut runner = daemon.runner();
    runner.settings.run = Run::Running;
    runner.enter(blocked.clone(), SystemTime::now());
    daemon.put(runner).await;
    let ended = daemon.change_and_wait(Change::Start).await;
    assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
    daemon.look().await;
    assert_eq!(daemon.state(), blocked);
    assert_eq!(machine.fake.service(&web()), None);
}

#[tokio::test]
async fn run_31_nothing_runs_as_a_user_who_got_too_many_rights() {
    let (machine, daemon) = machine_with_runner(Run::Stopped).await;
    let mut users = machine.fake.users().into_iter();
    let ci = users.find(|user| user.name == "ci").unwrap();
    machine.fake.put_user(User { uid: 0, ..ci });
    let ended = daemon.change_and_wait(Change::Start).await;
    assert_eq!(ended.state, OperationState::Failed);
    check_rest(&machine, &daemon, "it is root").await;
}

#[tokio::test]
async fn run_45_a_runner_that_something_else_is_changing_is_left_for_later() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    machine.fake.remove_user("ci");
    daemon.look_at_accounts(&machine).await;
    let claim = daemon
        .operations
        .claims()
        .take(&stored_subject(), Some(7))
        .unwrap();
    daemon.look().await;
    assert!(machine.runs().await);
    drop(claim);
    daemon.look().await;
    assert!(!machine.runs().await);
}

#[test]
fn dmn_42_what_was_asked_for_can_be_read_back() {
    let web = RunnerName::parse("web").unwrap();
    for change in changes() {
        let request = change.request(&web);
        let (name, again) = Change::read(change.kind(), &request).unwrap();
        assert_eq!(name, web);
        assert_eq!(
            (again.kind(), again.request(&web)),
            (change.kind(), request)
        );
        assert_eq!(again.wait().is_some(), change.wait().is_some());
    }
    for kind in KINDS {
        for wrong in ["", "{}", "../web", r#"{"name":"../web"}"#] {
            assert!(Change::read(kind, wrong).is_none(), "{kind} {wrong}");
        }
    }
}
