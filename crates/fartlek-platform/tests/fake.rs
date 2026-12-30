//! The fake platform keeps the promises the seam's documentation makes.

use std::fs;
use std::time::Duration;

use fartlek_core::package::MachineKind;
use fartlek_platform::fake::{Call, FakePlatform};
use fartlek_platform::{
    Command, Environment, Error, Output, ProcessIds, RESTART_DELAY, Result, ServiceName,
    ServiceSpec, ServiceState, ServiceStatus, User,
};
use tempfile::TempDir;

fn machine() -> (TempDir, FakePlatform) {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let fake = FakePlatform::new(dir.path()).expect("a pretend machine");
    (dir, fake)
}

fn name(name: &str) -> ServiceName {
    name.parse().expect("a good name")
}

fn command(dir: &TempDir, user: &str, program: &str) -> Command {
    Command {
        user: user.to_owned(),
        program: program.into(),
        args: vec![],
        env: Environment::new(),
        working_dir: dir.path().to_owned(),
    }
}

fn service(dir: &TempDir, runner: &str, user: &str) -> ServiceSpec {
    ServiceSpec {
        name: name(runner),
        user: user.to_owned(),
        program: "/usr/local/bin/fartlek".into(),
        args: vec!["shim".into(), runner.into()],
        env: Environment::new(),
        working_dir: dir.path().join("runner"),
        output: dir.path().join("runner.log"),
    }
}

fn printed(text: &str) -> Output {
    Output {
        code: Some(0),
        stdout: text.into(),
        stderr: vec![],
    }
}

fn status(state: ServiceState, runs: u32) -> Option<ServiceStatus> {
    Some(ServiceStatus { state, runs })
}

/// Makes one call of the seam, on a machine that has the user `ci` and the service `web`.
async fn make(call: Call, dir: &TempDir, fake: &FakePlatform) -> Result<()> {
    let platform = fake.platform();
    let web = name("web");
    match call {
        Call::Paths => platform.layout.paths().map(drop),
        Call::MachineKind => platform.hardware.kind().map(drop),
        Call::Cores => platform.hardware.cores().map(drop),
        Call::User => platform.accounts.user("ci").await.map(drop),
        Call::UserById => platform.accounts.user_by_id(0).await.map(drop),
        Call::ControlGroup => platform.accounts.control_group().await.map(drop),
        Call::Run => {
            let command = command(dir, "ci", "/bin/true");
            platform.exec.run(command).await.map(drop)
        }
        Call::CreateService => {
            let service = service(dir, "new", "ci");
            platform.supervisor.create(service).await
        }
        Call::StartService => platform.supervisor.start(&web).await,
        Call::StopService => platform.supervisor.stop(&web).await,
        Call::RemoveService => platform.supervisor.remove(&web).await,
        Call::InspectService => platform.supervisor.inspect(&web).await.map(drop),
        Call::ListServices => platform.supervisor.list().await.map(drop),
    }
}

const EVERY_CALL: [Call; 13] = [
    Call::Paths,
    Call::MachineKind,
    Call::Cores,
    Call::User,
    Call::UserById,
    Call::ControlGroup,
    Call::Run,
    Call::CreateService,
    Call::StartService,
    Call::StopService,
    Call::RemoveService,
    Call::InspectService,
    Call::ListServices,
];

#[tokio::test]
async fn any_call_can_be_told_to_fail() {
    for call in EVERY_CALL {
        let (dir, fake) = machine();
        fake.add_user("ci");
        fake.add_program("/bin/true", |_, _| async { printed("") });
        let supervisor = fake.platform().supervisor;
        supervisor.create(service(&dir, "web", "ci")).await.unwrap();

        fake.fail_always(call);
        for _ in 0..2 {
            let error = make(call, &dir, &fake).await.unwrap_err();
            assert!(matches!(error, Error::Failed { .. }), "{call:?}: {error}");
        }
        for other in EVERY_CALL {
            // Removing the service would make the calls after it fail for good reason.
            if other != call && other != Call::RemoveService && other != Call::CreateService {
                make(other, &dir, &fake).await.unwrap();
            }
        }
        fake.recover(call);

        // The failures did nothing, so the call still works.
        fake.fail_next(call);
        make(call, &dir, &fake).await.unwrap_err();
        make(call, &dir, &fake).await.unwrap();
    }
}

#[test]
fn everything_is_in_the_one_directory_and_nothing_is_created() {
    let (dir, fake) = machine();
    let paths = fake.platform().layout.paths().unwrap();
    let user = fake.add_user("ci");

    let storage_root = paths.default_storage_root();
    assert_eq!(storage_root, paths.state_dir.join("data"));
    let log = paths.daemon_log.unwrap();
    for path in [paths.state_dir, storage_root, paths.socket, log, user.home] {
        assert!(path.starts_with(dir.path()), "{path:?}");
    }
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn a_directory_that_is_not_there_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    assert!(FakePlatform::new(&dir.path().join("absent")).is_err());
}

