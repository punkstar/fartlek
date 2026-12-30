//! Simulation mode, end to end (D-011, DMN-4, GH-40).

use std::os::unix::fs::FileTypeExt;

use fartlek_api::simulation::v1::GithubFault;
use insta::assert_snapshot;
use rustix::process::Signal;

use crate::harness::SimulatedDaemon;

const WHO_AM_I: &str = "GET /user";

#[test]
fn dmn_4_dmn_8_one_command_makes_a_machine_says_how_to_reach_it_and_cleans_up() {
    for signal in [Signal::INT, Signal::TERM] {
        let parent = tempfile::tempdir().unwrap();
        let daemon = SimulatedDaemon::start_without_dir(parent.path());
        assert_eq!(daemon.dir().parent(), Some(parent.path()));

        // The line it prints is run exactly as it is, by a shell that knows this program.
        let said = daemon.stdout();
        let line = said.lines().find(|line| line.contains("FARTLEK_SOCKET="));
        let program = env!("CARGO_BIN_EXE_fartlek");
        let line = format!("fartlek() {{ '{program}' \"$@\"; }}\n{}", line.unwrap());
        let output = std::process::Command::new("sh")
            .args(["-c", &line])
            .output();
        let output = output.unwrap();
        let shown = String::from_utf8(output.stdout).unwrap();
        assert!(output.status.success(), "{line}");
        assert!(shown.contains("acme/ios-app"), "{shown}");

        let ended = daemon.end(signal);
        assert!(ended.status.success(), "{}", ended.log);
        let left = std::fs::read_dir(parent.path()).unwrap().count();
        assert_eq!(left, 0, "it left its directory behind");
    }
}

#[test]
fn dmn_4_dmn_8_a_directory_that_was_given_is_kept_and_used_again() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = SimulatedDaemon::start_in(dir.path());
    let shown = daemon.run(&["pretend", "thing", "--step-time", "0"]);
    assert_eq!(shown.code, 0, "{shown}");
    assert_eq!(daemon.end(Signal::TERM).stdout, "");

    let daemon = SimulatedDaemon::start_in(dir.path());
    let shown = daemon.run(&["follow", "1"]);
    assert_eq!(shown.code, 0, "{shown}");
}

/// Only a new machine gets runners, whether or not it was started empty.
#[test]
fn dmn_4_dmn_9_a_machine_that_was_started_empty_stays_empty() {
    let dir = tempfile::tempdir().unwrap();
    let empty = SimulatedDaemon::start_with(dir.path(), &["--empty"]);
    let shown = empty.run(&["ls"]).stdout;
    assert!(
        shown.starts_with("This machine has no runners yet."),
        "{shown}"
    );
    empty.end(Signal::TERM);

    let again = SimulatedDaemon::start_with(dir.path(), &[]);
    assert_eq!(again.run(&["ls"]).stdout, shown);
}

#[test]
fn dmn_8_a_daemon_that_is_killed_leaves_its_temporary_directory_behind() {
    let parent = tempfile::tempdir().unwrap();
    let daemon = SimulatedDaemon::start_without_dir(parent.path());
    let dir = daemon.dir().to_owned();
    daemon.kill();
    assert!(dir.join("state").exists());
}

#[test]
fn dmn_9_a_new_machine_has_six_runners_to_look_at() {
    let daemon = SimulatedDaemon::start_with_runners();
    let shown = daemon.run(&["ls", "--json"]);
    let shown: serde_json::Value = serde_json::from_str(&shown.stdout).expect("one JSON document");
    assert_eq!(shown["runners"].as_array().unwrap().len(), 6);
}

