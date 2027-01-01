//! The model's reconciler against the real code. `RecLost` needs a runner that says that GitHub has
//! dropped it, so it is tried where that is, in `adding/repairing.rs`.

use std::os::unix::fs::symlink;
use std::time::{Duration, SystemTime};

use fartlek_core::account::{AccountName, SearchPath};
use fartlek_core::runner::{Blocked, EnvName, Failed, JobResult, Run, State};
use fartlek_platform::fake::When as At;
use fartlek_platform::{RESTART_DELAY, ServiceName, ServiceSpec};

use super::*;
use crate::adding::tests::{Daemon, Machine, app, files_in, machine, web};
use crate::listening::tests::{busy, heard, line, started};
use crate::removing::tests::machine_with_runner;
use crate::running::{Change, When};

/// What runners' services are called on the pretend machine, which is a Mac (RUN-30).
const PREFIX: &str = "tech.nickjones.fartlek.runner.";

impl Machine {
    /// Removes the runner's service behind the daemon's back.
    async fn lose_service(&self) {
        let supervisor = self.fake.platform().supervisor;
        supervisor.remove(&web()).await.unwrap();
    }

    /// What a service of this runner would be.
    fn like(&self, name: &str) -> ServiceSpec {
        ServiceSpec {
            name: name.parse().unwrap(),
            user: "ci".to_owned(),
            session: None,
            program: "/pretend/fartlek".into(),
            args: vec!["shim".into(), name.into()],
            env: Default::default(),
            working_dir: self.dir.path().to_owned(),
            output: self.dir.path().join("output"),
        }
    }

    /// Makes a service that no runner has, behind the daemon's back.
    async fn make_stray(&self, name: &str) {
        let supervisor = self.fake.platform().supervisor;
        supervisor.create(self.like(name)).await.unwrap();
        supervisor.start(&name.parse().unwrap()).await.unwrap();
    }

    async fn services(&self) -> Vec<ServiceName> {
        self.fake.platform().supervisor.list().await.unwrap()
    }
}

fn name(name: &str) -> RunnerName {
    RunnerName::parse(name).unwrap()
}

async fn put_in(daemon: &Daemon, state: State) {
    let mut runner = daemon.runner();
    runner.enter(state, SystemTime::now());
    daemon.put(runner).await;
}

fn failed(reason: Failed) -> State {
    State::Failed {
        reason,
        why: "it broke".to_owned(),
    }
}

/// Every state there is, with a service and without. What comes of each is what the model's
/// `RecStart` and `RecStopStray` say, and nothing happens where neither of them can.
#[tokio::test]
async fn run_40_the_cases_are_the_model_s() {
    let model = include_str!("../../../../../../specs/runners/lifecycle.tla");
    let reconciler = "Reconcile == RecStart \\/ RecStopStray \\/ RecLost";
    assert!(model.contains(reconciler));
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
        for has_service in [true, false] {
            let how = format!("{state:?}, service: {has_service}");
            let (machine, daemon) = machine_with_runner(Run::Running).await;
            if !has_service {
                machine.lose_service().await;
            }
            put_in(&daemon, state.clone()).await;
            daemon.look().await;
            // Its storage is there (STO-23), and it needs no desktop (GUI-2), so neither blocks it.
            let clears = [Blocked::StorageUnavailable, Blocked::SessionRequired];
            let clears = clears.map(State::Blocked).contains(&state);
            // The service of a Linux runner that waits for a machine goes on (LNX-35).
            let blocked = matches!(state, State::Blocked(by) if !by.goes_on()) && !clears;
            let starts = clears || state.rec() == Rec::Running && !blocked && !has_service;
            let expected = match state.rec() {
                // An operation is doing that, or the next one will.
                Rec::Adding | Rec::Removing => has_service,
                // The model knows nothing that blocks a runner. One that is blocked has no service,
                // except for what its service itself says.
                Rec::Running => !blocked,
                Rec::Stopped | Rec::Failed => false,
            };
            assert_eq!(machine.runs().await, expected, "{how}");
            assert_eq!(machine.fake.service(&web()).is_some(), expected, "{how}");
            let state = if starts { &State::Starting } else { &state };
            assert_eq!(daemon.runner().state(), state, "{how}");
        }
    }
}

