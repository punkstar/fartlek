//! The pretend machine's services, when they are real processes.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fartlek_platform::fake::{FakePlatform, Pace};
use fartlek_platform::{
    Environment, ServiceName, ServiceSpec, ServiceState, ServiceStatus, Supervisor,
};
use tempfile::TempDir;
use tokio::runtime::Runtime;

const QUICK: Pace = Pace {
    restart_after: Duration::from_millis(300),
    stop_grace: Duration::from_secs(20),
};

struct Machine {
    dir: TempDir,
}

/// A daemon on the machine, as far as its services can tell. Ending it is dropping it.
struct Daemon {
    fake: FakePlatform,
    supervisor: Arc<dyn Supervisor>,
    runtime: Runtime,
}

fn machine() -> Machine {
    let dir = tempfile::tempdir().expect("a temporary directory");
    fs::create_dir(dir.path().join("runner")).expect("a runner's directory");
    Machine { dir }
}

fn web() -> ServiceName {
    "web".parse().expect("a good name")
}

impl Machine {
    fn daemon(&self, pace: Pace) -> Daemon {
        let runtime = Runtime::new().expect("a runtime");
        let fake = FakePlatform::new(self.dir.path()).expect("a pretend machine");
        fake.add_user("ci");
        fake.set_pace(pace);
        let entered = runtime.enter();
        fake.run_services().expect("services");
        drop(entered);
        Daemon {
            supervisor: fake.platform().supervisor,
            fake,
            runtime,
        }
    }

    /// A service that runs this script.
    fn service(&self, script: &str) -> ServiceSpec {
        let mut env = Environment::new();
        env.set("PATH", "/usr/bin:/bin");
        env.set("GREETING", "two\nlines");
        ServiceSpec {
            name: web(),
            user: "ci".to_owned(),
            session: None,
            program: "/bin/sh".into(),
            args: ["-c", script, "sh", "an argument"].map(Into::into).to_vec(),
            env,
            working_dir: self.dir.path().join("runner"),
            output: self.output(),
        }
    }

    fn output(&self) -> PathBuf {
        self.dir.path().join("web.log")
    }

    fn printed(&self) -> String {
        fs::read_to_string(self.output()).unwrap_or_default()
    }

    fn wait_for(&self, text: &str) {
        wait_until(text, || self.printed().contains(text));
    }
}

/// Leaves no process behind, however the test ended.
impl Drop for Machine {
    fn drop(&mut self) {
        let daemon = self.daemon(QUICK);
        let web = web();
        let removed = daemon.supervisor.remove(&web);
        let _ = daemon.runtime.block_on(removed);
    }
}

impl Daemon {
    fn start(&self, spec: ServiceSpec) {
        let name = spec.name.clone();
        let started = async {
            self.supervisor.create(spec).await?;
            self.supervisor.start(&name).await
        };
        self.runtime.block_on(started).expect("it starts");
    }

    fn stop(&self) {
        let stopped = self.runtime.block_on(self.supervisor.stop(&web()));
        stopped.expect("it stops");
    }

    fn status(&self) -> Option<ServiceStatus> {
        let status = self.runtime.block_on(self.supervisor.inspect(&web()));
        status.expect("a status")
    }

    fn is(&self, state: ServiceState, runs: u32) -> bool {
        self.status() == Some(ServiceStatus { state, runs })
    }
}

