//! The shim, run as a runner's service runs it, with small scripts in the place of GitHub's
//! runner.

use std::fs;
use std::os::unix::fs::{PermissionsExt, chown};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use fartlek_core::runner::log::{LOG_IN, RUNNER_IN, file_names};
use rustix::process::{
    Pid, Signal, geteuid, kill_process, kill_process_group, test_kill_process_group,
};
use tempfile::TempDir;

use crate::harness::{give_order, read_log};

/// Somebody who is not root, for when these tests are.
const NOBODY: u32 = 65534;

/// A runner's directory with a `run.sh`, and the service that runs the shim in it.
struct Service {
    dir: TempDir,
    logs: TempDir,
    command: Command,
}

fn service(run: &str) -> Service {
    // On a Mac, everybody's own temporary directory is closed to everybody else.
    let place = match geteuid().is_root() && cfg!(target_os = "macos") {
        true => "/private/tmp".into(),
        false => std::env::temp_dir(),
    };
    let dir = tempfile::tempdir_in(&place).expect("a directory");
    let script = dir.path().join("run.sh");
    fs::write(&script, run).expect("run.sh written");
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("run.sh made a program");
    let logs = tempfile::tempdir_in(&place).expect("another directory");
    let mut command = Command::new(env!("CARGO_BIN_EXE_fartlek"));
    command
        .args(["shim", "web"])
        .current_dir("/")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("RUNNER_FARTLEK_ENV", "PATH,HOME")
        .env(LOG_IN, logs.path())
        .env(RUNNER_IN, dir.path())
        .stdin(Stdio::null());
    // As on a real machine, the directory stays root's, if these tests are root's.
    fs::set_permissions(logs.path(), fs::Permissions::from_mode(0o711)).expect("a way through");
    let files: Vec<_> = file_names().map(|name| logs.path().join(name)).collect();
    for file in &files {
        fs::write(file, "").expect("a log");
    }
    if geteuid().is_root() {
        for path in files.iter().map(|file| &**file).chain([dir.path()]) {
            chown(path, Some(NOBODY), Some(NOBODY)).expect("something given away");
        }
        command.uid(NOBODY).gid(NOBODY);
    }
    Service { dir, logs, command }
}

impl Service {
    fn start(&mut self) -> Shim {
        let stdout = fs::File::create(self.logs.path().join("service.log")).expect("a file");
        let stderr = stdout.try_clone().expect("the file again");
        let shim = self
            .command
            .stdout(stdout)
            .stderr(stderr)
            .spawn()
            .expect("the shim runs");
        Shim(shim)
    }

    fn log(&self) -> String {
        read_log(self.logs.path())
    }