#[tokio::test]
async fn run_40_a_runner_whose_service_was_removed_is_started_again_and_its_job_is_over() {
    let mut web = heard().await;
    web.hear(line("Listening for Jobs") + &started("a")).await;
    assert_eq!(*web.daemon.runner().state(), busy("a"));
    web.machine.lose_service().await;
    web.daemon.look().await;
    assert!(web.machine.runs().await);
    assert_eq!(*web.daemon.runner().state(), State::Starting);
    let unknown = ("a".to_owned(), Some(JobResult::Unknown));
    assert_eq!(web.jobs().await, [unknown]);
    // What it printed before is not taken for what it does now.
    assert_eq!(web.listen().await, State::Starting);
    assert_eq!(web.hear(line("Listening for Jobs")).await, State::Idle);
}

/// The time passes by itself when nothing else is left to do, so this does not depend on how fast
/// anything is.
#[tokio::test(start_paused = true)]
async fn run_40_it_looks_at_once_and_every_5_seconds_after_that() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    machine.lose_service().await;
    let started = tokio::time::Instant::now();
    daemon.services.keep_looking(&daemon.operations);
    for expected in [0, 5, 10] {
        while !machine.runs().await {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let after = started.elapsed();
        let expected = Duration::from_secs(expected);
        assert!(after >= expected && after < expected + Duration::from_secs(1));
        // Not in the middle of the look that has just started it.
        tokio::time::sleep(Duration::from_secs(1)).await;
        machine.lose_service().await;
    }
}

/// Its service is still there, and somebody has stopped it.
#[tokio::test]
async fn run_40_a_runner_whose_service_was_stopped_is_started_again() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    put_in(&daemon, State::Idle).await;
    let supervisor = machine.fake.platform().supervisor;
    supervisor.stop(&web()).await.unwrap();
    daemon.look().await;
    assert!(machine.runs().await);
    assert_eq!(*daemon.runner().state(), State::Starting);
}

/// The service manager starts what it was given. Fartlek makes a service from what is set by then,
/// whoever asks for it.
#[tokio::test(start_paused = true)]
async fn run_3_acc_30_what_was_changed_waits_until_fartlek_starts_the_runner() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    let has = || {
        let service = machine.fake.service(&web()).unwrap();
        let value = |name| service.env.get(name).unwrap().to_owned();
        (value("A"), value("PATH"))
    };
    let was = has();
    let mut runner = daemon.runner();
    runner
        .settings
        .env
        .insert(EnvName::parse("A").unwrap(), "2".into());
    daemon.put(runner).await;
    let path = SearchPath::parse("/opt/tools").unwrap();
    let ci = AccountName::parse("ci").unwrap();
    daemon.operations.hub().set_account_path(&ci, Some(path));

    // It dies, and the service manager starts it again.
    assert!(machine.fake.kill_service(&web()));
    daemon.look().await;
    tokio::time::advance(RESTART_DELAY).await;
    daemon.look().await;
    assert!(machine.runs().await);
    assert_eq!(has(), was);

    machine.lose_service().await;
    daemon.look().await;
    assert_eq!(has(), ("2".to_owned(), "/opt/tools".to_owned()));
}

#[tokio::test]
async fn run_40_a_service_with_no_runner_is_removed() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    let before = daemon.runner();
    machine.make_stray("ghost").await;
    daemon.look().await;
    assert_eq!(machine.services().await, [web()]);
    assert_eq!(daemon.operations.hub().runners().len(), 1);
    assert_eq!(daemon.runner(), before);
    // A runner can have that name now.
    assert!(daemon.operations.claims().is_free(&subject(&name("ghost"))));
}

/// Some are other people's. One is the daemon's own, which begins almost like a runner's.
#[tokio::test]
async fn run_43_a_service_that_is_no_runner_s_is_left_alone() {
    let (machine, daemon) = machine_with_runner(Run::Stopped).await;
    let labels = [
        "com.example.web".to_owned(),
        "web".to_owned(),
        "tech.nickjones.fartlek.daemon".to_owned(),
        "tech.nickjones.fartlek.runners.ghost".to_owned(),
        format!("com.example.{PREFIX}ghost"),
        // No runner can be called that.
        format!("{PREFIX}Not a runner"),
    ];
    let theirs = machine.like("web");
    for label in &labels {
        machine.fake.plant_service(label, theirs.clone());
    }
    // This one is, so the test would notice if nothing were ever removed.
    let ours = format!("{PREFIX}ghost");
    machine.fake.plant_service(&ours, machine.like("ghost"));
    assert_eq!(machine.services().await, ["ghost".parse().unwrap()]);

    daemon.look().await;
    daemon.change_and_wait(Change::Start).await;
    daemon.look().await;
    daemon.change_and_wait(Change::Stop(When::Now)).await;
    daemon.look().await;
    daemon.remove(&machine).await;
    daemon.look().await;

    assert_eq!(machine.fake.running_service(&ours), None);
    assert_eq!(machine.services().await, []);
    for label in &labels {
        let now = machine.fake.running_service(label);
        assert_eq!(now.as_ref(), Some(&theirs), "{label}");
    }
}