/// The message a person gets where Fartlek does not work yet names a command. It has to be
/// one that works. On macOS nobody gets this message when they ask for a version: it knows where the
/// daemon would be.
#[cfg(target_os = "linux")]
#[test]
fn the_command_suggested_where_nothing_is_implemented_can_be_run() {
    let shown = crate::harness::fartlek(&["version"]).run();
    assert_eq!(shown.code, 3, "{shown}");
    let mut words = shown.stderr.split('`');
    let command = words.find(|words| words.starts_with("fartlek "));
    let command: Vec<_> = command.expect("a command").split(' ').skip(1).collect();

    let parent = tempfile::tempdir().unwrap();
    SimulatedDaemon::start_without_dir_as(crate::harness::fartlek(&command), parent.path());
}

#[test]
fn dmn_9_gh_9_gh_40_a_client_of_a_simulated_daemon_uses_the_fake_github() {
    let daemon = SimulatedDaemon::start();
    assert_snapshot!(daemon.run(&["auth", "status"]));
    let shown = daemon.run(&["auth", "status", "--json"]);
    let me: serde_json::Value = serde_json::from_str(&shown.stdout).expect("one JSON document");
    assert_eq!(me["login"], "pretend-person");
    // It is a Unix socket beside the daemon's, and that is where the client was sent.
    let beside = daemon.socket().with_file_name("github.sock");
    let found = std::fs::symlink_metadata(&beside).unwrap();
    assert!(found.file_type().is_socket());
    let shown = daemon.run(&["auth", "status", "--verbose"]);
    assert!(shown.stderr.contains(beside.to_str().unwrap()), "{shown}");
}

/// The fake refuses every token but its own, so this fails if the person's is sent.
#[test]
fn gh_9_gh_40_the_person_s_own_token_and_proxy_are_not_used() {
    let daemon = SimulatedDaemon::start();
    let mut command = daemon.command(&["auth", "status", "--verbose"]);
    for name in ["FARTLEK_GITHUB_TOKEN", "GH_TOKEN", "GITHUB_TOKEN"] {
        command = command.env(name, "ghp_not_a_real_token");
    }
    for name in ["http_proxy", "HTTP_PROXY", "ALL_PROXY"] {
        command = command.env(name, "http://127.0.0.1:9");
    }
    let shown = command.run();
    assert_eq!(shown.code, 0, "{shown}");
    assert!(!shown.stderr.contains("ghp_"), "{shown}");
}

#[tokio::test]
async fn gh_40_the_fake_github_can_be_told_to_refuse_and_to_fail() {
    let daemon = SimulatedDaemon::start();
    daemon.break_github(WHO_AM_I, GithubFault::Refuse).await;
    assert_snapshot!(daemon.run(&["auth", "status"]));
    daemon.break_github(WHO_AM_I, GithubFault::Fail).await;
    assert_eq!(daemon.run(&["auth", "status"]).code, 1);
    for (fault, code) in [
        (GithubFault::BadToken, 4),
        (GithubFault::NeedSingleSignOn, 4),
        (GithubFault::RateLimit, 1),
    ] {
        daemon.break_github(WHO_AM_I, fault).await;
        assert_eq!(daemon.run(&["auth", "status"]).code, code, "{fault:?}");
    }
    daemon
        .break_github(WHO_AM_I, GithubFault::Unspecified)
        .await;
    assert_eq!(daemon.run(&["auth", "status"]).code, 0);
}

/// Watches every file and socket that a simulated daemon and its clients name, from the first
/// moment to the last.
#[cfg(target_os = "linux")]
mod escape {
    use std::path::{Component, Path};

    use super::*;
    use crate::harness::fartlek;

    /// What the C library, the Rust library and SQLite read of the system itself on Linux:
    /// shared libraries, what the process may use, and random numbers. It says nothing about
    /// the machine's people or their files, and may only be read.
    const SYSTEM: [&str; 10] = [
        "/lib/",
        "/lib64/",
        "/usr/lib/",
        "/usr/local/lib/",
        "/etc/ld.so.",
        "/proc/self/",
        "/sys/fs/cgroup/",
        "/dev/null",
        "/dev/urandom",
        "/proc/sys/vm/overcommit_memory",
    ];

