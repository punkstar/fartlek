//! Linux runners in the daemon, with a service manager that starts nothing. What their machines do is
//! in `machine/tests.rs`, and what the key keeper does is in `keeper/tests.rs`.

use std::time::{Duration, SystemTime};

use fartlek_core::account::{AccountName, ManagedState};
use fartlek_core::operation::{Operation, OperationState};
use fartlek_core::runner::{GIB, Identity, Run, Settings, State};
use fartlek_core::{Secret, Target};
use fartlek_platform::fake::{Call, When as At};
use fartlek_platform::{ServiceName, ServiceSpec};
use serde_json::json;

use super::*;
use crate::adding::tests::{Daemon, Machine, app, machine, nick};
use crate::machine::{ENV_IN, PLAN_IN};
use crate::removing::Removal;
use crate::runners::new_mark;
use crate::running::{Change, When};

const USER: &str = "_fartlek-linux-scan";

fn scan() -> ServiceName {
    "scan".parse().unwrap()
}

fn linux_runner(name: &str, run: Run, machine: fartlek_core::runner::Machine) -> Runner {
    let name = RunnerName::parse(name).unwrap();
    let identity = Identity::new_linux(name, app(), None, None).unwrap();
    let mut settings = Settings::new(["deep"], [("A", "1")], run).unwrap();
    settings.machine = machine;
    let (mark, now) = (new_mark().unwrap(), SystemTime::now());
    Runner::new(identity, mark, settings, State::Installing, now, 0)
}

fn with_memory(memory: u64) -> fartlek_core::runner::Machine {
    fartlek_core::runner::Machine {
        memory: Some(memory),
        ..Default::default()
    }
}

impl Machine {
    /// Everything that Linux runners need: a connected App and an image.
    fn allow_linux(&self) {
        self.connect_app();
        let image = self.dir.path().join("data/cache/linux/7");
        fs::create_dir_all(&image).unwrap();
        for name in ["kernel", "initrd", "disk"] {
            fs::write(image.join(name), "image").unwrap();
        }
        fs::write(image.with_file_name("current"), "7\n").unwrap();
    }

    fn connect_app(&self) {
        fs::create_dir_all(self.dir.path().join("linux/runners")).unwrap();
        let app = |owner| json!({ "owner": owner, "app": "Iv1" });
        let apps = json!({
            "apps": {
                "pretend-person": app("pretend-person"),
                "pretend-org": app("pretend-org"),
            },
            "mark": "",
            "pretend_github": null,
        });
        fs::write(self.dir.path().join("linux/apps.json"), apps.to_string()).unwrap();
    }

    fn at(&self, path: &str) -> PathBuf {
        self.dir.path().join(path)
    }

    fn service_of_scan(&self) -> ServiceSpec {
        self.fake.service(&scan()).expect("a service")
    }

    /// Nothing of the runner is left anywhere.
    fn assert_no_linux(&self, daemon: &Daemon, how: &str) {
        let hub = daemon.operations.hub();
        assert_eq!(hub.runners(), [], "{how}");
        let account = AccountName::parse("linux-scan").unwrap();
        assert!(hub.account(&account).is_none(), "{how}");
        assert_eq!(self.fake.made_user(USER), None, "{how}");
        assert_eq!(self.fake.service(&scan()), None, "{how}");
        for path in [
            "data/runners/scan",
            "data/homes/linux-scan",
            "data/logs/scan",
            "services/scan.log",
            "services/scan.machine",
            "services/scan.waiting",
        ] {
            assert!(!self.at(path).exists(), "{how}: {path}");
        }
        let allowed = fs::read_dir(self.at("linux/runners")).map_or(0, Iterator::count);
        assert_eq!(allowed, 0, "{how}");
    }
}

impl Daemon {
    async fn add_linux(&self, runner: Runner) -> Result<Operation, Problem> {
        let started = self.linux_adder.start(&self.operations, runner, nick());
        Ok(self.end(started.await?).await)
    }

    fn scan(&self) -> Runner {
        Runner::clone(&self.operations.hub().runner("scan").expect("a runner"))
    }

    async fn remove_scan(&self) -> Operation {
        let removal = Removal {
            registrations: self.scan().registrations,
            now: true,
            mode: fartlek_core::runner::Mode::Confirmed,
            leave_data: false,
        };
        let operations = &self.operations;
        let started = self.remover.start(operations, "scan", removal, nick());
        self.end(started.await.unwrap()).await
    }
}