#[tokio::test]
async fn run_43_run_46_a_directory_of_no_runner_is_said_once_and_left_as_it_is() {
    let (machine, daemon) = machine_with_runner(Run::Stopped).await;
    let runners = machine.dir.path().join("data/runners");
    let ghost = runners.join("ghost");
    fs::create_dir(&ghost).unwrap();
    fs::write(ghost.join("work"), "").unwrap();
    // Neither of these can be a runner's.
    fs::create_dir(runners.join("Not a runner")).unwrap();
    symlink(&ghost, runners.join("link")).unwrap();
    fs::write(runners.join("file"), "").unwrap();
    let before = files_in(&runners);
    let said = || {
        let said = daemon.services.said();
        said.orphans.iter().cloned().collect::<Vec<_>>()
    };
    // Something may be about to add one by that name.
    let claims = daemon.operations.claims();
    let claim = claims.take(&subject(&name("ghost")), Some(7)).unwrap();
    daemon.look().await;
    assert_eq!(said(), []);
    drop(claim);
    for _ in 0..2 {
        daemon.look().await;
        assert_eq!(said(), [name("ghost")]);
    }
    // The next daemon says it again.
    daemon.die().await;
    let daemon = machine.daemon().await;
    let said = || {
        let said = daemon.services.said();
        said.orphans.iter().cloned().collect::<Vec<_>>()
    };
    assert_eq!(said(), []);
    daemon.look().await;
    assert_eq!(said(), [name("ghost")]);
    assert_eq!(files_in(&runners), before);
    fs::remove_dir_all(&ghost).unwrap();
    daemon.look().await;
    assert_eq!(said(), []);
}

/// A service that is missing, one that is too many, and a registration that is gone. For none of
/// them is GitHub asked, or any program run that could.
#[tokio::test]
async fn run_41_run_47_reconciling_does_nothing_at_github() {
    for state in [State::Idle, State::Stopped] {
        let (machine, daemon) = machine_with_runner(Run::Running).await;
        machine.make_stray("ghost").await;
        if state == State::Idle {
            machine.lose_service().await;
        }
        put_in(&daemon, state.clone()).await;
        for file in [".runner", ".credentials"] {
            fs::remove_file(machine.runner_dir().join(file)).unwrap();
        }
        let (asked, ran) = (machine.github.asked(), machine.fake.ran());
        for _ in 0..3 {
            daemon.look().await;
        }
        assert_eq!(machine.runs().await, state == State::Idle);
        assert_eq!(machine.github.asked(), asked);
        assert_eq!(machine.fake.ran(), ran);
        assert_eq!(machine.github.runner_names(&app()), ["web"]);
        assert_eq!(daemon.runner().registrations, 1);
    }
}

/// Something is done to a runner, and gets no further. Whatever there is by then, the reconciler
/// leaves it as it is.
#[tokio::test]
async fn run_45_a_runner_that_an_operation_is_changing_is_not_reconciled() {
    for (before, change) in [
        (Run::Stopped, Change::Start),
        (Run::Running, Change::Stop(When::Now)),
        (Run::Running, Change::Restart(When::Now)),
    ] {
        for when in [At::Before, At::After] {
            let mut looked = 0;
            for calls in 0.. {
                let how = format!("{change:?}, {when:?} call {calls}");
                let (machine, daemon) = machine_with_runner(before).await;
                let reached = machine.fake.hang_after_calls(calls, when);
                let id = daemon.change(change).await.unwrap();
                tokio::select! {
                    _ = reached => {}
                    _ = daemon.end(id) => break,
                }
                let now = async || {
                    let service = machine.fake.service(&web());
                    (daemon.runner(), service, machine.runs().await)
                };
                let was = now().await;
                daemon.look().await;
                assert_eq!(now().await, was, "{how}");
                looked += 1;
            }
            assert!(looked > 0, "{change:?}, {when:?}");
        }
    }
}

/// The same for a service with no runner, whose name somebody is using for a new one.
#[tokio::test]
async fn run_45_a_stray_is_left_while_something_has_a_claim_on_its_name() {
    let machine = machine().await;
    let daemon = machine.daemon().await;
    machine.make_stray("ghost").await;
    let claims = daemon.operations.claims();
    let claim = claims.take(&subject(&name("ghost")), Some(7)).unwrap();
    daemon.look().await;
    assert_eq!(machine.services().await.len(), 1);
    drop(claim);
    daemon.look().await;
    assert_eq!(machine.services().await, []);
}