    /// How many processors there are. The C library reads it once enough threads have allocated
    /// memory at the same time, to limit how many arenas it makes. This file and no other, and it
    /// too may only be read.
    const PROCESSORS: &str = "/sys/devices/system/cpu/online";

    const RUN: &str = "run.sh";

    const LOOKS: [&str; 4] = ["stat", "lstat", "statx", "newfstatat"];
    const READS: [&str; 4] = ["open", "openat", "access", "readlink"];
    const WRITES: [&str; 4] = ["O_WRONLY", "O_RDWR", "O_CREAT", "W_OK"];

    /// Says what is wrong with one line of a trace, if anything is.
    fn complaint(line: &str, dir: &Path) -> Option<&'static str> {
        // A process id comes first. Lines about signals and exits have no bracket after a name.
        let (process, call) = line.split_once(' ')?;
        let (name, arguments) = call.trim_start().split_once('(')?;
        if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return None;
        }
        if ["socket", "socketpair", "connect", "bind"].contains(&name)
            && !(arguments.contains("AF_UNIX") || arguments.contains("AF_LOCAL"))
        {
            return Some("it uses a network");
        }
        let program = env!("CARGO_BIN_EXE_fartlek");
        let mut parts = arguments.split('"');
        while let (Some(before), Some(path)) = (parts.next(), parts.next()) {
            if name == "execve" {
                // A service runs this program too, and starts the pretend runner, which is this
                // program again. The daemon's own service runs the copy that was installed.
                let runner = Path::new(path);
                let ours = path == program
                    || runner == dir.join("program/fartlek")
                    || runner.starts_with(dir.join("state/data/runners")) && runner.ends_with(RUN);
                return (!ours).then_some("it runs a program");
            }
            // A path may be relative to an open directory, which strace names before it.
            let base = before.rsplit_once('<').map(|(_, rest)| rest);
            let base = base
                .and_then(|rest| rest.split_once('>'))
                .map(|(base, _)| base);
            let path = Path::new(base.unwrap_or("")).join(path);
            // Its own place, which it asks the system for and gives to the shim's service, and
            // to the daemon's own after it has made sure that no link is on the way.
            if name == "readlink" && Path::new(program).starts_with(&path) {
                continue;
            }
            // Installing copies it.
            let writes = WRITES.iter().any(|flag| arguments.contains(flag));
            let reads = name == "openat" && !writes || LOOKS.contains(&name);
            if reads && path == Path::new(program) {
                continue;
            }
            let climbs = path.components().any(|part| part == Component::ParentDir);
            if path.starts_with(dir) && !climbs {
                continue;
            }
            // SQLite makes sure that no directory above its file is a link.
            if dir.starts_with(&path) && LOOKS.contains(&name) {
                continue;
            }
            let own = Path::new("/proc").join(process);
            let path = path.to_string_lossy();
            let system = path == PROCESSORS || SYSTEM.iter().any(|system| path.starts_with(system));
            if !system && !Path::new(&*path).starts_with(own) {
                return Some("it names something outside its directory");
            }
            if writes || !(READS.contains(&name) || LOOKS.contains(&name)) {
                return Some("it changes something outside its directory");
            }
        }
        None
    }

    #[test]
    fn the_test_itself_would_notice() {
        let complains =
            |call: &str| complaint(&format!("12 {call}"), Path::new("/tmp/a")).is_some();
        for wrong in [
            r#"openat(AT_FDCWD</root>, "/etc/passwd", O_RDONLY|O_CLOEXEC) = 3</etc/passwd>"#,
            r#"openat(AT_FDCWD</root>, "file", O_RDONLY) = 3"#,
            r#"openat(AT_FDCWD</root>, "/tmp/a/../b", O_RDONLY) = 3"#,
            r#"openat(AT_FDCWD</root>, "/usr/lib/x", O_RDWR|O_CREAT) = 3"#,
            r#"openat(AT_FDCWD</root>, "/tmp", O_RDONLY|O_DIRECTORY) = 3"#,
            r#"rename("/tmp/a/x", "/tmp/b") = 0"#,
            r#"unlink("/usr/lib/x") = 0"#,
            r#"execve("/bin/sh", ["sh"], 0x7ffd /* 1 var */) = 0"#,
            r#"execve("/tmp/b/run.sh", ["run.sh"], 0x7ffd /* 1 var */) = 0"#,
            r#"socket(AF_INET, SOCK_STREAM, IPPROTO_IP) = 3"#,
            r#"connect(3<socket:[1]>, {sa_family=AF_UNIX, sun_path="/run/nscd/socket"}, 110) = 0"#,
        ] {
            assert!(complains(wrong), "{wrong}");
        }
        for right in [
            r#"openat(AT_FDCWD</root>, "/tmp/a/file", O_RDWR|O_CREAT) = 3"#,
            r#"execve("/tmp/a/state/data/runners/web/run.sh", ["run.sh"], 0x7ffd /* 1 var */) = 0"#,
            r#"unlinkat(3</tmp/a/state>, "store.db", 0) = 0"#,
            r#"openat(AT_FDCWD</root>, "/usr/lib/libc.so.6", O_RDONLY) = 3"#,
            r#"bind(3<socket:[1]>, {sa_family=AF_UNIX, sun_path="/tmp/a/daemon.sock"}, 20) = 0"#,
            concat!(
                r#"readlink("/proc/self/exe", ""#,
                env!("CARGO_BIN_EXE_fartlek"),
                r#"", 256) = 9"#
            ),
            r#"newfstatat(AT_FDCWD</root>, "/tmp", {st_mode=S_IFDIR|0777}, 0) = 0"#,
            "+++ exited with 0 +++",
        ] {
            assert!(!complains(right), "{right}");
        }
    }

    #[test]
    fn dmn_4_the_number_of_processors_may_be_read_and_nothing_beside_it() {
        let complaint = |call: &str| complaint(&format!("12 {call}"), Path::new("/tmp/a"));
        let read =
            r#"openat(AT_FDCWD</root>, "/sys/devices/system/cpu/online", O_RDONLY|O_CLOEXEC) = 3"#;
        assert_eq!(complaint(read), None);
        for write in [
            r#"openat(AT_FDCWD</root>, "/sys/devices/system/cpu/online", O_WRONLY) = 3"#,
            r#"openat(AT_FDCWD</root>, "/sys/devices/system/cpu/online", O_RDWR|O_CLOEXEC) = 3"#,
            r#"unlink("/sys/devices/system/cpu/online") = 0"#,
        ] {
            let changes = Some("it changes something outside its directory");
            assert_eq!(complaint(write), changes, "{write}");
        }
        for beside in [
            r#"openat(AT_FDCWD</root>, "/sys/devices/system/cpu/possible", O_RDONLY) = 3"#,
            r#"openat(AT_FDCWD</root>, "/sys/devices/system/cpu/cpu0/online", O_RDONLY) = 3"#,
            r#"openat(AT_FDCWD</root>, "/sys/devices/system/cpu/online2", O_RDONLY) = 3"#,
            r#"openat(AT_FDCWD</root>, "/sys/devices/system/cpu/online/../possible", O_RDONLY) = 3"#,
            r#"openat(AT_FDCWD</root>, "/sys/devices/system/cpu", O_RDONLY|O_DIRECTORY) = 3"#,
        ] {
            let outside = Some("it names something outside its directory");
            assert_eq!(complaint(beside), outside, "{beside}");
        }
    }

    #[test]
    fn dmn_4_nothing_outside_its_directory_is_read_or_written_and_no_network_is_used() {
        assert!(
            Path::new("/usr/bin/strace").exists(),
            "This test needs strace. Install it with `sudo apt-get install strace`."
        );
        let traces = tempfile::tempdir().unwrap();
        let trace = |number: usize| traces.path().join(number.to_string());
        let parent = tempfile::tempdir().unwrap();

        // The C library counts processors once it has more arenas than this, and threads that
        // allocate at the same time each get one. Without this it would do so only on some runs.
        let daemon = fartlek(&["daemon", "run", "--simulate"])
            .traced(&trace(0))
            .env("MALLOC_ARENA_TEST", "1");
        let daemon = SimulatedDaemon::start_without_dir_as(daemon, parent.path());
        let dir = daemon.dir().to_owned();
        let fails = [
            "pretend",
            "thing",
            "--step-time",
            "0",
            "--fail-at",
            "finish",
        ];
        let add = ["add", "pretend-person/app", "--account", "ci"];
        let unknown = ["add", "pretend-person/other", "--account", "ci"];
        let commands: [(&[&str], i32); 15] = [
            (&["version"], 0),
            (&["ls"], 0),
            (&["status", "web"], 0),
            (&["account", "ls"], 0),
            (&["account", "adopt", "a", "--user", "root"], 1),
            (&["account", "rm", "ci"], 1),
            (&["auth", "status"], 0),
            (&add, 0),
            (&unknown, 6),
            (&["stop", "app", "--now"], 0),
            (&["start", "app"], 0),
            (&["logs", "app"], 0),
            (&["pretend", "thing", "--step-time", "0"], 0),
            (&fails, 1),
            (&["follow", "1"], 0),
        ];
        let count = commands.len();
        for (number, (command, code)) in commands.into_iter().enumerate() {
            let shown = daemon.command(command).traced(&trace(number + 1)).run();
            assert_eq!(shown.code, code, "{shown}");
        }
        assert!(daemon.end(Signal::TERM).status.success());

        let of_daemon = std::fs::read_to_string(trace(0)).unwrap();
        assert!(of_daemon.contains(PROCESSORS), "it did not count them");
        for number in 0..=count {
            assert_kept_inside(&trace(number), &dir, "daemon.sock");
        }
        assert_eq!(std::fs::read_dir(parent.path()).unwrap().count(), 0);
    }

    /// `uses` is a file in the directory that the command cannot do without.
    fn assert_kept_inside(trace: &Path, dir: &Path, uses: &str) {
        let shown = std::fs::read_to_string(trace).expect("a trace");
        // It did see what they do.
        let used = dir.join(uses);
        assert!(shown.contains(&*used.to_string_lossy()), "{shown}");
        let wrong: Vec<_> = shown
            .lines()
            .filter_map(|line| complaint(line, dir).map(|why| format!("{why}: {line}")))
            .collect();
        assert!(wrong.is_empty(), "{trace:?}:\n{}", wrong.join("\n"));
    }

    /// The same for the commands that install, restart and remove the daemon, and for the daemons
    /// that they start.
    #[test]
    fn dmn_4_managing_a_pretend_daemon_touches_nothing_of_the_real_machine() {
        let traces = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let name = dir.path().to_str().unwrap();
        let machine = ["--simulate", "--dir", name];
        let command = |args: &[&str]| fartlek(&[&["daemon"], args, &machine].concat());

        // Watching goes on for as long as what a command has started, so these end together.
        let mut started = vec![];
        for command_name in ["install", "restart"] {
            let trace = traces.path().join(command_name);
            let running = command(&[command_name]).traced(&trace).start();
            running.wait_for("The daemon ");
            started.push((trace, running));
        }
        for args in [&["status"][..], &["uninstall", "--yes"]] {
            let trace = traces.path().join(args[0]);
            let shown = command(args).traced(&trace).run();
            assert_eq!(shown.code, 0, "{shown}");
            assert_kept_inside(&trace, dir.path(), "daemon-service.json");
        }
        for (trace, running) in started {
            let shown = running.finish();
            assert_eq!(shown.code, 0, "{shown}");
            assert_kept_inside(&trace, dir.path(), "daemon-service.json");
        }
    }
}