async fn with_scan() -> (Machine, Daemon) {
    let machine = machine().await;
    machine.allow_linux();
    let daemon = machine.daemon().await;
    let added = daemon.add_linux(linux_runner("scan", Run::Running, Default::default()));
    let added = added.await.unwrap();
    assert_eq!(added.state, OperationState::Succeeded, "{added:?}");
    (machine, daemon)
}

#[tokio::test]
async fn lnx_2_lnx_27_a_linux_runner_has_a_user_of_its_own_that_its_service_runs_as() {
    let (machine, daemon) = with_scan().await;
    let user = machine.fake.made_user(USER).expect("its user");
    let runner = daemon.scan();
    assert_eq!(runner.state(), &State::Starting);
    assert_eq!(runner.uid, Some(user.uid));
    assert!(runner.on_github);
    let owner = machine.fake.owner(&machine.at("data/runners/scan"));
    assert_eq!(owner, Some(user.uid));

    let service = machine.service_of_scan();
    assert_eq!(service.user, USER);
    assert_eq!(service.args, ["machine", "scan"]);
    assert_eq!(service.session, None);
    // Nothing else, and above all nothing of the daemon's own.
    let names: Vec<_> = service.env.iter().map(|(name, _)| name).collect();
    assert_eq!(names, [PLAN_IN, ENV_IN, "RUNNER_FARTLEK_LOG"].sorted());
    let value = |wanted: &str| service.env.iter().find(|(name, _)| *name == wanted);
    assert_eq!(value(ENV_IN).unwrap().1, "{\"A\":\"1\"}");

    // What the key keeper registers its machines as.
    let registered = fs::read_to_string(machine.at(&format!("linux/runners/{}.json", user.uid)));
    let registered: Registered = serde_json::from_str(&registered.unwrap()).unwrap();
    assert_eq!(registered.target, app().to_string());
    assert_eq!(registered.mark, runner.mark().to_string());
    assert_eq!(registered.labels, ["deep"]);
    // Nobody was asked for a token, and GitHub heard nothing.
    assert!(machine.github.runner_names(&app()).is_empty());
}

fn fail(machine: &Machine, call: Call, when: At) {
    match when {
        At::Before => machine.fake.fail_next(call),
        At::After => machine.fake.fail_next_after(call),
    }
}

trait Sorted {
    fn sorted(self) -> Self;
}

impl<const N: usize> Sorted for [&str; N] {
    fn sorted(mut self) -> Self {
        self.sort_unstable();
        self
    }
}

#[tokio::test]
async fn lnx_3_its_machines_get_what_was_asked_for_and_the_rest_by_the_mac() {
    let machine = machine().await;
    machine.allow_linux();
    machine.fake.set_cores(12);
    let daemon = machine.daemon().await;
    let wanted = fartlek_core::runner::Machine {
        cpus: Some(3),
        time_limit: Some(Duration::from_secs(7200)),
        ..Default::default()
    };
    let added = daemon.add_linux(linux_runner("scan", Run::Running, wanted));
    added.await.unwrap();
    let plan = fs::read(machine.at("services/scan.machine")).unwrap();
    let plan: Plan = serde_json::from_slice(&plan).unwrap();
    assert_eq!((plan.cpus, plan.memory), (3, 6 * GIB));
    assert_eq!((plan.disk, plan.time_limit), (60 * GIB, 7200));
    assert_eq!(plan.images, machine.at("data/cache/linux"));
    assert_eq!(plan.work, machine.at("data/runners/scan"));
    // It survives the daemon.
    daemon.die().await;
    let daemon = machine.daemon().await;
    assert_eq!(daemon.scan().settings.machine, wanted);
    assert!(daemon.scan().identity().linux());
}

fn x64_runner(name: &str) -> Runner {
    let runner = linux_runner(name, Run::Running, Default::default());
    let identity = runner.identity().clone().for_arch(Arch::X64).unwrap();
    let (mark, settings) = (runner.mark().clone(), runner.settings.clone());
    Runner::new(
        identity,
        mark,
        settings,
        State::Installing,
        SystemTime::now(),
        0,
    )
}