    /// What the service manager caught.
    fn caught(&self) -> String {
        fs::read_to_string(self.logs.path().join("service.log")).expect("the file")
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

/// The service may start anywhere. One that an older daemon made starts in the runner's directory, and
/// does not say so.
#[test]
fn run_31_sto_27_the_runner_starts_in_its_directory_wherever_its_service_does() {
    let from_before = |service: &mut Service| {
        let dir = service.dir.path().to_owned();
        service.command.current_dir(dir).env_remove(RUNNER_IN);
    };
    for change in [|_: &mut Service| {}, from_before] {
        let mut service = service("#!/bin/sh\npwd -P\n");
        change(&mut service);
        assert_eq!(service.start().code(), Some(0));
        let dir = service.dir.path().canonicalize().expect("its directory");
        assert_eq!(service.log().trim_end(), dir.to_str().expect("text"));
    }
}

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
///
/// The script starts no program once it has said that it listens. While bash starts one or waits for
/// one, there are moments when it forgets a SIGINT, or sends it to itself for ever, whatever its trap
/// says. It says `no` after the trap has ended, and is asked again only after that.
#[test]
fn run_31_the_shim_waits_for_a_runner_that_does_not_want_to_stop() {
    let script = "#!/bin/bash\ntrap 'asked=yes' INT\necho Listening\n\
                  while [ ! -e enough ]; do\n\
                  if [ -n \"$asked\" ]; then asked=; echo no; fi\ndone\nexit 3\n";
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

/// The variables that `env` printed, in order, without the ones that the shell which started it
/// makes itself.
fn without_the_shell_s(log: &str) -> Vec<String> {
    let own = ["PWD=", "SHLVL=", "_=", "OLDPWD="];
    let lines = log.lines();
    let mut env: Vec<_> = lines
        .filter(|line| !own.iter().any(|own| line.starts_with(own)))
        .map(str::to_owned)
        .collect();
    env.sort_unstable();
    env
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
    let env = without_the_shell_s(&service.log());
    assert_eq!(env, ["HOME=/home/of ci", "PATH=/usr/bin:/bin"]);
}

#[test]
fn run_31_only_a_service_runs_the_shim_and_never_as_root() {
    let mut by_hand = service("#!/bin/sh\necho started\n");
    by_hand.command.env_remove("RUNNER_FARTLEK_ENV");
    assert_eq!(by_hand.start().code(), Some(1));
    assert_eq!(by_hand.log(), "");
    assert_eq!(
        by_hand.caught(),
        "error: Could not run the runner `web`, because only a runner's service can run this.\n  \
         Start the runner with `fartlek start web`.\n"
    );

    // Whoever is not root cannot become it. `fartlek-daemon` has a test for them.
    if geteuid().is_root() {
        let mut as_root = service("#!/bin/sh\necho started\n");
        as_root.command.uid(0).gid(0);
        assert_eq!(as_root.start().code(), Some(1));
        let caught = as_root.caught();
        assert!(caught.contains("run as root"), "{caught}");
        assert!(!as_root.log().contains("started"), "{}", as_root.log());
    }
}

#[test]
fn run_31_a_runner_without_its_files_is_said_to_need_repair() {
    let mut service = service("");
    fs::remove_file(service.dir.path().join("run.sh")).unwrap();
    assert_eq!(service.start().code(), Some(1));
    for said in [service.log(), service.caught()] {
        assert!(said.contains("`fartlek repair web`"), "{said}");
    }
}

/// Nobody waits for the end of what a runner leaves behind, and what it printed is all there.
#[test]
fn run_70_all_that_the_runner_printed_is_kept_and_nothing_it_leaves_is_waited_for() {
    let script = "#!/bin/bash\n(while :; do echo left; sleep 0.01; done) &\n\
                  for i in $(seq 20000); do echo \"line $i\"; done\necho to stderr >&2\n\
                  printf 'no end'\nexit 4\n";
    let mut service = service(script);
    assert_eq!(service.start().code(), Some(4));
    // What is left behind can print once more after "no end", and then on the same line.
    let log = service.log().replace("left\n", "");
    let lines: Vec<_> = log.lines().collect();
    assert_eq!(lines.len(), 20_002, "{:?}", lines.last());
    for (number, line) in lines[..20_000].iter().enumerate() {
        assert_eq!(*line, format!("line {}", number + 1));
    }
    assert_eq!(lines[20_000..], ["to stderr", "no end"]);
    assert_eq!(service.caught(), "");
}

#[test]
fn run_70_the_beginning_of_a_line_is_seen_before_its_end() {
    let script = "#!/bin/bash\nprintf 'half'\n\
                  while [ ! -e enough ]; do sleep 0.05; done\necho ' and half'\n";
    let mut service = service(script);
    let mut shim = service.start();
    service.wait_for("half");
    fs::write(service.dir.path().join("enough"), "").unwrap();
    assert_eq!(shim.code(), Some(0));
    assert_eq!(service.log(), "half and half\n");
}

/// A job can write to the log's files, and to nothing else there: it cannot put a link in the place
/// of one. Whoever is not root owns the directory in these tests, so for them it cannot be shown.
#[test]
fn run_70_run_74_a_job_can_put_nothing_in_the_place_of_a_log_file() {
    if !geteuid().is_root() {
        return;
    }
    let mut service = service("");
    let logs = service.logs.path().to_owned();
    let script = format!(
        "#!/bin/sh\ncd {}\nrm -f *.log runner.1.log\nln -s /etc/passwd link\n\
         mv runner.1.log moved\ntouch new\necho done\n",
        logs.display()
    );
    fs::write(service.dir.path().join("run.sh"), script).unwrap();
    assert_eq!(service.start().code(), Some(0));
    assert!(service.log().ends_with("done\n"), "{}", service.log());
    let mut names: Vec<_> = fs::read_dir(logs)
        .unwrap()
        .map(|file| file.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort_unstable();
    let expected: Vec<_> = file_names().chain(["service.log".to_owned()]).collect();
    assert_eq!(names, expected);
}

#[test]
fn run_70_a_runner_does_not_run_without_a_log() {
    let mut service = service("#!/bin/sh\necho started > started\n");
    fs::remove_file(service.logs.path().join("runner.3.log")).unwrap();
    assert_eq!(service.start().code(), Some(1));
    let caught = service.caught();
    assert!(caught.contains("its log in"), "{caught}");
    assert!(caught.contains("`fartlek start web`"), "{caught}");
    assert!(!service.dir.path().join("started").exists());
}

/// The same with launchd: whatever launchd adds stops at the shim. It
/// makes a service in the system's domain, so it has to be root, and the machine has to be one that is
/// thrown away. `nobody` is who the runner is, and it has a `PATH` of its account's. One with a desktop
/// runs as whoever ran `sudo`, who is signed in.
#[cfg(target_os = "macos")]
#[tokio::test]
#[ignore = "changes the machine"]
async fn destructive_run_33_run_34_acc_30_gui_13_launchd_adds_nothing_to_a_job_s_environment() {
    use fartlek_core::account::SearchPath;
    use fartlek_core::runner::{Run, Settings, environment, service_environment};
    use fartlek_platform::{Environment, ServiceName, ServiceSpec, native};

    let allowed = std::env::var("FARTLEK_TEST_DESTRUCTIVE").is_ok_and(|value| value == "1");
    assert!(allowed, "this changes the machine it runs on");
    let platform = native();
    // `nobody` has to be able to run it, and a build is in somebody's home.
    let place = tempfile::tempdir_in("/private/tmp").unwrap();
    fs::set_permissions(place.path(), fs::Permissions::from_mode(0o711)).unwrap();
    let program = place.path().join("fartlek");
    fs::copy(env!("CARGO_BIN_EXE_fartlek"), &program).unwrap();

    let path = SearchPath::parse("/opt/tools:/usr/bin:/bin").unwrap();
    let signed_in = std::env::var("SUDO_USER").expect("whoever ran sudo");
    for (user, has_desktop, path) in [
        ("nobody", false, None),
        ("nobody", false, Some(&path)),
        (&*signed_in, true, None),
    ] {
        let user = platform.accounts.user(user).await.unwrap().unwrap();
        let service = service("#!/bin/sh\nexec /usr/bin/env\n");
        let output = service.logs.path().join("service.log");
        fs::write(&output, "").unwrap();
        let logs = file_names().map(|name| service.logs.path().join(name));
        for owned in logs.chain([output.clone()]) {
            chown(owned, Some(user.uid), Some(user.gid)).unwrap();
        }
        chown(service.dir.path(), Some(user.uid), Some(user.gid)).unwrap();
        let settings = Settings::new([], [("MINE", "1")], Run::Running).unwrap();
        let kind = platform.hardware.kind().unwrap();
        let home = user.home.to_string_lossy();
        let runner = environment(kind, &user.name, &home, path, &settings);
        let expected = runner.iter().map(|(name, value)| format!("{name}={value}"));
        let expected: Vec<_> = expected.collect();
        let mut env = Environment::new();
        for (name, value) in service_environment(runner) {
            env.set(name, value);
        }
        env.set(LOG_IN, service.logs.path().to_string_lossy());
        env.set(RUNNER_IN, service.dir.path().to_string_lossy());

        let name: ServiceName = "environment-test".parse().unwrap();
        let spec = ServiceSpec {
            name: name.clone(),
            user: user.name.clone(),
            session: has_desktop.then_some(user.uid),
            program: program.clone(),
            args: vec!["shim".into(), "environment-test".into()],
            env,
            working_dir: "/".into(),
            output,
        };
        platform.supervisor.create(spec).await.unwrap();
        platform.supervisor.start(&name).await.unwrap();
        let given_up = Instant::now() + Duration::from_secs(20);
        while without_the_shell_s(&service.log()).len() < expected.len() {
            let domain = match has_desktop {
                true => format!("gui/{}", user.uid),
                false => "system".to_owned(),
            };
            let target = format!("{domain}/tech.nickjones.fartlek.runner.environment-test");
            let print = || {
                let mut launchctl = Command::new("/bin/launchctl");
                launchctl.args(["print", &target]).output()
            };
            assert!(
                Instant::now() < given_up,
                "{} {:?}",
                service.caught(),
                print()
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        platform.supervisor.remove(&name).await.unwrap();
        assert_eq!(without_the_shell_s(&service.log()), expected);
    }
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
        give_order(dir, order);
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
        let known = include_str!("../../../../../specs/runners/upstream.md");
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
            service
                .log()
                .starts_with("An error occurred: Not configured."),
            "{}",
            service.log()
        );
    }
}
