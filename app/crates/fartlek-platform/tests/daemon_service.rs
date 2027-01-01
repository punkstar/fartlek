//! The service of the daemon itself on the pretend machine, in memory and as a real process.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use fartlek_platform::fake::{Call, FakePlatform, Pace};
use fartlek_platform::{
    DAEMON_SERVICE, DaemonService, DaemonServiceStatus, Environment, Error, ServiceName,
    ServiceSpec,
};
use tempfile::TempDir;

const PATIENT: &str = "#!/bin/sh\ntrap 'echo asked; exit 0' TERM\necho \"started $$ $0 $*.\"\n\
                       while :; do sleep 0.05; done";
const STUBBORN: &str = "#!/bin/sh\ntrap '' TERM\necho started.\nwhile :; do sleep 0.05; done";

struct Machine {
    dir: TempDir,
}

fn machine(script: &str) -> Machine {
    let dir = tempfile::tempdir().expect("a directory");
    let machine = Machine { dir };
    machine.write_program(script);
    machine
}

impl Machine {
    /// The program that somebody installs, which is not in a place of root's.
    fn program(&self) -> PathBuf {
        self.dir.path().join("fartlek")
    }

    /// It needs no right to run, because it is never run where it is.
    fn write_program(&self, script: &str) {
        fs::write(self.program(), script).expect("a script");
    }

    /// Where the copy goes that the service runs.
    fn copy(&self) -> PathBuf {
        self.dir.path().join("program/fartlek")
    }

    async fn install(&self) {
        self.install_as("0.1.0").await;
    }

    async fn install_as(&self, version: &str) {
        let installed = self.command().install(&self.program(), version).await;
        installed.expect("an installed daemon");
    }

    fn is(&self, running: bool) -> Option<DaemonServiceStatus> {
        Some(DaemonServiceStatus {
            program: self.copy(),
            version: Some("0.1.0".to_owned()),
            running,
        })
    }

    /// What one command sees. Each has a pretend machine of its own in the same directory.
    fn command(&self) -> Arc<dyn DaemonService> {
        self.command_with(Duration::from_secs(20))
    }

    fn command_with(&self, stop_grace: Duration) -> Arc<dyn DaemonService> {
        let fake = FakePlatform::new(self.dir.path()).expect("a machine");
        fake.act_for_a_command();
        fake.set_pace(Pace {
            stop_grace,
            ..Pace::default()
        });
        fake.platform().daemon_service
    }

    fn printed(&self) -> String {
        fs::read_to_string(self.dir.path().join("daemon.log")).unwrap_or_default()
    }

