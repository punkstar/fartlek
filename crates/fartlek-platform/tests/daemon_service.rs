//! The service of the daemon itself on the pretend machine, in memory and as a real process.

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fartlek_platform::fake::{Call, FakePlatform, Pace};
use fartlek_platform::{
    DAEMON_SERVICE, DaemonService, DaemonServiceStatus, Environment, Error, ServiceName,
    ServiceSpec,
};
use tempfile::TempDir;

/// The service gives its program `daemon run …`, so a shell runs the file called `daemon` in the
/// machine's directory.
const SHELL: &str = "/bin/sh";
const OTHER_SHELL: &str = "/bin/bash";

const PATIENT: &str = "trap 'echo asked; exit 0' TERM\necho \"started $$ $*.\"\n\
                       while :; do sleep 0.05; done";
const STUBBORN: &str = "trap '' TERM\necho started.\nwhile :; do sleep 0.05; done";

struct Machine {
    dir: TempDir,
}

fn machine(script: &str) -> Machine {
    let dir = tempfile::tempdir().expect("a directory");
    fs::write(dir.path().join("daemon"), script).expect("a script");
    Machine { dir }
}

impl Machine {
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

fn runs(program: &str) -> Option<DaemonServiceStatus> {
    is(program, true)
}

fn is(program: &str, running: bool) -> Option<DaemonServiceStatus> {
    Some(DaemonServiceStatus {
        program: program.into(),
        running,
    })
}

#[tokio::test]
async fn dmn_2_an_installed_daemon_goes_on_when_the_command_has_ended() {
    let machine = machine(PATIENT);
    assert_eq!(machine.command().inspect().await.unwrap(), None);
    machine.command().install(Path::new(SHELL)).await.unwrap();
    machine.wait_for("started", 1);
    assert_eq!(machine.command().inspect().await.unwrap(), runs(SHELL));
    // It can only manage the machine it was installed on.
    let dir = machine.dir.path().display();
    let arguments = format!(" run --simulate --dir {dir}.\n");
    assert!(machine.printed().ends_with(&arguments));

    // A second time disturbs nothing.
    machine.command().install(Path::new(SHELL)).await.unwrap();
    assert_eq!(machine.printed().matches("started").count(), 1);
    assert!(!machine.printed().contains("asked"));

    machine.command().remove().await.unwrap();
    assert_eq!(machine.printed().matches("asked").count(), 1);
    assert_eq!(machine.command().inspect().await.unwrap(), None);
    machine.command().remove().await.unwrap();
    let left = fs::read_dir(machine.dir.path()).unwrap();
    let mut left: Vec<_> = left.map(|entry| entry.unwrap().file_name()).collect();
    left.sort();
    assert_eq!(left, ["daemon", "daemon.log"]);
}

#[tokio::test]
async fn dmn_2_another_program_takes_the_place_of_the_one_that_was_installed() {
    let machine = machine(PATIENT);
    machine.command().install(Path::new(SHELL)).await.unwrap();
    machine.wait_for("started", 1);
    let other = Path::new(OTHER_SHELL);
    machine.command().install(other).await.unwrap();
    machine.wait_for("started", 2);
    assert_eq!(machine.printed().matches("asked").count(), 1);
    let found = machine.command().inspect().await.unwrap();
    assert_eq!(found, runs(OTHER_SHELL));
}

#[tokio::test]
async fn dmn_2_a_restart_waits_for_the_old_daemon_and_starts_one_that_died() {
    let machine = machine(PATIENT);
    let refused = machine.command().restart().await;
    assert_eq!(refused, Err(Error::DaemonNotInstalled));

    machine.command().install(Path::new(SHELL)).await.unwrap();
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
    while machine.command().inspect().await.unwrap() != is(SHELL, false) {
        assert!(Instant::now() < given_up, "it never died");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    machine.command().install(Path::new(SHELL)).await.unwrap();
    machine.wait_for("started", 3);
    assert_eq!(machine.command().inspect().await.unwrap(), runs(SHELL));
}

#[tokio::test]
async fn dmn_2_a_daemon_that_does_not_end_is_killed() {
    let machine = machine(STUBBORN);
    machine.command().install(Path::new(SHELL)).await.unwrap();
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
    let daemon = Path::new("/usr/local/bin/fartlek");
    platform.daemon_service.install(daemon).await.unwrap();
    assert!(fake.running_service(DAEMON_SERVICE).is_some());
    assert_eq!(platform.supervisor.list().await.unwrap(), []);

    // Not even a runner that is called the same.
    let name: ServiceName = "daemon".parse().unwrap();
    assert_eq!(platform.supervisor.inspect(&name).await.unwrap(), None);
    let runner = ServiceSpec {
        name: name.clone(),
        user: "ci".to_owned(),
        program: daemon.to_owned(),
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
    machine.command().install(Path::new(SHELL)).await.unwrap();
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
    let program = Path::new("/usr/local/bin/fartlek");
    fake.fail_next_after(Call::InstallDaemon);
    service.install(program).await.unwrap_err();
    service.install(program).await.unwrap();
    let found = service.inspect().await.unwrap().unwrap();
    assert!(found.running && found.program == program);
    service.restart().await.unwrap();
    fake.fail_next_after(Call::RemoveDaemon);
    service.remove().await.unwrap_err();
    service.remove().await.unwrap();
    assert_eq!(service.inspect().await.unwrap(), None);
    assert_eq!(service.restart().await, Err(Error::DaemonNotInstalled));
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