/// Fails each call that reconciling makes of the operating system, or ends the daemon there. The
/// next look, or the next daemon's first, puts it right: the model's `Crash` and `Restart`.
#[tokio::test]
async fn run_40_run_44_dmn_7_whatever_interrupts_it_the_next_look_finishes_it() {
    for dies in [false, true] {
        for when in [At::Before, At::After] {
            let mut interrupted = 0;
            for calls in 0.. {
                let how = format!("dies: {dies}, {when:?} call {calls}");
                let (machine, mut daemon) = machine_with_runner(Run::Running).await;
                put_in(&daemon, State::Idle).await;
                machine.lose_service().await;
                machine.make_stray("ghost").await;
                let untouched = if dies {
                    let reached = machine.fake.hang_after_calls(calls, when);
                    let untouched = tokio::select! {
                        _ = reached => false,
                        () = daemon.look() => true,
                    };
                    machine.fake.forget_countdown();
                    daemon.die().await;
                    daemon = machine.daemon().await;
                    untouched
                } else {
                    machine.fake.fail_after_calls(calls, when);
                    daemon.look().await;
                    machine.fake.forget_countdown()
                };
                if !untouched {
                    daemon.look().await;
                }
                assert!(machine.runs().await, "{how}");
                // The model's `OneService`.
                assert_eq!(machine.services().await, [web()], "{how}");
                assert_eq!(*daemon.runner().state(), State::Starting, "{how}");
                let claims = daemon.operations.claims();
                for name in ["web", "ghost"] {
                    assert!(claims.is_free(&subject(&self::name(name))), "{how}");
                }
                if untouched {
                    break;
                }
                interrupted += 1;
            }
            // Listing, removing, looking, making and starting are calls of their own.
            assert!(interrupted >= 5, "only {interrupted}");
        }
    }
}

/// The runners that a new pretend machine has to look at are only records.
#[tokio::test]
async fn run_40_a_runner_that_was_never_installed_is_not_given_anything() {
    let machine = machine().await;
    let daemon = machine.daemon().await;
    let mut runners = fartlek_core::pretend::runners(SystemTime::now()).unwrap();
    // The others' account is not on this machine.
    runners.retain(|runner| runner.identity().account().as_str() == "ci");
    let states: Vec<_> = runners.iter().map(|runner| runner.state().name()).collect();
    assert_eq!(states, ["failed", "busy", "idle", "stopped", "idle"]);
    for runner in &runners {
        let runners = &daemon.services.0.runners;
        runners.record(runner.clone()).await.unwrap();
    }
    for _ in 0..2 {
        daemon.look().await;
    }
    let now = daemon.operations.hub().runners();
    let now: Vec<_> = now.iter().map(|runner| (**runner).clone()).collect();
    assert_eq!(now, runners);
    assert_eq!(machine.services().await, []);
    for dir in ["runners", "logs"] {
        let dir = machine.dir.path().join("data").join(dir);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0, "{dir:?}");
    }
}

/// It does this every few seconds for as long as the daemon runs.
#[tokio::test]
async fn run_40_when_nothing_is_wrong_it_only_looks() {
    // How many calls of the operating system it takes for a runner in each state.
    for (state, calls) in [(State::Stopped, 1), (State::Starting, 2), (State::Idle, 3)] {
        let run = match state {
            State::Stopped => Run::Stopped,
            _ => Run::Running,
        };
        let (machine, daemon) = machine_with_runner(run).await;
        put_in(&daemon, state.clone()).await;
        let mut changes = daemon.operations.hub().subscribe().changes;
        machine.fake.fail_after_calls(calls, At::Before);
        daemon.look().await;
        assert!(machine.fake.forget_countdown(), "{state:?}");
        assert!(changes.try_recv().is_err(), "{state:?}");
    }
}

