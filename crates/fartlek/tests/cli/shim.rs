//! The shim, run as a runner's service runs it, with small scripts in the place of GitHub's
//! runner.

use std::fs;
use std::os::unix::fs::{PermissionsExt, chown};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use rustix::process::{
    Pid, Signal, geteuid, kill_process, kill_process_group, test_kill_process_group,
};
use tempfile::TempDir;

/// Somebody who is not root, for when these tests are.
const NOBODY: u32 = 65534;

/// A runner's directory with a `run.sh`, and the service that runs the shim in it.
struct Service {
    dir: TempDir,
    command: Command,
}

fn service(run: &str) -> Service {
    let dir = tempfile::tempdir().expect("a directory");
    let script = dir.path().join("run.sh");
    fs::write(&script, run).expect("run.sh written");
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("run.sh made a program");
    let mut command = Command::new(env!("CARGO_BIN_EXE_fartlek"));
    command
        .args(["shim", "web"])
        .current_dir(dir.path())
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("FARTLEK_RUNNER_ENV", "PATH,HOME")
        .stdin(Stdio::null());
    if geteuid().is_root() {
        chown(dir.path(), Some(NOBODY), Some(NOBODY)).expect("a directory given away");
        command.uid(NOBODY).gid(NOBODY);
    }
    Service { dir, command }
}

impl Service {
    fn start(&mut self) -> Shim {
        let log = self.dir.path().join("log");
        let stdout = fs::File::create(log).expect("a log");
        let stderr = stdout.try_clone().expect("the log again");
        let shim = self
            .command
            .stdout(stdout)
            .stderr(stderr)
            .spawn()
            .expect("the shim runs");
        Shim(shim)
    }

    fn log(&self) -> String {
        fs::read_to_string(self.dir.path().join("log")).expect("the log")
    }

    fn wait_for(&self, text: &str) {
        wait_until(text, || self.log().contains(text));
    }
}