#[tokio::test]
async fn lnx_60_lnx_65_a_runner_for_x64_is_one_from_its_image_to_its_labels() {
    let (machine, daemon) = with_scan().await;
    let linux = &daemon.linux_adder.linux;
    assert!(!linux.needs_x64(), "nobody fetches what no runner needs");
    daemon.add_linux(x64_runner("intel")).await.unwrap();
    assert!(linux.needs_x64());

    let of = |name: &str| {
        let plan = fs::read(machine.at(&format!("services/{name}.machine"))).unwrap();
        let plan: Plan = serde_json::from_slice(&plan).unwrap();
        let uid = daemon.operations.hub().runner(name).unwrap().uid.unwrap();
        let registered = fs::read(machine.at(&format!("linux/runners/{uid}.json"))).unwrap();
        let registered: Registered = serde_json::from_slice(&registered).unwrap();
        (plan.images, plan.x64, registered.x64)
    };
    let images = |name| machine.at("data/cache").join(name);
    assert_eq!(of("scan"), (images("linux"), false, false));
    assert_eq!(of("intel"), (images("linux-x64"), true, true));

    // It survives the daemon.
    daemon.die().await;
    let daemon = machine.daemon().await;
    let arch = |name| {
        daemon
            .operations
            .hub()
            .runner(name)
            .unwrap()
            .identity()
            .arch()
    };
    assert_eq!(arch("intel"), Some(Arch::X64));
    assert_eq!(arch("scan"), Some(Arch::Arm64));
}

#[tokio::test]
async fn lnx_64_without_a_translator_a_runner_for_x64_is_refused_and_no_other() {
    let (machine, daemon) = with_scan().await;
    machine.fake.set_translator(false);
    let runner = x64_runner("intel");
    let checked = daemon.linux_adder.check(&daemon.operations, &runner).await;
    for refused in [checked.err(), daemon.add_linux(runner).await.err()] {
        let Some(Problem::NotReady { why, next }) = refused else {
            panic!("{refused:?}");
        };
        assert!(why.contains("no translator"), "{why}");
        assert!(next.contains("softwareupdate --install-rosetta"), "{next}");
    }
    assert!(daemon.operations.hub().runner("intel").is_none());
    let other = linux_runner("other", Run::Stopped, Default::default());
    assert!(daemon.add_linux(other).await.is_ok());
}

#[tokio::test]
async fn lnx_4_any_number_can_be_added_and_none_gets_more_than_half() {
    let (_machine, daemon) = with_scan().await;
    let add = |name, memory| daemon.add_linux(linux_runner(name, Run::Stopped, memory));
    let refused = add("second", with_memory(13 * GIB)).await;
    assert!(matches!(
        refused,
        Err(Problem::Invalid(Invalid {
            field: "memory",
            ..
        }))
    ));
    for name in ["second", "third", "fourth"] {
        assert!(add(name, with_memory(12 * GIB)).await.is_ok(), "{name}");
    }
}

/// Only what works counts, and what works stays.
#[tokio::test]
async fn lnx_8_those_that_wait_make_room_for_those_that_work() {
    let (machine, daemon) = with_scan().await;
    for (name, memory) in [("small", 4), ("large", 8)] {
        let runner = linux_runner(name, Run::Running, with_memory(memory * GIB));
        daemon.add_linux(runner).await.unwrap();
    }
    let has_room = |name: &str| !machine.at(&format!("services/{name}.no-room")).exists();
    let shared = || {
        daemon.linux_adder.linux.share();
        ["scan", "small", "large"].map(has_room)
    };
    let enter = async |name: &str, state: State| {
        let name = RunnerName::parse(name).unwrap();
        let change = |runner: &mut Runner| runner.enter(state, SystemTime::now());
        daemon
            .linux_adder
            .runners
            .change(&name, change)
            .await
            .unwrap();
    };
    let busy = || State::Busy {
        job: Some("scan".to_owned()),
    };
    assert_eq!(shared(), [true; 3]);
    // 6 GB of 12 are in use.
    enter("scan", busy()).await;
    assert_eq!(shared(), [true, true, false]);
    // All but 2.
    enter("small", busy()).await;
    assert_eq!(shared(), [true, true, false]);
    enter("small", State::Idle).await;
    enter("scan", State::Idle).await;
    enter("large", busy()).await;
    assert_eq!(shared(), [false, true, true]);
    daemon.remove_scan().await;
    assert!(has_room("scan"));
    enter("large", State::Idle).await;
    assert_eq!(shared(), [true; 3]);
}