fn wait_until(what: &str, is_so: impl Fn() -> bool) {
    let given_up = Instant::now() + Duration::from_secs(20);
    while !is_so() {
        assert!(Instant::now() < given_up, "it never came to {what:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// It prints its number and goes on until it is told to stop.
const PATIENT: &str = "trap 'echo asked; exit 0' TERM\necho \"started $$.\"\n\
                       while :; do sleep 0.05; done";

#[test]
fn run_30_a_service_runs_what_it_was_described_as_and_nothing_leaks_in() {
    let machine = machine();
    let daemon = machine.daemon(QUICK);
    let script = "pwd; echo \"$1\"; env; cat; echo out >&2; sleep 60";
    daemon.start(machine.service(script));
    machine.wait_for("out\n");
    let printed = machine.printed();
    let dir = fs::canonicalize(machine.dir.path().join("runner")).unwrap();
    let start = format!("{}\nan argument\n", dir.display());
    assert!(printed.starts_with(&start), "{printed}");
    assert!(printed.contains("GREETING=two\nlines\n"), "{printed}");
    // This process has variables that the shell does not make.
    assert!(std::env::var("CARGO_PKG_NAME").is_ok());
    assert!(!printed.contains("CARGO"), "{printed}");
    assert!(daemon.is(ServiceState::Running, 1));
    daemon.stop();
    assert!(daemon.is(ServiceState::Stopped, 1));
}

#[test]
fn run_35_a_service_that_dies_is_started_again_and_not_sooner_than_it_may() {
    let machine = machine();
    let daemon = machine.daemon(QUICK);
    daemon.start(machine.service("echo started; exit 0"));
    for deaths in 1..=3 {
        wait_until("dying", || daemon.is(ServiceState::Restarting, deaths));
        let died = Instant::now();
        wait_until("being started again", || {
            daemon.status().is_some_and(|status| status.runs > deaths)
        });
        // It was seen a moment after it happened.
        let waited = died.elapsed() + Duration::from_millis(100);
        assert!(waited >= QUICK.restart_after, "only {waited:?}");
    }
    daemon.stop();
    let started = machine.printed();
    std::thread::sleep(QUICK.restart_after * 2);
    assert_eq!(machine.printed(), started, "it was stopped");
}

#[test]
fn run_35_a_program_that_is_not_there_is_a_death_and_its_output_says_why() {
    let machine = machine();
    let daemon = machine.daemon(QUICK);
    daemon.start(ServiceSpec {
        program: "/absent".into(),
        ..machine.service("")
    });
    wait_until("dying twice", || daemon.is(ServiceState::Restarting, 2));
    let printed = machine.printed();
    assert!(printed.contains("Could not start \"/absent\""), "{printed}");
}

#[test]
fn run_53_a_service_is_asked_first_and_killed_only_when_its_time_is_up() {
    let machine = machine();
    let daemon = machine.daemon(QUICK);
    daemon.start(machine.service(PATIENT));
    machine.wait_for("started");
    daemon.stop();
    machine.wait_for("asked");

    let grace = Duration::from_millis(300);
    daemon.fake.set_pace(Pace {
        stop_grace: grace,
        ..QUICK
    });
    let web = web();
    let removed = daemon.supervisor.remove(&web);
    daemon.runtime.block_on(removed).unwrap();
    // It ignores the signal, and so does what it started.
    let script = "trap '' TERM; (while :; do echo alive; sleep 0.05; done) & echo ready; wait";
    daemon.start(machine.service(script));
    machine.wait_for("ready");
    let asked = Instant::now();
    daemon.stop();
    assert!(asked.elapsed() >= grace, "it was not given its time");
    let printed = machine.printed();
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(machine.printed(), printed, "something was left running");
}

#[test]
fn dmn_6_a_service_goes_on_without_the_daemon_and_the_next_one_finds_it() {
    let machine = machine();
    let daemon = machine.daemon(QUICK);
    let spec = machine.service(PATIENT);
    daemon.start(spec.clone());
    machine.wait_for("started");
    let before = machine.printed();
    drop(daemon);

    let daemon = machine.daemon(QUICK);
    assert!(daemon.is(ServiceState::Running, 1));
    assert_eq!(daemon.fake.service(&web()), Some(spec));
    std::thread::sleep(QUICK.restart_after * 2);
    assert_eq!(machine.printed(), before, "it is the same process");

    // It looks after it as if it had started it.
    assert!(daemon.fake.kill_service(&web()));
    wait_until("a second run", || daemon.is(ServiceState::Running, 2));
    drop(daemon);
    let daemon = machine.daemon(QUICK);
    // The script has to have got as far as setting its trap.
    wait_until("a second start", || {
        machine.printed().matches("started").count() == 2
    });
    daemon.stop();
    assert!(machine.printed().ends_with("asked\n"));
    drop(daemon);
    assert!(machine.daemon(QUICK).is(ServiceState::Stopped, 2));
}

/// A machine that is switched off and on again is one whose processes are gone (RUN-32).
#[test]
fn run_32_run_35_what_died_while_no_daemon_ran_is_started_again() {
    let machine = machine();
    let daemon = machine.daemon(QUICK);
    let script = "echo started; while [ ! -e go ]; do sleep 0.05; done; echo ended";
    daemon.start(machine.service(script));
    machine.wait_for("started");
    drop(daemon);
    fs::write(machine.dir.path().join("runner/go"), "").unwrap();
    machine.wait_for("ended");

    let daemon = machine.daemon(QUICK);
    assert!(daemon.is(ServiceState::Restarting, 1));
    wait_until("another run", || daemon.status().unwrap().runs > 1);
}