fn wait_until(what: &str, is_so: impl Fn() -> bool) {
    let given_up = Instant::now() + Duration::from_secs(20);
    while !is_so() {
        assert!(Instant::now() < given_up, "it never came to {what:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

struct Shim(Child);

impl Shim {
    fn signal(&self, signal: Signal) {
        kill_process(Pid::from_child(&self.0), signal).expect("a signal sent");
    }

    /// Waits for its end, but not for ever.
    fn code(&mut self) -> Option<i32> {
        let given_up = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(ended) = self.0.try_wait().expect("whether it has ended") {
                return ended.code();
            }
            assert!(Instant::now() < given_up, "the shim never ended");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Shim {
    fn drop(&mut self) {
        // With the runner, if the shim got as far as leading a group.
        let _ = kill_process_group(Pid::from_child(&self.0), Signal::KILL);
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn run_31_the_shim_ends_when_the_runner_does_with_the_same_code() {
    for (script, code) in [
        ("#!/bin/sh\necho started\nexit 0\n", 0),
        ("#!/bin/sh\necho started\nexit 7\n", 7),
        ("#!/bin/sh\necho started\nkill -9 $$\n", 137),
    ] {
        let mut service = service(script);
        assert_eq!(service.start().code(), Some(code), "{}", service.log());
        assert_eq!(service.log(), "started\n");
    }
}

/// Three processes that wait for each other as GitHub's do: `run.sh`, `run-helper.sh` and the
/// listener. Only the last knows what to do with a SIGINT, and it takes a while.
///
/// The real listener has to connect to GitHub before it listens. This one waits a moment too: a
/// shell that has started a program and does not yet wait for it is ended by a SIGINT.
const LIKE_GITHUB_S: &str = r#"#!/bin/bash
cat > helper.sh <<'HELPER'
#!/bin/bash
bash listener.sh
echo "the listener ended with $?"
HELPER
cat > listener.sh <<'LISTENER'
trap 'echo Exiting...; sleep 0.2; echo ended its session; exit 0' INT
sleep 0.5
echo Listening
while :; do sleep 0.05; done
LISTENER
bash helper.sh
echo "the helper ended with $?"
exit 5
"#;

#[test]
fn run_31_a_signal_reaches_the_listener_behind_the_shells() {
    for signal in [Signal::TERM, Signal::INT, Signal::HUP, Signal::QUIT] {
        let mut service = service(LIKE_GITHUB_S);
        let mut shim = service.start();
        service.wait_for("Listening");
        shim.signal(signal);
        assert_eq!(shim.code(), Some(5), "{signal:?}: {}", service.log());
        let said = "Listening\nExiting...\nended its session\nthe listener ended with 0\n\
                    the helper ended with 0\n";
        assert_eq!(service.log(), said, "{signal:?}");
        let group = Pid::from_child(&shim.0);
        assert!(test_kill_process_group(group).is_err(), "it left something");
    }
}

/// What the runner prints when it stops has to be all there.
#[test]
fn run_31_the_shim_waits_for_a_runner_that_does_not_want_to_stop() {
    let script = "#!/bin/bash\ntrap 'echo no' INT\necho Listening\n\
                  while [ ! -e enough ]; do sleep 0.05; done\nexit 3\n";
    let mut service = service(script);
    let mut shim = service.start();
    service.wait_for("Listening");
    shim.signal(Signal::TERM);
    service.wait_for("no\n");
    // It asks again when it is asked again.
    shim.signal(Signal::TERM);
    service.wait_for("no\nno\n");
    assert_eq!(shim.0.try_wait().unwrap(), None);
    fs::write(service.dir.path().join("enough"), "").unwrap();
    assert_eq!(shim.code(), Some(3));
}

#[test]
fn run_33_the_runner_gets_what_the_service_lists_and_nothing_else() {
    let mut service = service("#!/bin/sh\nexec /usr/bin/env\n");
    service.command.env("HOME", "/home/of ci");
    service
        .command
        .env("XPC_SERVICE_NAME", "from the service manager");
    let mut shim = service.start();
    assert_eq!(shim.code(), Some(0), "{}", service.log());
    let log = service.log();
    let mut env: Vec<_> = log
        .lines()
        // The shell's own.
        .filter(|line| {
            !["PWD=", "SHLVL=", "_=", "OLDPWD="]
                .iter()
                .any(|own| line.starts_with(own))
        })
        .collect();
    env.sort_unstable();
    assert_eq!(env, ["HOME=/home/of ci", "PATH=/usr/bin:/bin"]);
}

#[test]
fn run_31_only_a_service_runs_the_shim_and_never_as_root() {
    let mut by_hand = service("#!/bin/sh\necho started\n");
    by_hand.command.env_remove("FARTLEK_RUNNER_ENV");
    assert_eq!(by_hand.start().code(), Some(1));
    assert_eq!(
        by_hand.log(),
        "error: Could not run the runner `web`, because only a runner's service can run this.\n  \
         Start the runner with `fartlek start web`.\n"
    );

    // Whoever is not root cannot become it. `fartlek-daemon` has a test for them.
    if geteuid().is_root() {
        let mut as_root = service("#!/bin/sh\necho started\n");
        as_root.command.uid(0).gid(0);
        assert_eq!(as_root.start().code(), Some(1));
        assert!(as_root.log().contains("run as root"), "{}", as_root.log());
        assert!(!as_root.log().contains("started"), "{}", as_root.log());
    }
}

#[test]
fn run_31_a_runner_without_its_files_is_said_to_need_repair() {
    let mut service = service("");
    fs::remove_file(service.dir.path().join("run.sh")).unwrap();
    assert_eq!(service.start().code(), Some(1));
    assert!(
        service.log().contains("`fartlek repair web`"),
        "{}",
        service.log()
    );
}

/// The pretend runner, in the place of GitHub's.
mod pretend {
    use fartlek_core::pretend::Order;

    use super::*;

    fn pretend_runner() -> Service {
        let program = env!("CARGO_BIN_EXE_fartlek");
        let service = service(&format!(
            "#!/bin/sh\nexec '{program}' pretend-runner \"$0\"\n"
        ));
        for file in [".runner", ".credentials"] {
            fs::write(service.dir.path().join(file), "").expect("a registration");
        }
        service
    }

    fn order(dir: &Path, order: &Order) {
        let written = dir.join("order");
        fs::write(&written, order.line()).expect("an order written");
        fs::rename(written, dir.join(".pretend-order")).expect("an order given");
        wait_until("being carried out", || !dir.join(".pretend-order").exists());
    }

    /// The lines without their times, which have to be there.
    fn lines(log: &str) -> Vec<String> {
        let without_time = |line: &str| match line.split_once("Z: ") {
            Some((time, rest)) => {
                assert_eq!(time.len(), "2026-12-29 17:18:00".len(), "{line}");
                assert_eq!(time.as_bytes()[10], b' ', "{line}");
                format!("<time>: {rest}")
            }
            None => line.to_owned(),
        };
        log.lines()
            .filter(|line| !line.is_empty())
            .map(without_time)
            .collect()
    }

    #[test]
    fn run_31_it_prints_what_the_real_one_does_and_stops_when_asked() {
        let mut service = pretend_runner();
        let mut shim = service.start();
        service.wait_for("Listening for Jobs");
        order(
            service.dir.path(),
            &Order::StartJob("build / test".to_owned()),
        );
        order(
            service.dir.path(),
            &Order::FinishJob("Succeeded".to_owned()),
        );
        order(service.dir.path(), &Order::StartJob("deploy".to_owned()));
        shim.signal(Signal::TERM);
        assert_eq!(shim.code(), Some(0));
        assert_eq!(
            lines(&service.log()),
            [
                "√ Connected to GitHub",
                "<time>: Listening for Jobs",
                "<time>: Running job: build / test",
                "<time>: Job build / test completed with result: Succeeded",
                "<time>: Running job: deploy",
                "Exiting...",
                "<time>: Job deploy completed with result: Canceled",
                "Runner listener exit with 0 return code, stop the service, no retry needed.",
                "Exiting runner...",
            ]
        );
        let known = include_str!("../../../../specs/runners/upstream.md");
        for line in [
            "`√ Connected to GitHub`",
            "`<time>: Listening for Jobs`",
            "`<time>: Running job: <job name>`",
            "`<time>: Job <job name> completed with result: <result>`",
        ] {
            assert!(known.contains(line), "{line}");
        }
    }

    #[test]
    fn it_can_be_told_to_die_and_to_refuse_and_ends_with_its_directory() {
        let mut service = pretend_runner();
        let mut shim = service.start();
        service.wait_for("Listening for Jobs");
        order(service.dir.path(), &Order::End(9));
        assert_eq!(shim.code(), Some(9));

        let mut shim = service.start();
        service.wait_for("Listening for Jobs");
        order(service.dir.path(), &Order::RefuseToStop);
        shim.signal(Signal::TERM);
        service.wait_for("refuse");
        assert_eq!(shim.0.try_wait().unwrap(), None);
        service.dir.close().unwrap();
        assert_eq!(shim.code(), Some(0), "it outlived its machine");
    }

    #[test]
    fn it_does_not_run_without_a_registration() {
        let mut service = pretend_runner();
        fs::remove_file(service.dir.path().join(".runner")).unwrap();
        assert_eq!(service.start().code(), Some(0));
        assert!(
            service.log().starts_with("Not configured."),
            "{}",
            service.log()
        );
    }
}