#[tokio::test]
async fn lnx_7_without_a_key_nothing_is_made_and_an_image_may_come_later() {
    let machine = machine().await;
    let daemon = machine.daemon().await;
    let add = || daemon.add_linux(linux_runner("scan", Run::Running, Default::default()));
    match add().await {
        Err(Problem::NotReady { next, .. }) => assert!(next.contains("fartlek linux connect")),
        other => panic!("{other:?}"),
    }
    machine.assert_no_linux(&daemon, "refused");
    machine.connect_app();
    assert!(add().await.is_ok());
}

#[tokio::test]
async fn lnx_2_nothing_else_can_have_its_account() {
    let (machine, daemon) = with_scan().await;
    let account = AccountName::parse("linux-scan").unwrap();
    let name = RunnerName::parse("web").unwrap();
    let identity = Identity::new(name, app(), account.clone(), None, None).unwrap();
    let web = Runner::new(
        identity,
        new_mark().unwrap(),
        Settings::new([], [], Run::Stopped).unwrap(),
        State::Installing,
        SystemTime::now(),
        0,
    );
    let token = Secret::new("token".to_owned()).unwrap();
    let started = daemon
        .adder
        .start(&daemon.operations, web, false, token, nick());
    let refused = started.await;
    assert!(matches!(
        refused,
        Err(Problem::Invalid(Invalid {
            field: "account",
            ..
        }))
    ));
    let deleted = daemon
        .managed
        .delete(&daemon.operations, account.clone(), false, nick());
    assert!(matches!(deleted.await, Err(Problem::AccountInUse(_))));
    let made = daemon
        .managed
        .create(&daemon.operations, account.clone(), None, nick());
    assert!(matches!(made.await, Err(Problem::AccountInUse(_))));
    // Nor does a runner get one that is there already.
    daemon.remove_scan().await;
    let made = daemon
        .managed
        .create(&daemon.operations, account, None, nick());
    daemon.end(made.await.unwrap()).await;
    let refused = daemon.add_linux(linux_runner("scan", Run::Running, Default::default()));
    assert!(matches!(refused.await, Err(Problem::Invalid(_))));
    assert!(machine.fake.made_user(USER).is_some());
}

#[tokio::test]
async fn lnx_2_removing_it_leaves_nothing() {
    let (machine, daemon) = with_scan().await;
    fs::write(machine.at("data/runners/scan/disk"), "a job's").unwrap();
    let removed = daemon.remove_scan().await;
    assert_eq!(removed.state, OperationState::Succeeded, "{removed:?}");
    machine.assert_no_linux(&daemon, "removed");
    // The name is free again.
    let again = daemon.add_linux(linux_runner("scan", Run::Running, Default::default()));
    assert_eq!(again.await.unwrap().state, OperationState::Succeeded);
}

/// Whatever fails, a repair makes the runner work, and a removal leaves nothing.
#[tokio::test]
async fn lnx_2_run_66_what_fails_half_way_can_be_repaired_and_removed() {
    for call in [
        Call::EnsureUser,
        Call::GiveDirectory,
        Call::CreateService,
        Call::StartService,
    ] {
        for when in [At::Before, At::After] {
            let how = format!("{call:?} {when:?}");
            let machine = machine().await;
            machine.allow_linux();
            let daemon = machine.daemon().await;
            fail(&machine, call, when);
            let added = daemon.add_linux(linux_runner("scan", Run::Running, Default::default()));
            let added = added.await.unwrap();
            assert_eq!(added.state, OperationState::Failed, "{how}");
            let operations = &daemon.operations;
            if matches!(daemon.scan().state(), State::Failed { .. }) {
                let adder = &daemon.linux_adder;
                let repaired = adder.repair(operations, "scan", false, false, nick());
                let repaired = daemon.end(repaired.await.unwrap()).await;
                assert_eq!(
                    repaired.state,
                    OperationState::Succeeded,
                    "{how}: {repaired:?}"
                );
                assert_eq!(daemon.scan().state(), &State::Starting, "{how}");
            } else {
                assert_eq!(daemon.scan().state(), &State::Stopped, "{how}");
            }
            let removed = daemon.remove_scan().await;
            assert_eq!(
                removed.state,
                OperationState::Succeeded,
                "{how}: {removed:?}"
            );
            machine.assert_no_linux(&daemon, &how);
        }
    }
}