/// The same with launchd. It makes services in the system's domain,
/// so it has to be root, and the machine has to be one that is thrown away. The runner is a script
/// that waits, and `nobody` is who it runs as.
#[cfg(target_os = "macos")]
#[tokio::test]
#[ignore = "changes the machine"]
async fn destructive_dmn_7_run_40_run_43_launchd_is_made_to_match_the_store() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    use fartlek_core::account::{Account, AccountKind, AccountName, UserName};
    use fartlek_core::runner::{Identity, Mark, Runner};
    use fartlek_platform::fake::FakePlatform;
    use fartlek_platform::{ServiceState, native};
    use fartlek_store::Store;

    use crate::hub::Hub;
    use crate::linux::Linux;
    use crate::runners::Runners;
    use crate::storage::Storage;

    let allowed = std::env::var("FARTLEK_TEST_DESTRUCTIVE").is_ok_and(|value| value == "1");
    assert!(allowed, "this changes the machine it runs on");
    let launchctl = |args: &[&str]| {
        let status = Command::new("/bin/launchctl").args(args).status();
        status.unwrap().success()
    };

    let dir = tempfile::tempdir_in("/private/tmp").unwrap();
    let open = |path: &Path, mode| {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    };
    open(dir.path(), 0o711);
    let program = dir.path().join("program");
    fs::write(&program, "#!/bin/sh\nexec /bin/sleep 3600\n").unwrap();
    open(&program, 0o755);

    // A runner that is recorded as idle and has a directory, and no service.
    let platform = native();
    let user = platform.accounts.user("nobody").await.unwrap().unwrap();
    let account = Account {
        name: AccountName::parse("nobody").unwrap(),
        kind: AccountKind::Existing,
        user: UserName::parse("nobody").unwrap(),
        path: None,
    };
    let state = dir.path().join("state");
    fs::create_dir(&state).unwrap();
    let store = Store::open(&state).await.unwrap();
    store.add_account(&account, false).await.unwrap();
    let runners = fartlek_core::pretend::runners(SystemTime::now()).unwrap();
    let web = runners.into_iter().find(|web| web.name().as_str() == "web");
    let web = web.unwrap();
    let identity = Identity::new(
        web.name().clone(),
        web.identity().target().clone(),
        account.name.clone(),
        None,
        None,
    );
    let now = SystemTime::now();
    let settings = web.settings.clone();
    let mut web = Runner::new(
        identity.unwrap(),
        Mark::new(1),
        settings,
        State::Idle,
        now,
        1,
    );
    web.uid = Some(user.uid);
    let hub = Hub::new(store.accounts().await.unwrap(), vec![]);
    let runners = Runners::new(store.clone(), hub.clone());
    runners.record(web).await.unwrap();
    // Which volume that is on says a pretend machine. It does not matter here.
    let volumes = FakePlatform::new(dir.path()).unwrap().platform().volumes;
    let storage = Storage::open(&store, &volumes, &dir.path().join("data")).await;
    let storage = storage.unwrap();
    let runner_dir = dir.path().join("data/runners/web");
    let given = platform.directories.give(&runner_dir, &user).await;
    given.unwrap();

    // Another program's service, and one of a runner that nobody knows.
    let theirs = "com.example.fartlek-test";
    let plist = dir.path().join("theirs.plist");
    let text = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\
         <key>Label</key><string>{theirs}</string>\
         <key>ProgramArguments</key><array><string>/bin/sleep</string><string>3600</string></array>\
         <key>RunAtLoad</key><true/></dict></plist>\n"
    );
    fs::write(&plist, text).unwrap();
    assert!(launchctl(&["bootstrap", "system", plist.to_str().unwrap()]));
    let supervisor = platform.supervisor.clone();
    let output = dir.path().join("ghost.log");
    let given = platform.directories.give_file(&output, "nobody").await;
    given.unwrap();
    let ghost = ServiceSpec {
        name: "ghost".parse().unwrap(),
        user: "nobody".to_owned(),
        session: None,
        program: program.clone(),
        args: vec![],
        env: Default::default(),
        working_dir: "/".into(),
        output,
    };
    supervisor.create(ghost).await.unwrap();

    let kind = platform.hardware.kind().unwrap();
    let started_in = dir.path().join("services");
    let linux = Linux::new(
        platform.clone(),
        hub.clone(),
        storage.clone(),
        None,
        started_in.clone(),
    );
    let services = Services::new(runners, platform, kind, storage, linux, program, started_in);
    let operations = Operations::resume(store, hub, &services.kinds()).await;
    let operations = operations.unwrap();
    let service = self::web();
    let ours = format!("system/{PREFIX}web");
    // The first look makes the service. The second finds that launchd was told to forget it.
    for _ in 0..2 {
        services.look(&operations).await;
        assert_eq!(supervisor.list().await.unwrap(), [self::web()]);
        let given_up = tokio::time::Instant::now() + Duration::from_secs(20);
        while supervisor.inspect(&service).await.unwrap().unwrap().state != ServiceState::Running {
            let is_early = tokio::time::Instant::now() < given_up;
            assert!(
                is_early,
                "{:?}",
                Command::new("/bin/launchctl")
                    .args(["print", &ours])
                    .output()
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(launchctl(&["print", &format!("system/{theirs}")]));
        assert!(launchctl(&["bootout", &ours]));
    }
    services.look(&operations).await;
    supervisor.remove(&service).await.unwrap();
    assert!(launchctl(&["bootout", &format!("system/{theirs}")]));
}