    /// Waits until a process has got this far for the `count`th time.
    fn wait_for(&self, text: &str, count: usize) {
        let given_up = Instant::now() + Duration::from_secs(20);
        while self.printed().matches(text).count() < count {
            assert!(Instant::now() < given_up, "{}", self.printed());
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// Leaves no process behind, however the test ended.
impl Drop for Machine {
    fn drop(&mut self) {
        let service = self.command_with(Duration::from_millis(100));
        let runtime = tokio::runtime::Runtime::new();
        let removed = std::thread::spawn(move || runtime.map(|it| it.block_on(service.remove())));
        let _ = removed.join();
    }
}

#[tokio::test]
async fn dmn_2_dmn_13_an_installed_daemon_is_a_copy_that_goes_on_when_the_command_has_ended() {
    let machine = machine(PATIENT);
    assert_eq!(machine.command().inspect().await.unwrap(), None);
    machine.install().await;
    machine.wait_for("started", 1);
    assert_eq!(machine.command().inspect().await.unwrap(), machine.is(true));
    // It runs the copy, and can only manage the machine it was installed on.
    let (copy, dir) = (machine.copy(), machine.dir.path());
    let line = format!(
        " {} daemon run --simulate --dir {}.\n",
        copy.display(),
        dir.display()
    );
    assert!(machine.printed().ends_with(&line), "{}", machine.printed());
    assert_eq!(fs::read_to_string(&copy).unwrap(), PATIENT);
    assert_eq!(
        fs::metadata(&copy).unwrap().permissions().mode() & 0o7777,
        0o755
    );

    // Whatever becomes of the program that was copied is nothing to the daemon.
    fs::remove_file(machine.program()).unwrap();
    machine.command().restart().await.unwrap();
    machine.wait_for("started", 2);

    machine.command().remove().await.unwrap();
    assert_eq!(machine.printed().matches("asked").count(), 2);
    assert_eq!(machine.command().inspect().await.unwrap(), None);
    machine.command().remove().await.unwrap();
    let left = fs::read_dir(machine.dir.path()).unwrap();
    let left: Vec<_> = left.map(|entry| entry.unwrap().file_name()).collect();
    assert_eq!(left, ["daemon.log"]);
}

#[tokio::test]
async fn dmn_13_installing_again_replaces_the_copy_and_restarts_the_daemon() {
    let machine = machine(PATIENT);
    machine.install().await;
    machine.wait_for("started", 1);
    let newer = PATIENT.replace("started", "began anew");
    machine.write_program(&newer);
    machine.install_as("0.2.0").await;
    machine.wait_for("began anew", 1);
    assert_eq!(machine.printed().matches("asked").count(), 1);
    assert_eq!(fs::read_to_string(machine.copy()).unwrap(), newer);
    let found = machine.command().inspect().await.unwrap().unwrap();
    assert_eq!(found.version.as_deref(), Some("0.2.0"));

    // Also if it is the same one.
    machine.install_as("0.2.0").await;
    machine.wait_for("began anew", 2);
    assert_eq!(machine.printed().matches("asked").count(), 2);
}

/// Nothing is stopped before the copy is whole.
#[tokio::test]
async fn dmn_13_a_program_that_cannot_be_copied_leaves_the_old_daemon_running() {
    let machine = machine(PATIENT);
    machine.install().await;
    machine.wait_for("started", 1);
    let absent = machine.dir.path().join("absent");
    for wrong in [&absent, machine.dir.path()] {
        let refused = machine.command().install(wrong, "0.2.0").await;
        assert!(matches!(refused, Err(Error::Failed { .. })), "{refused:?}");
    }
    assert_eq!(machine.command().inspect().await.unwrap(), machine.is(true));
    assert_eq!(fs::read_to_string(machine.copy()).unwrap(), PATIENT);
    assert!(!machine.printed().contains("asked"));
}

/// It got as far as the new record, and not to the copy or the process.
#[tokio::test]
async fn dmn_13_an_installation_that_was_cut_short_is_finished_by_the_next() {
    let machine = machine(PATIENT);
    let record = serde_json::json!({ "program": machine.copy(), "process": null });
    let place = machine.dir.path().join("daemon-service.json");
    fs::write(place, record.to_string()).unwrap();
    let found = machine.command().inspect().await.unwrap().unwrap();
    assert_eq!((found.version, found.running), (None, false));
    machine.install().await;
    machine.wait_for("started", 1);
    assert_eq!(machine.command().inspect().await.unwrap(), machine.is(true));
}

#[tokio::test]
async fn dmn_2_a_restart_waits_for_the_old_daemon_and_starts_one_that_died() {
    let machine = machine(PATIENT);
    let refused = machine.command().restart().await;
    assert_eq!(refused, Err(Error::DaemonNotInstalled));

    machine.install().await;
    machine.wait_for("started", 1);
    machine.command().restart().await.unwrap();
    machine.wait_for("started", 2);
    let printed = machine.printed();
    let events = printed.lines().map(|line| line.split(' ').next().unwrap());
    let events: Vec<_> = events.collect();
    assert_eq!(events, ["started", "asked", "started"]);

    // It has died, so that only its record is left, as after an install that was cut short.
    let last = printed.lines().last().unwrap();
    let process = last.split(' ').nth(1).unwrap().parse().unwrap();
    let process = rustix::process::Pid::from_raw(process).unwrap();
    rustix::process::kill_process(process, rustix::process::Signal::KILL).unwrap();
    let given_up = Instant::now() + Duration::from_secs(20);
    while machine.command().inspect().await.unwrap() != machine.is(false) {
        assert!(Instant::now() < given_up, "it never died");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    machine.install().await;
    machine.wait_for("started", 3);
    assert_eq!(machine.command().inspect().await.unwrap(), machine.is(true));
}

/// It has gone when this returns, and everything is there to start it again (DMN-14).
#[tokio::test]
async fn dmn_14_a_daemon_that_is_stopped_is_still_installed() {
    let machine = machine(PATIENT);
    machine.command().stop().await.unwrap();
    assert_eq!(machine.command().inspect().await.unwrap(), None);
    machine.install().await;
    machine.wait_for("started", 1);
    for _ in 0..2 {
        machine.command().stop().await.unwrap();
        assert_eq!(machine.printed().matches("asked").count(), 1);
        let found = machine.command().inspect().await.unwrap();
        assert_eq!(found, machine.is(false));
        assert!(machine.copy().exists());
    }
    machine.command().restart().await.unwrap();
    machine.wait_for("started", 2);
}

#[tokio::test]
async fn dmn_2_a_daemon_that_does_not_end_is_killed() {
    let machine = machine(STUBBORN);
    machine.install().await;
    machine.wait_for("started", 1);
    let hurried = machine.command_with(Duration::from_millis(200));
    hurried.remove().await.unwrap();
    assert_eq!(machine.command().inspect().await.unwrap(), None);
}

/// Neither its own service nor its absence is ever taken for a runner's.
#[tokio::test]
async fn run_43_the_daemon_s_own_service_is_not_a_runner_s() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakePlatform::new(dir.path()).unwrap();
    fake.add_user("ci");
    let platform = fake.platform();
    let daemon = dir.path().join("fartlek");
    fs::write(&daemon, "").unwrap();
    let service = &platform.daemon_service;
    service.install(&daemon, "0.1.0").await.unwrap();
    assert!(fake.running_service(DAEMON_SERVICE).is_some());
    assert_eq!(platform.supervisor.list().await.unwrap(), []);

    // Not even a runner that is called the same.
    let name: ServiceName = "daemon".parse().unwrap();
    assert_eq!(platform.supervisor.inspect(&name).await.unwrap(), None);
    let runner = ServiceSpec {
        name: name.clone(),
        user: "ci".to_owned(),
        session: None,
        program: daemon,
        args: vec![],
        env: Environment::new(),
        working_dir: dir.path().to_owned(),
        output: dir.path().join("output"),
    };
    platform.supervisor.create(runner).await.unwrap();
    platform.supervisor.start(&name).await.unwrap();
    platform.daemon_service.remove().await.unwrap();
    assert_eq!(platform.supervisor.list().await.unwrap(), [name]);
    assert_eq!(platform.daemon_service.inspect().await.unwrap(), None);
}

#[tokio::test]
async fn run_43_a_command_lists_the_services_of_runners_and_not_the_daemon_s() {
    let machine = machine(PATIENT);
    let services = machine.dir.path().join("services");
    fs::create_dir(&services).unwrap();
    for file in ["web.json", "web.lock", "api.json"] {
        fs::write(services.join(file), "").unwrap();
    }
    machine.install().await;
    let fake = FakePlatform::new(machine.dir.path()).unwrap();
    fake.act_for_a_command();
    let names = fake.platform().supervisor.list().await.unwrap();
    let names: Vec<_> = names.iter().map(ServiceName::as_str).collect();
    assert_eq!(names, ["api", "web"]);
}

#[tokio::test]
async fn in_memory_it_can_be_installed_after_any_failure() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakePlatform::new(dir.path()).unwrap();
    let service = fake.platform().daemon_service;
    let program = dir.path().join("fartlek");
    fs::write(&program, "").unwrap();
    let copy = fake.platform().layout.paths().unwrap().daemon_program;
    fake.fail_next_after(Call::InstallDaemon);
    service.install(&program, "0.1.0").await.unwrap_err();
    service.install(&program, "0.1.0").await.unwrap();
    let found = service.inspect().await.unwrap().unwrap();
    assert!(found.running && found.program == copy && copy.exists());
    service.restart().await.unwrap();
    fake.fail_next_after(Call::RemoveDaemon);
    service.remove().await.unwrap_err();
    service.remove().await.unwrap();
    assert_eq!(service.inspect().await.unwrap(), None);
    assert_eq!(service.restart().await, Err(Error::DaemonNotInstalled));
    assert!(!copy.exists());
}

#[tokio::test]
async fn cli_52_the_machine_says_whether_root_asks_and_who_can_change_a_program() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakePlatform::new(dir.path()).unwrap();
    let service = fake.platform().daemon_service;
    assert!(service.caller_is_root());
    fake.set_caller_is_root(false);
    assert!(!service.caller_is_root());

    let program = Path::new("/home/ci/bin/fartlek");
    let found = service.changeable_by_others(program).await;
    assert_eq!(found, Ok(None));
    fake.let_others_change(Path::new("/home/ci"));
    let found = service.changeable_by_others(program).await;
    assert_eq!(found, Ok(Some("/home/ci".into())));
    let elsewhere = service.changeable_by_others(Path::new("/usr/bin/fartlek"));
    assert_eq!(elsewhere.await, Ok(None));
}

/// Every implementation refuses by itself, whatever its caller has asked before.
#[tokio::test]
async fn dmn_13_root_puts_nothing_where_others_can_change_it_and_deletes_nothing_there() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("fartlek");
    fs::write(&program, "new").unwrap();
    let copy = dir.path().join("program/fartlek");
    let machine = || FakePlatform::new(dir.path()).unwrap();
    for place in [&*copy, copy.parent().unwrap(), dir.path()] {
        let fake = machine();
        let service = fake.platform().daemon_service;
        fake.let_others_change(place);
        service.install(&program, "0.1.0").await.unwrap_err();
        assert!(!copy.parent().unwrap().exists());
        assert_eq!(service.inspect().await.unwrap(), None);

        let fake = machine();
        let service = fake.platform().daemon_service;
        service.install(&program, "0.1.0").await.unwrap();
        fake.let_others_change(place);
        service.remove().await.unwrap_err();
        // A daemon that others could change does not go on.
        assert_eq!(service.inspect().await.unwrap(), None);
        assert_eq!(fs::read(&copy).unwrap(), b"new");
        machine().platform().daemon_service.remove().await.unwrap();
        assert!(!copy.exists());
    }
}