#[tokio::test]
async fn users_are_found_by_name_and_by_id() {
    let (_dir, fake) = machine();
    let accounts = fake.platform().accounts;
    let ci = fake.add_user("ci");
    let boss = User {
        name: "boss".to_owned(),
        uid: 501,
        administrator: true,
        in_control_group: true,
        ..ci.clone()
    };
    fake.put_user(boss.clone());

    assert_eq!(accounts.user("ci").await.unwrap(), Some(ci.clone()));
    assert_eq!(accounts.user_by_id(ci.uid).await.unwrap(), Some(ci));
    assert_eq!(accounts.user_by_id(501).await.unwrap(), Some(boss));
    assert!(accounts.user("root").await.unwrap().unwrap().is_root());
    assert_ne!(fake.add_user("other").uid, fake.add_user("another").uid);

    fake.remove_user("ci");
    assert_eq!(accounts.user("ci").await.unwrap(), None);
}

#[tokio::test]
async fn acc_12_the_control_group_can_be_the_administrators_own_as_on_macos() {
    let (_dir, fake) = machine();
    let accounts = fake.platform().accounts;
    assert!(!accounts.control_group().await.unwrap().makes_administrators);
    fake.let_administrators_control();
    let group = accounts.control_group().await.unwrap();
    assert_eq!((&*group.name, group.makes_administrators), ("admin", true));
}

#[tokio::test]
async fn a_program_gets_the_command_and_can_change_the_machine() {
    let (dir, fake) = machine();
    fake.add_user("ci");
    let exec = fake.platform().exec;
    fake.add_program("/usr/bin/unpack", |machine, unpack| async move {
        fs::write(unpack.working_dir.join("unpacked"), "").unwrap();
        machine.add_program(
            unpack.working_dir.join("config.sh"),
            |_, config| async move { printed(config.env.get("NAME").unwrap()) },
        );
        printed("")
    });
    let config = dir.path().join("config.sh");
    let mut configure = command(&dir, "ci", config.to_str().unwrap());
    configure.env.set("NAME", "web");

    let missing = exec.run(configure.clone()).await.unwrap_err();
    assert_eq!(missing, Error::NoSuchProgram(config));

    let unpack = command(&dir, "ci", "/usr/bin/unpack");
    assert!(exec.run(unpack).await.unwrap().success());
    assert!(dir.path().join("unpacked").exists());
    assert_eq!(exec.run(configure).await.unwrap().stdout, b"web");
}

#[tokio::test]
async fn a_program_that_fails_is_an_output_and_not_an_error() {
    let (dir, fake) = machine();
    fake.add_user("ci");
    fake.add_program("/bin/false", |_, _| async {
        Output {
            code: Some(1),
            ..printed("")
        }
    });
    let exec = fake.platform().exec;
    let output = exec.run(command(&dir, "ci", "/bin/false")).await;
    assert!(!output.unwrap().success());
}

#[tokio::test]
async fn commands_that_must_not_run_are_refused() {
    let (dir, fake) = machine();
    fake.add_user("ci");
    fake.add_program("/bin/true", |_, _| async { panic!("it ran") });
    let good = command(&dir, "ci", "/bin/true");
    let refused = async |command: Command| fake.platform().exec.run(command).await.unwrap_err();

    let as_root = Command {
        user: "root".to_owned(),
        ..good.clone()
    };
    assert_eq!(refused(as_root).await, Error::RunsAsRoot("root".to_owned()));
    let as_nobody = Command {
        user: "ghost".to_owned(),
        ..good.clone()
    };
    assert_eq!(
        refused(as_nobody).await,
        Error::NoSuchUser("ghost".to_owned())
    );
    let relative = Command {
        program: "true".into(),
        ..good.clone()
    };
    assert_eq!(refused(relative).await, Error::NotAbsolute("true".into()));

    let climbing = dir.path().join("..");
    for working_dir in ["/".into(), climbing, dir.path().join("absent")] {
        let misplaced = Command {
            working_dir,
            ..good.clone()
        };
        assert!(matches!(refused(misplaced).await, Error::Failed { .. }));
    }
}

#[tokio::test]
async fn a_service_is_created_started_stopped_and_removed() {
    let (dir, fake) = machine();
    fake.add_user("ci");
    let supervisor = fake.platform().supervisor;
    let web = name("web");
    let spec = service(&dir, "web", "ci");

    assert_eq!(supervisor.inspect(&web).await.unwrap(), None);
    supervisor.create(spec.clone()).await.unwrap();
    supervisor.create(service(&dir, "api", "ci")).await.unwrap();
    let again = supervisor.create(spec.clone()).await.unwrap_err();
    assert_eq!(again, Error::ServiceExists(web.clone()));
    assert_eq!(supervisor.list().await.unwrap(), [name("api"), web.clone()]);
    assert_eq!(fake.service(&web), Some(spec));
    let inspect = async || supervisor.inspect(&web).await.unwrap();
    assert_eq!(inspect().await, status(ServiceState::Stopped, 0));

    for _ in 0..2 {
        supervisor.start(&web).await.unwrap();
        assert_eq!(inspect().await, status(ServiceState::Running, 1));
    }
    for _ in 0..2 {
        supervisor.stop(&web).await.unwrap();
        assert_eq!(inspect().await, status(ServiceState::Stopped, 1));
    }

    supervisor.start(&web).await.unwrap();
    supervisor.remove(&web).await.unwrap();
    assert_eq!(inspect().await, None);
    let gone = Err(Error::NoSuchService(web.clone()));
    assert_eq!(supervisor.start(&web).await, gone);
    assert_eq!(supervisor.stop(&web).await, gone);
    assert_eq!(supervisor.remove(&web).await, gone);
}