#[tokio::test]
async fn lnx_2_run_66_a_removal_that_fails_half_way_goes_on_from_there() {
    for call in [Call::RemoveService, Call::DeleteUser] {
        for when in [At::Before, At::After] {
            let how = format!("{call:?} {when:?}");
            let (machine, daemon) = with_scan().await;
            fail(&machine, call, when);
            let failed = daemon.remove_scan().await;
            assert_eq!(failed.state, OperationState::Failed, "{how}");
            assert_eq!(daemon.scan().state(), &State::Removing, "{how}");
            let account = AccountName::parse("linux-scan").unwrap();
            let known = daemon.operations.hub().account(&account).expect(&how);
            let state = known.account.managed().expect(&how).state;
            let deleting = call == Call::DeleteUser;
            assert_eq!(state == ManagedState::Deleting, deleting, "{how}");
            let removed = daemon.remove_scan().await;
            assert_eq!(
                removed.state,
                OperationState::Succeeded,
                "{how}: {removed:?}"
            );
            machine.assert_no_linux(&daemon, &how);
        }
    }
}

/// The daemon sees why there is no machine, and that there is one again. The service goes on.
#[tokio::test]
async fn lnx_35_a_runner_without_a_machine_is_blocked_and_says_why() {
    let (machine, daemon) = with_scan().await;
    let file = machine.at("services/scan.waiting");
    let service = machine.service_of_scan();
    for (text, by, why) in [
        (
            r#"{"reason":"registration-unavailable","why":"GitHub\u001b[2J said no"}"#,
            Blocked::RegistrationUnavailable,
            "GitHub[2J said no",
        ),
        (
            r#"{"reason":"no-space","why":"it is full"}"#,
            Blocked::NoSpace,
            "it is full",
        ),
        (
            r#"{"reason":"image-missing","why":"there is none"}"#,
            Blocked::ImageMissing,
            "there is none",
        ),
        (
            r#"{"reason":"no-memory","why":"others work"}"#,
            Blocked::NoMemory,
            "others work",
        ),
        (
            r#"{"reason":"no-translator","why":"it is gone"}"#,
            Blocked::NoTranslator,
            "it is gone",
        ),
    ] {
        fs::write(&file, text).unwrap();
        daemon.look_at_runners().await;
        let runner = daemon.scan();
        assert_eq!(runner.state(), &State::Blocked(by));
        assert_eq!(runner.why(), Some(why));
        // Half a text is no news.
        fs::write(&file, &text[..text.len() / 2]).unwrap();
        daemon.look_at_runners().await;
        assert_eq!(daemon.scan(), runner);
    }
    fs::write(&file, "").unwrap();
    daemon.look_at_runners().await;
    assert_eq!(daemon.scan().state(), &State::Starting);
    assert_eq!(machine.service_of_scan(), service, "it was left alone");
    // A link is not followed, wherever it leads.
    fs::remove_file(&file).unwrap();
    fs::write(
        machine.at("secret"),
        r#"{"reason":"no-space","why":"secret"}"#,
    )
    .unwrap();
    std::os::unix::fs::symlink(machine.at("secret"), &file).unwrap();
    daemon.look_at_runners().await;
    assert_eq!(daemon.scan().state(), &State::Starting);
}

#[tokio::test]
async fn lnx_32_a_repository_and_an_organisation_are_registered_as_what_they_are() {
    let (machine, daemon) = with_scan().await;
    let organisation = Target::parse("pretend-org").unwrap();
    let group = GroupName::parse("Scans").unwrap();
    let name = RunnerName::parse("other").unwrap();
    let identity = Identity::new_linux(name, organisation.clone(), Some(group), None).unwrap();
    let settings = Settings::new([], [], Run::Stopped).unwrap();
    let (mark, now) = (new_mark().unwrap(), SystemTime::now());
    let other = Runner::new(identity, mark, settings, State::Installing, now, 0);
    daemon.add_linux(other).await.unwrap();
    let uid = machine.fake.made_user("_fartlek-linux-other").unwrap().uid;
    let registered = fs::read_to_string(machine.at(&format!("linux/runners/{uid}.json")));
    let registered: Registered = serde_json::from_str(&registered.unwrap()).unwrap();
    assert_eq!(registered.target, organisation.to_string());
    assert_eq!(registered.group.as_deref(), Some("Scans"));
}

