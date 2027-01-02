//! The fake platform keeps the promises the seam's documentation makes.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::Path;
use std::time::Duration;

use fartlek_core::package::MachineKind;
use fartlek_core::runner::Mark;
use fartlek_core::storage::{Access, Volume};
use fartlek_platform::fake::{Call, Condition, FakePlatform, When};
use fartlek_platform::{
    Command, Environment, Error, MOST_OUTPUT, MachineSpec, ManagedUser, Output, ProcessIds,
    RESTART_DELAY, Result, RunAs, ServiceName, ServiceSpec, ServiceState, ServiceStatus, User,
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
        user: RunAs::User(user.to_owned()),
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
        session: None,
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

fn managed(dir: &TempDir, name: &str) -> ManagedUser {
    ManagedUser {
        name: name.to_owned(),
        mark: Mark::new(7),
        home: dir.path().join("data/homes").join(name),
        uid: None,
    }
}

/// Makes one call of the seam, on a machine that has the user `ci` and the service `web`.
fn user(fake: &FakePlatform, name: &str) -> User {
    let mut users = fake.users().into_iter();
    users.find(|user| user.name == name).expect("a user")
}

async fn make(call: Call, dir: &TempDir, fake: &FakePlatform) -> Result<()> {
    let platform = fake.platform();
    let web = name("web");
    match call {
        Call::Paths => platform.layout.paths().map(drop),
        Call::MachineKind => platform.hardware.kind().map(drop),
        Call::Cores => platform.hardware.cores().map(drop),
        Call::Memory => platform.hardware.memory().map(drop),
        Call::SignedIn => platform.sessions.is_signed_in(0).await.map(drop),
        Call::AsksBeforeUiTests => platform.sessions.asks_before_ui_tests().await.map(drop),
        Call::AfterARestart => platform.sessions.after_a_restart().await.map(drop),
        Call::User => platform.accounts.user("ci").await.map(drop),
        Call::UserById => platform.accounts.user_by_id(0).await.map(drop),
        Call::Administrators => platform.accounts.administrators().await.map(drop),
        Call::ControlGroup => platform.accounts.control_group().await.map(drop),
        Call::EnsureUser => {
            let new = managed(dir, "_fartlek-new");
            platform.managed_users.ensure(&new).await.map(drop)
        }
        Call::FindMadeUser => {
            let absent = managed(dir, "_fartlek-absent");
            let users = platform.managed_users;
            users.find(&absent.name, &absent.mark).await.map(drop)
        }
        Call::ListUsers => platform.managed_users.list().await.map(drop),
        Call::DeleteUser => {
            let absent = managed(dir, "_fartlek-absent");
            let users = platform.managed_users;
            users.delete(&absent.name, &absent.mark).await.map(drop)
        }
        Call::GiveDirectory => {
            let directories = platform.directories;
            let ci = user(fake, "ci");
            directories.give(&dir.path().join("given"), &ci).await
        }
        Call::GiveFile => {
            let directories = platform.directories;
            directories.give_file(&dir.path().join("log"), "ci").await
        }
        Call::RemoveDirectory => {
            let absent = dir.path().join("absent");
            platform.directories.remove_empty(&absent).await.map(drop)
        }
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
        Call::HoldingVolume => platform.volumes.holding(dir.path()).await.map(drop),
        Call::FreeSpace => platform.volumes.free_space(dir.path()).await.map(drop),
        Call::MountsByItself => {
            let mounts = platform.volumes.mounts_by_itself(dir.path());
            mounts.await.map(drop)
        }
        Call::NeedsUnlocking => {
            let needs = platform.volumes.needs_unlocking(dir.path());
            needs.await.map(drop)
        }
        Call::Access => platform.volumes.access(dir.path(), None).await.map(drop),
        Call::MountChanges => platform.volumes.changes().map(drop),
        Call::ChangeableByOthers => {
            let program = Path::new("/bin/fartlek");
            let found = platform.daemon_service.changeable_by_others(program);
            found.await.map(drop)
        }
        Call::InstallDaemon => {
            let program = dir.path().join("fartlek");
            fs::write(&program, "").expect("a program");
            platform.daemon_service.install(&program, "0.1.0").await
        }
        Call::RestartDaemon => platform.daemon_service.restart().await,
        Call::StopDaemon => platform.daemon_service.stop().await,
        Call::RemoveDaemon => platform.daemon_service.remove().await,
        Call::InspectDaemon => platform.daemon_service.inspect().await.map(drop),
        Call::RunMachine => {
            let (mut console, guest) = std::io::pipe().expect("a pipe");
            let (network, _gateway) = std::io::pipe().expect("a pipe");
            platform
                .machines
                .run(MachineSpec {
                    kernel: "/kernel".into(),
                    initrd: "/initrd".into(),
                    command_line: String::new(),
                    cpus: 1,
                    memory: 1 << 30,
                    disk: "/disk".into(),
                    settings: "/settings".into(),
                    network: network.into(),
                    network_address: [2; 6],
                    translator: true,
                    console: guest.into(),
                })
                .await?;
            let mut printed = String::new();
            std::io::Read::read_to_string(&mut console, &mut printed).expect("its console");
            assert!(printed.ends_with("Listening for Jobs\n"), "{printed}");
            Ok(())
        }
        Call::HasTranslator => platform.machines.has_translator().map(drop),
        Call::CloneDisk => {
            let image = dir.path().join("image");
            fs::write(&image, "linux").expect("an image");
            let disk = dir.path().join("disk");
            let _ = fs::remove_file(&disk);
            platform.machines.clone_disk(&image, &disk, 1024).await
        }
    }
}

const EVERY_CALL: [Call; 37] = [
    Call::RunMachine,
    Call::CloneDisk,
    Call::HasTranslator,
    Call::Paths,
    Call::MachineKind,
    Call::Cores,
    Call::Memory,
    Call::SignedIn,
    Call::User,
    Call::UserById,
    Call::Administrators,
    Call::ControlGroup,
    Call::EnsureUser,
    Call::FindMadeUser,
    Call::DeleteUser,
    Call::GiveDirectory,
    Call::GiveFile,
    Call::RemoveDirectory,
    Call::Run,
    Call::CreateService,
    Call::StartService,
    Call::StopService,
    Call::RemoveService,
    Call::InspectService,
    Call::ListServices,
    Call::HoldingVolume,
    Call::FreeSpace,
    Call::MountsByItself,
    Call::NeedsUnlocking,
    Call::Access,
    Call::MountChanges,
    Call::ChangeableByOthers,
    Call::InstallDaemon,
    Call::RestartDaemon,
    Call::StopDaemon,
    Call::RemoveDaemon,
    Call::InspectDaemon,
];

#[tokio::test]
async fn any_call_can_be_told_to_fail() {
    for call in EVERY_CALL {
        let (dir, fake) = machine();
        fake.add_user("ci");
        fake.add_program("/bin/true", |_, _| async { printed("") });
        let supervisor = fake.platform().supervisor;
        supervisor.create(service(&dir, "web", "ci")).await.unwrap();
        make(Call::InstallDaemon, &dir, &fake).await.unwrap();

        fake.fail_always(call);
        for _ in 0..2 {
            let error = make(call, &dir, &fake).await.unwrap_err();
            assert!(matches!(error, Error::Failed { .. }), "{call:?}: {error}");
        }
        for other in EVERY_CALL {
            // Removing the service would make the calls after it fail for good reason.
            let changes = [Call::RemoveService, Call::CreateService, Call::RemoveDaemon];
            if other != call && !changes.contains(&other) {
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
    let names = |users: Vec<User>| users.into_iter().map(|user| user.name).collect::<Vec<_>>();
    let administrators = accounts.administrators().await.unwrap();
    assert_eq!(names(administrators), ["boss", "root"]);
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
async fn sto_12_a_directory_is_on_the_volume_that_is_mounted_closest_above_it() {
    let (dir, fake) = machine();
    let volumes = fake.platform().volumes;
    let outer = dir.path().join("Volumes/Data");
    let inner = outer.join("backup/stick");
    fs::create_dir_all(inner.join("fartlek")).unwrap();
    let volume = |id: &str, at: &Path| Volume {
        id: id.to_owned(),
        mounted_at: at.to_owned(),
        filesystem: "exfat".to_owned(),
        is_network: true,
        ignores_ownership: true,
    };
    let own = volumes.holding(&outer).await.unwrap().unwrap();
    assert!(!own.is_network && !own.ignores_ownership);
    let volumes_put = [volume("data", &outer), volume("stick", &inner)];
    for volume in &volumes_put {
        fake.put_volume(volume.clone());
    }
    for (path, expected) in [
        (dir.path().to_owned(), &own),
        (outer.clone(), &volumes_put[0]),
        (outer.join("backup"), &volumes_put[0]),
        (inner.join("fartlek"), &volumes_put[1]),
    ] {
        assert_eq!(
            volumes.holding(&path).await.unwrap().as_ref(),
            Some(expected)
        );
    }
    assert_eq!(volumes.holding(&outer.join("absent")).await, Ok(None));
    // Nothing else on this machine is looked at.
    for outside in [Path::new("/"), &dir.path().join("../x")] {
        assert!(volumes.holding(outside).await.is_err());
    }
    let relative = volumes.holding(Path::new("Volumes")).await;
    assert_eq!(relative, Err(Error::NotAbsolute("Volumes".into())));
}

/// What is on it is gone from where it was, and is there again when it is.
#[tokio::test]
async fn sto_23_a_volume_that_is_unplugged_is_gone_until_it_is_plugged_in_again() {
    let (dir, fake) = machine();
    let at = dir.path().join("Volumes/Data");
    let file = at.join("fartlek/file");
    fs::create_dir_all(at.join("fartlek")).unwrap();
    fs::write(&file, "kept").unwrap();
    let volumes = fake.platform().volumes;
    let mut changes = volumes.changes().unwrap();
    let mut told = async || {
        let waited = tokio::time::timeout(std::time::Duration::ZERO, changes.next()).await;
        waited.is_ok()
    };
    assert!(!told().await);

    assert_eq!(fake.mount_point_of(&file), file, "it has no volume");
    fake.take_volume_away(&at).unwrap();
    assert_eq!(fake.mount_point_of(&file), at);
    assert!(told().await);
    assert!(!told().await, "it is told once");
    assert!(!at.exists());
    assert_eq!(volumes.holding(&at).await, Ok(None));
    assert!(fake.take_volume_away(&at).is_err());

    // Something else is where it was, so it cannot be mounted there.
    fs::create_dir_all(at.join("made-meanwhile")).unwrap();
    assert!(fake.bring_volume_back(&at).is_err());
    assert!(!told().await);
    fs::remove_dir(at.join("made-meanwhile")).unwrap();

    // Another daemon on the same machine can do it too.
    drop(fake);
    let fake = FakePlatform::new(dir.path()).unwrap();
    fake.bring_volume_back(&at).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "kept");
    assert!(fake.take_volume_away(Path::new("/")).is_err());
}

#[tokio::test]
async fn sto_32_to_sto_35_a_volume_is_as_the_machine_was_told() {
    let (dir, fake) = machine();
    let volumes = fake.platform().volumes;
    let ask = async || {
        let (free, by_itself) = (
            volumes.free_space(dir.path()),
            volumes.mounts_by_itself(dir.path()),
        );
        let needs_unlocking = volumes.needs_unlocking(dir.path()).await.unwrap();
        let mut refused = BTreeMap::new();
        for user in [None, Some("ci")] {
            let access = volumes.access(dir.path(), user).await.unwrap();
            if access != Access::Works {
                refused.insert(user.map(str::to_owned), access);
            }
        }
        Condition {
            free: free.await.unwrap(),
            mounts_by_itself: by_itself.await.unwrap(),
            needs_unlocking,
            refused,
        }
    };
    assert_eq!(ask().await, Condition::default());
    let bad = Condition {
        free: 1,
        mounts_by_itself: false,
        needs_unlocking: true,
        refused: [(Some("ci".to_owned()), Access::RefusedByPrivacy)].into(),
    };
    fake.set_condition(bad.clone());
    assert_eq!(ask().await, bad);
    assert!(
        volumes
            .free_space(&dir.path().join("absent"))
            .await
            .is_err()
    );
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
        user: RunAs::User("root".to_owned()),
        ..good.clone()
    };
    assert_eq!(refused(as_root).await, Error::RunsAsRoot("root".to_owned()));
    let as_nobody = Command {
        user: RunAs::User("ghost".to_owned()),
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

/// What the daemon's steps are tested with: a call that did its work and then says it failed.
#[tokio::test]
async fn run_44_a_call_can_fail_after_it_took_effect() {
    let (dir, fake) = machine();
    let ci = fake.add_user("ci");
    let platform = fake.platform();
    let given = dir.path().join("given");
    fake.fail_next_after(Call::GiveDirectory);
    let error = platform.directories.give(&given, &ci).await;
    assert!(matches!(error, Err(Error::Failed { .. })), "{error:?}");
    assert_eq!(fake.owner(&given), Some(ci.uid));
    platform.directories.give(&given, &ci).await.unwrap();

    fake.fail_next_after(Call::CreateService);
    let web = service(&dir, "web", "ci");
    platform.supervisor.create(web).await.unwrap_err();
    assert_eq!(platform.supervisor.list().await.unwrap(), [name("web")]);
}

#[tokio::test]
async fn run_44_any_one_call_of_a_piece_of_work_can_fail_or_hang() {
    let (dir, fake) = machine();
    let ci = fake.add_user("ci");
    let given = dir.path().join("given");
    for (when, exists) in [(When::Before, false), (When::After, true)] {
        fake.fail_after_calls(1, when);
        make(Call::User, &dir, &fake).await.unwrap();
        make(Call::GiveDirectory, &dir, &fake).await.unwrap_err();
        assert_eq!(given.exists(), exists, "{when:?}");
        fs::remove_dir(&given).ok();

        let reached = fake.hang_after_calls(0, when);
        let never = tokio::spawn({
            let (directories, given) = (fake.platform().directories, given.clone());
            let ci = ci.clone();
            async move { directories.give(&given, &ci).await }
        });
        assert_eq!(reached.await, Ok(Call::GiveDirectory));
        assert!(!never.is_finished());
        assert_eq!(given.exists(), exists, "{when:?}");
        never.abort();
        fs::remove_dir(&given).ok();
    }
    fake.fail_after_calls(9, When::Before);
    assert!(fake.forget_countdown());
    assert!(!fake.forget_countdown());
}

#[tokio::test]
async fn run_14_a_directory_that_was_given_away_is_closed_to_everybody_else() {
    let (dir, fake) = machine();
    let ci = fake.add_user("ci");
    let other = fake.add_user("other");
    fake.add_program("/bin/true", |_, _| async { printed("") });
    let given = dir.path().join("given");
    let directories = fake.platform().directories;
    for _ in 0..2 {
        directories.give(&given, &ci).await.unwrap();
    }
    let mode = fs::metadata(&given).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    assert!(directories.give(&given, &other).await.is_err());
    let as_root = directories
        .give(&dir.path().join("b"), &user(&fake, "root"))
        .await;
    assert_eq!(as_root, Err(Error::RunsAsRoot("root".to_owned())));

    let inside = given.join("inside");
    fs::create_dir(&inside).unwrap();
    // It is somebody's for as long as it exists, also on a machine that is started again.
    let again = FakePlatform::new(dir.path()).unwrap();
    again.add_user("ci");
    again.add_user("other");
    again.add_program("/bin/true", |_, _| async { printed("") });
    for fake in [&fake, &again] {
        for working_dir in [&given, &inside] {
            let run = async |user: &str| {
                let command = Command {
                    working_dir: working_dir.clone(),
                    ..command(&dir, user, "/bin/true")
                };
                fake.platform().exec.run(command).await
            };
            assert!(run("ci").await.is_ok());
            assert!(matches!(run("other").await, Err(Error::Failed { .. })));
        }
    }

    assert_eq!(directories.remove_empty(&given).await, Ok(false));
    fs::remove_dir(&inside).unwrap();
    for _ in 0..2 {
        assert_eq!(directories.remove_empty(&given).await, Ok(true));
    }
    assert_eq!(fake.owner(&given), None);
}

/// A user who is gone leaves files behind, and a new one with the same name does not own them.
#[tokio::test]
async fn run_98_a_program_can_run_under_the_id_of_a_user_who_is_gone() {
    let (dir, fake) = machine();
    let ci = fake.add_user("ci");
    let platform = fake.platform();
    fake.add_program("/bin/true", |_, _| async { printed("") });
    let given = dir.path().join("given");
    platform.directories.give(&given, &ci).await.unwrap();
    fake.remove_user("ci");
    let run = async |user: RunAs| {
        let command = Command {
            user,
            working_dir: given.clone(),
            ..command(&dir, "ci", "/bin/true")
        };
        platform.exec.run(command).await
    };
    let by_name = || RunAs::User("ci".to_owned());
    let gone = Error::NoSuchUser("ci".to_owned());
    assert_eq!(run(by_name()).await, Err(gone));
    assert!(run(RunAs::Id(ci.uid)).await.unwrap().success());
    assert_eq!(fake.ran().pop().unwrap().user, RunAs::Id(ci.uid));

    fake.put_user(User {
        uid: ci.uid + 7,
        ..ci.clone()
    });
    for other in [by_name(), RunAs::Id(ci.uid + 7)] {
        assert!(matches!(run(other).await, Err(Error::Failed { .. })));
    }
    // It never is root, however it is written.
    let as_root = run(RunAs::Id(0)).await;
    assert_eq!(as_root, Err(Error::RunsAsRoot("user id 0".to_owned())));
}

#[tokio::test]
async fn run_70_a_file_is_given_away_with_what_is_in_it_and_a_link_is_not_followed() {
    let (dir, fake) = machine();
    let ci = fake.add_user("ci");
    let directories = fake.platform().directories;
    let path = |name: &str| dir.path().join(name);
    fs::write(path("kept"), "a line").unwrap();
    fs::set_permissions(path("kept"), fs::Permissions::from_mode(0o666)).unwrap();
    for name in ["new", "kept", "kept"] {
        directories.give_file(&path(name), "ci").await.unwrap();
        let found = fs::metadata(path(name)).unwrap();
        assert_eq!(found.mode() & 0o777, 0o600, "{name}");
        let this = ProcessIds::current();
        let owner = if this.is_root() { ci.uid } else { this.uid };
        assert_eq!(found.uid(), owner, "{name}");
    }
    assert_eq!(fs::read_to_string(path("kept")).unwrap(), "a line");

    let as_root = directories.give_file(&path("b"), "root").await;
    assert_eq!(as_root, Err(Error::RunsAsRoot("root".to_owned())));
    let secret = path("secret");
    fs::write(&secret, "").unwrap();
    fs::set_permissions(&secret, fs::Permissions::from_mode(0o644)).unwrap();
    symlink(&secret, path("link")).unwrap();
    symlink(path("absent"), path("dangling")).unwrap();
    fs::create_dir(path("directory")).unwrap();
    for name in ["link", "dangling", "directory", "no/parent", "../outside"] {
        let given = directories.give_file(&path(name), "ci").await;
        assert!(matches!(given, Err(Error::Failed { .. })), "{name}");
    }
    let untouched = fs::metadata(&secret).unwrap();
    assert_eq!(untouched.mode() & 0o777, 0o644);
    assert_eq!(untouched.uid(), ProcessIds::current().uid);
    assert!(!path("absent").exists());
}

#[tokio::test]
async fn run_14_only_what_is_known_to_be_harmless_is_given_away() {
    let (dir, fake) = machine();
    let ci = fake.add_user("ci");
    let directories = fake.platform().directories;
    let path = |name: &str| dir.path().join(name);
    fs::create_dir(path("elsewhere")).unwrap();
    symlink(path("elsewhere"), path("link")).unwrap();
    fs::write(path("file"), "").unwrap();
    fs::create_dir_all(path("full/of/things")).unwrap();
    for name in ["link", "file", "full", "no/parent", "../outside"] {
        let given = directories.give(&path(name), &ci).await;
        assert!(matches!(given, Err(Error::Failed { .. })), "{name}");
    }
    // An interrupted call leaves one like this.
    directories.give(&path("elsewhere"), &ci).await.unwrap();
}

#[tokio::test]
async fn a_script_is_wherever_a_file_with_its_name_is() {
    let (dir, fake) = machine();
    fake.add_user("ci");
    fake.add_script("config.sh", |_, _| async { printed("configured") });
    let path = dir.path().join("config.sh");
    let mut configure = command(&dir, "ci", path.to_str().unwrap());
    configure.args = vec!["--check".into()];
    configure.env.set("TOKEN", "hunter2");
    let exec = fake.platform().exec;
    let missing = exec.run(configure.clone()).await;
    assert_eq!(missing, Err(Error::NoSuchProgram(path.clone())));
    assert_eq!(fake.ran(), []);

    fs::write(&path, "").unwrap();
    assert_eq!(exec.run(configure).await.unwrap().stdout, b"configured");
    let ran = fake.ran();
    assert_eq!(ran[0].user, RunAs::User("ci".to_owned()));
    assert_eq!(ran[0].program, path);
    assert_eq!(ran[0].args, ["--check"]);
    assert_eq!(ran[0].env, ["TOKEN"]);
    assert!(!format!("{ran:?}").contains("hunter2"));
}

/// A job's account decides what its programs print.
#[tokio::test]
async fn only_the_end_of_a_long_output_is_kept() {
    let (dir, fake) = machine();
    fake.add_user("ci");
    fake.add_program("/bin/chatty", |_, _| async {
        printed(&format!("{}end", "a".repeat(MOST_OUTPUT)))
    });
    let exec = fake.platform().exec;
    let output = exec.run(command(&dir, "ci", "/bin/chatty")).await.unwrap();
    assert_eq!(output.stdout.len(), MOST_OUTPUT);
    assert!(output.stdout.ends_with(b"aend"));
}

#[tokio::test]
async fn run_43_only_the_services_of_runners_are_seen_and_touched() {
    let (dir, fake) = machine();
    fake.add_user("ci");
    let supervisor = fake.platform().supervisor;
    let ours = "tech.nickjones.fartlek.runner.web";
    let theirs = ["com.example.web", "tech.nickjones.fartlek.daemon", "web"];
    for label in theirs {
        fake.plant_service(label, service(&dir, "web", "ci"));
    }
    let web = name("web");
    assert_eq!(supervisor.list().await.unwrap(), []);
    assert_eq!(supervisor.inspect(&web).await.unwrap(), None);
    let gone = Err(Error::NoSuchService(web.clone()));
    assert_eq!(supervisor.stop(&web).await, gone);
    assert_eq!(supervisor.remove(&web).await, gone);

    fake.plant_service(ours, service(&dir, "web", "ci"));
    assert_eq!(supervisor.list().await.unwrap(), [name("web")]);
    supervisor.remove(&web).await.unwrap();
    assert_eq!(fake.running_service(ours), None);
    for label in theirs {
        assert!(fake.running_service(label).is_some(), "{label}");
    }
}

/// What these mean on a real Mac is for F-030b to prove.
#[tokio::test]
async fn acc_1_acc_22_a_user_that_is_made_has_no_rights_and_cannot_sign_in() {
    let (dir, fake) = machine();
    fake.add_user("ci");
    let platform = fake.platform();
    let wanted = managed(&dir, "_fartlek-ci");
    let made = platform.managed_users.ensure(&wanted).await.unwrap();
    assert_eq!((&made.name, &made.home), (&wanted.name, &wanted.home));
    assert!(!made.administrator && !made.in_control_group && !made.is_root());
    let found = platform.accounts.user("_fartlek-ci").await.unwrap();
    assert_eq!(found, Some(made.clone()));
    assert!(!wanted.home.exists(), "its home is only named");

    let details = fake.made_user("_fartlek-ci").unwrap();
    assert!(details.hidden && !details.has_password && !details.can_sign_in);
    assert_eq!(details.other_groups, [] as [u32; 0]);
    // Its primary group is nobody else's.
    let others = fake.users().into_iter().filter(|user| *user != made);
    for other in others {
        assert_ne!((other.uid, other.gid), (made.uid, made.gid));
        assert_ne!(other.gid, made.gid);
    }
}

#[tokio::test]
async fn acc_21_a_user_without_the_mark_is_neither_taken_nor_deleted() {
    let (dir, fake) = machine();
    let users = fake.platform().managed_users;
    let wanted = managed(&dir, "_fartlek-ci");
    let exists = Err(Error::UserExists(wanted.name.clone()));
    // Somebody else's, and then one that Fartlek made for something else.
    fake.add_user("_fartlek-ci");
    for _ in 0..2 {
        let before = fake.users();
        assert_eq!(users.ensure(&wanted).await, exists);
        assert_eq!(users.find(&wanted.name, &wanted.mark).await, Ok(None));
        assert_eq!(users.delete(&wanted.name, &wanted.mark).await, Ok(false));
        assert_eq!(fake.users(), before);
        fake.remove_user("_fartlek-ci");
        let other = ManagedUser {
            mark: Mark::new(8),
            ..wanted.clone()
        };
        users.ensure(&other).await.unwrap();
    }
}

/// Also for whoever has only the machine, and not the marks.
#[tokio::test]
async fn cli_55_the_users_that_fartlek_made_are_listed_and_no_others() {
    let (dir, fake) = machine();
    let users = fake.platform().managed_users;
    fake.add_user("_fartlek-theirs");
    assert_eq!(users.list().await, Ok(vec![]));
    let wanted = managed(&dir, "_fartlek-ci");
    users.ensure(&wanted).await.unwrap();
    let again = FakePlatform::new(dir.path()).unwrap().platform();
    for users in [&users, &again.managed_users] {
        assert_eq!(users.list().await, Ok(vec!["_fartlek-ci".to_owned()]));
    }
    users.delete(&wanted.name, &wanted.mark).await.unwrap();
    assert_eq!(users.list().await, Ok(vec![]));
}

#[tokio::test]
async fn acc_25_a_user_that_was_half_made_is_finished_and_nothing_is_done_twice() {
    let (dir, fake) = machine();
    let users = fake.platform().managed_users;
    let wanted = managed(&dir, "_fartlek-ci");
    let half = fake.half_make_user(&wanted).unwrap();
    assert!(!fake.made_user("_fartlek-ci").unwrap().hidden);
    for _ in 0..2 {
        assert_eq!(users.ensure(&wanted).await, Ok(half.clone()));
        let found = users.find(&wanted.name, &wanted.mark).await;
        assert_eq!(found, Ok(Some(half.clone())));
        let details = fake.made_user("_fartlek-ci").unwrap();
        assert!(details.hidden && !details.has_password && !details.can_sign_in);
        assert_eq!(details.other_groups, [] as [u32; 0]);
    }
    for _ in 0..2 {
        assert_eq!(users.delete(&wanted.name, &wanted.mark).await, Ok(true));
        assert_eq!(fake.made_user("_fartlek-ci"), None);
    }

    // It can have the id again that it had, unless that is somebody's by now.
    let again = ManagedUser {
        uid: Some(half.uid),
        ..wanted
    };
    assert_eq!(users.ensure(&again).await, Ok(half));
    let taken = ManagedUser {
        name: "_fartlek-other".to_owned(),
        ..again
    };
    let refused = users.ensure(&taken).await.unwrap_err();
    assert!(refused.to_string().contains("another user has the id"));
}

#[tokio::test]
async fn dmn_8_users_that_were_made_are_there_when_the_machine_is_started_again() {
    let (dir, fake) = machine();
    let ci = fake.add_user("ci");
    let wanted = managed(&dir, "_fartlek-ci");
    let users = fake.platform().managed_users;
    let made = users.ensure(&wanted).await.unwrap();
    let details = fake.made_user("_fartlek-ci");

    let again = FakePlatform::new(dir.path()).unwrap();
    assert_eq!(user(&again, "_fartlek-ci"), made);
    assert_eq!(again.made_user("_fartlek-ci"), details);
    // Whatever Fartlek made, the ids of the others stay as they were.
    assert_eq!(again.add_user("ci"), ci);
    let users = again.platform().managed_users;
    assert_eq!(users.delete(&wanted.name, &wanted.mark).await, Ok(true));
    let empty = FakePlatform::new(dir.path()).unwrap();
    assert_eq!(empty.made_user("_fartlek-ci"), None);
}

/// It works on no files. `commands_that_must_not_run_are_refused` has another program there.
#[tokio::test]
async fn sto_26_only_kill_runs_outside_the_machine_s_directory_and_only_in_the_root() {
    let (dir, fake) = machine();
    fake.add_user("ci");
    fake.add_program("/bin/kill", |_, _| async { printed("") });
    let exec = fake.platform().exec;
    let kill = |working_dir: &str| Command {
        working_dir: working_dir.into(),
        ..command(&dir, "ci", "/bin/kill")
    };
    assert!(exec.run(kill("/")).await.unwrap().success());
    exec.run(kill("/usr")).await.unwrap_err();
}

#[tokio::test]
async fn gui_16_users_sign_in_and_out() {
    let dir = TempDir::new().unwrap();
    let fake = FakePlatform::new(dir.path()).unwrap();
    let (ci, web) = (fake.add_user("ci"), fake.add_user("web"));
    let sessions = fake.platform().sessions;
    assert_eq!(sessions.is_signed_in(ci.uid).await, Ok(false));
    fake.set_signed_in(ci.uid, true);
    assert_eq!(sessions.is_signed_in(ci.uid).await, Ok(true));
    assert_eq!(sessions.is_signed_in(web.uid).await, Ok(false));
    fake.set_signed_in(ci.uid, false);
    assert_eq!(sessions.is_signed_in(ci.uid).await, Ok(false));
}

#[tokio::test]
async fn gui_10_gui_11_a_service_in_a_session_comes_and_goes_with_it() {
    let dir = TempDir::new().unwrap();
    let fake = FakePlatform::new(dir.path()).unwrap();
    let ci = fake.add_user("ci");
    let supervisor = fake.platform().supervisor;
    let (mac, web) = (name("mac"), name("web"));
    let in_session = ServiceSpec {
        session: Some(ci.uid),
        ..service(&dir, "mac", "ci")
    };
    supervisor.create(in_session).await.unwrap();
    supervisor.create(service(&dir, "web", "ci")).await.unwrap();
    supervisor.start(&web).await.unwrap();
    supervisor.start(&mac).await.unwrap_err();
    fake.set_signed_in(ci.uid, true);
    supervisor.start(&mac).await.unwrap();
    let running = status(ServiceState::Running, 1);
    assert_eq!(supervisor.inspect(&mac).await, Ok(running));
    fake.set_signed_in(ci.uid, false);
    let state = |status: Option<ServiceStatus>| status.unwrap().state;
    assert_eq!(
        state(supervisor.inspect(&mac).await.unwrap()),
        ServiceState::Stopped
    );
    assert_eq!(supervisor.inspect(&web).await, Ok(running));
}

#[tokio::test]
async fn lnx_63_lnx_64_a_machine_gets_the_translator_only_where_there_is_one() {
    let (dir, fake) = machine();
    let run = async |translator| {
        let (_console, guest) = std::io::pipe().expect("a pipe");
        let (network, _gateway) = std::io::pipe().expect("a pipe");
        let machine = MachineSpec {
            kernel: dir.path().join("kernel"),
            initrd: dir.path().join("initrd"),
            command_line: String::new(),
            cpus: 1,
            memory: 1 << 30,
            disk: dir.path().join("disk"),
            settings: dir.path().join("settings"),
            network: network.into(),
            network_address: [2; 6],
            translator,
            console: guest.into(),
        };
        fake.platform().machines.run(machine).await
    };
    assert_eq!(fake.platform().machines.has_translator(), Ok(true));
    assert_eq!(run(true).await, Ok(()));

    fake.set_translator(false);
    assert_eq!(fake.platform().machines.has_translator(), Ok(false));
    assert!(
        run(true)
            .await
            .unwrap_err()
            .to_string()
            .contains("translator")
    );
    assert_eq!(run(false).await, Ok(()));
}