#[tokio::test(start_paused = true)]
async fn a_service_that_dies_is_started_again_after_the_delay() {
    let (dir, fake) = machine();
    fake.add_user("ci");
    let supervisor = fake.platform().supervisor;
    let web = name("web");
    supervisor.create(service(&dir, "web", "ci")).await.unwrap();
    let inspect = async || supervisor.inspect(&web).await.unwrap();
    assert!(!fake.kill_service(&web), "a stopped service has no process");

    supervisor.start(&web).await.unwrap();
    assert!(fake.kill_service(&web));
    tokio::time::advance(RESTART_DELAY - Duration::from_millis(1)).await;
    assert_eq!(inspect().await, status(ServiceState::Restarting, 1));
    tokio::time::advance(Duration::from_millis(1)).await;
    assert_eq!(inspect().await, status(ServiceState::Running, 2));

    // One that was stopped while it waited stays stopped.
    assert!(fake.kill_service(&web));
    supervisor.stop(&web).await.unwrap();
    tokio::time::advance(RESTART_DELAY).await;
    assert_eq!(inspect().await, status(ServiceState::Stopped, 2));
}

#[tokio::test]
async fn services_that_must_not_exist_are_refused() {
    let (dir, fake) = machine();
    fake.add_user("ci");
    let supervisor = fake.platform().supervisor;

    let as_root = supervisor.create(service(&dir, "web", "root")).await;
    assert_eq!(as_root, Err(Error::RunsAsRoot("root".to_owned())));
    let outside = ServiceSpec {
        output: "/var/log/web.log".into(),
        ..service(&dir, "web", "ci")
    };
    assert!(supervisor.create(outside).await.is_err());
    assert_eq!(supervisor.list().await.unwrap(), []);

    supervisor.create(service(&dir, "web", "ci")).await.unwrap();
    fake.remove_user("ci");
    let without_user = supervisor.start(&name("web")).await;
    assert_eq!(without_user, Err(Error::NoSuchUser("ci".to_owned())));
}

#[test]
fn a_service_name_is_safe_in_a_label_and_a_file_name() {
    let longest = "a".repeat(63);
    for good in ["web", "0", "mini-1.ios_x", &longest] {
        assert_eq!(name(good).as_str(), good);
    }
    let too_long = "a".repeat(64);
    for bad in [
        "", ".", "../x", "a/b", "-a", "Web", "a b", "a\n", "é", &too_long,
    ] {
        assert!(bad.parse::<ServiceName>().is_err(), "{bad:?}");
    }
}

#[test]
fn secrets_do_not_show_in_debug_output() {
    let dir = tempfile::tempdir().unwrap();
    let mut command = command(&dir, "ci", "/bin/true");
    command.env.set("ACTIONS_RUNNER_INPUT_TOKEN", "hunter2");
    let shown = format!("{command:?} {:?}", printed("hunter2"));
    assert!(shown.contains("ACTIONS_RUNNER_INPUT_TOKEN"), "{shown}");
    assert!(!shown.contains("hunter2"), "{shown}");
}

#[tokio::test]
async fn the_person_running_the_simulation_is_in_the_control_group() {
    let (_dir, fake) = machine();
    let accounts = fake.platform().accounts;
    let ids = ProcessIds::current();
    if !ids.is_root() {
        assert_eq!(accounts.user_by_id(ids.uid).await, Ok(None));
    }

    // Whoever is already there has another id.
    let ci = fake.add_user("ci");
    fake.add_person_running_this();
    assert_ne!(ci.uid, ids.uid);

    let person = accounts.user_by_id(ids.uid).await;
    let person = person.expect("an answer").expect("the person");
    assert!(person.in_control_group);
    assert_eq!(person.is_root(), ids.is_root());
    let root = accounts.user("root").await.expect("an answer");
    assert!(root.expect("root").is_root());
    let group = accounts.control_group().await.expect("the control group");
    assert_eq!(group.gid, ids.gid);
}

#[test]
fn run_10_it_is_a_mac_with_apple_silicon_until_told_otherwise() {
    let (_dir, fake) = machine();
    let hardware = fake.platform().hardware;
    assert_eq!(hardware.kind(), Ok(MachineKind::MacArm64));
    for kind in MachineKind::ALL {
        fake.set_kind(kind);
        assert_eq!(hardware.kind(), Ok(kind));
    }
}

#[test]
fn run_93_it_has_eight_cores_until_told_otherwise() {
    let (_dir, fake) = machine();
    let hardware = fake.platform().hardware;
    assert_eq!(hardware.cores(), Ok(8));
    fake.set_cores(2);
    assert_eq!(hardware.cores(), Ok(2));
}