impl Daemon {
    async fn look_at_runners(&self) {
        self.services.look(&self.operations).await;
    }
}

/// Wherever a daemon dies, the next one goes on with it.
#[tokio::test]
async fn lnx_2_dmn_43_the_next_daemon_goes_on_with_it() {
    for when in [At::Before, At::After] {
        let mut went_on = 0;
        // The first three are made before anything is recorded.
        for calls in 3.. {
            let how = format!("{when:?} {calls}");
            let machine = machine().await;
            machine.allow_linux();
            let daemon = machine.daemon().await;
            let reached = machine.fake.hang_after_calls(calls, when);
            let runner = linux_runner("scan", Run::Running, Default::default());
            let started = daemon.linux_adder.start(&daemon.operations, runner, nick());
            let id = started.await.unwrap();
            let ended = tokio::select! {
                _ = reached => false,
                _ = daemon.end(id) => true,
            };
            if ended {
                break;
            }
            daemon.die().await;
            let daemon = machine.daemon().await;
            let ended = daemon.end(id).await;
            if ended.state == OperationState::Succeeded {
                assert_eq!(daemon.scan().state(), &State::Starting, "{how}");
                went_on += 1;
            } else {
                // That call cannot hang, so it failed, and the runner can be started or repaired.
                let scan = daemon.scan();
                let rests = matches!(scan.state(), State::Stopped | State::Failed { .. });
                assert!(rests, "{how}: {scan:?}");
                assert_eq!(
                    machine.fake.service(&"scan".parse().unwrap()),
                    None,
                    "{how}"
                );
            }
        }
        assert!(went_on >= 3, "{when:?}: only {went_on}");
    }
}

#[tokio::test]
async fn lnx_17_it_is_stopped_and_started_as_any_runner() {
    let (machine, daemon) = with_scan().await;
    let change = async |change| {
        let services = &daemon.services;
        let started = services.change(&daemon.operations, "scan", change, nick());
        let ended = daemon.end(started.await.unwrap()).await;
        assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
    };
    change(Change::Stop(When::Now)).await;
    assert_eq!(daemon.scan().state(), &State::Stopped);
    assert_eq!(machine.fake.service(&scan()), None);
    // What it is was decided when it was added, and stays so (LNX-1).
    assert!(daemon.scan().identity().linux());
    assert!(machine.fake.made_user(USER).is_some());
    change(Change::Start).await;
    assert_eq!(daemon.scan().state(), &State::Starting);
    assert_eq!(machine.service_of_scan().args, ["machine", "scan"]);
}

#[test]
fn lnx_17_a_drain_waits_as_long_as_a_job_may_take() {
    let (hour, day) = (Duration::from_secs(3600), Duration::from_secs(86400));
    let ends_in = |asked: Option<Duration>, job| {
        let asked = asked.map(|asked| asked.try_into().unwrap());
        match crate::runners::when(false, asked, job).unwrap() {
            When::AfterItsJob(wait) => wait.limit(),
            When::Now => panic!("it does not wait"),
        }
    };
    assert_eq!(ends_in(None, Some(day)), day);
    // A person can still say how long.
    assert_eq!(ends_in(Some(hour), Some(day)), hour);
    assert!(ends_in(None, None) < day);
}

#[tokio::test]
async fn lnx_45_doctor_warns_of_an_old_image_while_a_linux_runner_is_there() {
    let (machine, daemon) = with_scan().await;
    assert_eq!(machine.rules(&daemon).await, [""; 0]);
    let images = machine.dir.path().join("data/cache/linux");
    fs::rename(images.join("7"), images.join("20200101000000")).unwrap();
    fs::write(images.join("current"), "20200101000000\n").unwrap();
    assert_eq!(machine.rules(&daemon).await, ["LNX-45"]);
    daemon.remove_scan().await;
    assert_eq!(machine.rules(&daemon).await, [""; 0]);
}
