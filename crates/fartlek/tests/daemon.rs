//! `fartlek daemon run`, as a person or the operating system starts it.

use std::io::{BufRead, BufReader};
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, SystemTime};

use fartlek_api::daemon::v1::daemon_service_client::DaemonServiceClient;
use fartlek_api::daemon::v1::{GetInfoRequest, GetInfoResponse, Platform};
use rustix::process::{Pid, Signal, geteuid, kill_process};
use tonic::Request;

const SECRET: &str = "ghs_not_a_real_token";

fn daemon(dir: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_fartlek"));
    command.args(["daemon", "run", "--simulate", "--dir"]);
    command.arg(dir);
    command
}

/// A daemon in a process of its own, killed if the test ends before it does.
struct Running {
    child: Child,
    log: BufReader<std::process::ChildStderr>,
    /// Every line of the log so far.
    lines: Vec<String>,
    socket: PathBuf,
}

impl Running {
    fn start(dir: &Path, extra: &[&str]) -> Self {
        let mut child = daemon(dir)
            .args(extra)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("a daemon process");
        let mut running = Self {
            log: BufReader::new(child.stderr.take().expect("a pipe")),
            child,
            lines: vec![],
            socket: dir.join("daemon.sock"),
        };
        while !running
            .lines
            .last()
            .is_some_and(|line| line.contains("The daemon is listening."))
        {
            assert!(running.read_line(), "it stopped: {:?}", running.lines);
        }
        running
    }

    fn read_line(&mut self) -> bool {
        let mut line = String::new();
        let more = self.log.read_line(&mut line).expect("text") > 0;
        if more {
            self.lines.push(line);
        }
        more
    }

    async fn info(&self) -> GetInfoResponse {
        let channel = fartlek_api::connect(&self.socket)
            .await
            .expect("a connection");
        let mut request = Request::new(GetInfoRequest {});
        let metadata = request.metadata_mut();
        metadata.insert("authorization", SECRET.parse().expect("a header"));
        let answer = DaemonServiceClient::new(channel).get_info(request).await;
        answer.expect("an answer").into_inner()
    }

    /// Sends a signal and returns how the process ended, its log and its standard output.
    fn end(mut self, signal: Signal) -> (std::process::ExitStatus, String, String) {
        kill_process(Pid::from_child(&self.child), signal).expect("a signal sent");
        while self.read_line() {}
        let status = self.child.wait().expect("an exit");
        let mut stdout = self.child.stdout.take().expect("a pipe");
        let stdout = std::io::read_to_string(&mut stdout).expect("text");
        (status, self.lines.concat(), stdout)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).expect("text")
}

#[tokio::test(flavor = "multi_thread")]
async fn dmn_1_it_logs_to_standard_error_and_stops_cleanly_on_either_signal() {
    for signal in [Signal::TERM, Signal::INT] {
        let dir = tempfile::tempdir().unwrap();
        let running = Running::start(dir.path(), &[]);
        running.info().await;
        let socket = running.socket.clone();

        let (status, log, stdout) = running.end(signal);

        assert_eq!(status.code(), Some(0), "{log}");
        assert!(log.contains("The daemon has stopped."), "{log}");
        assert_eq!(stdout, "");
        assert!(!socket.exists());
    }
}

#[test]
fn dmn_3_without_root_it_refuses_to_start_and_says_why() {
    let mut command = Command::new(env!("CARGO_BIN_EXE_fartlek"));
    command.args(["daemon", "run"]);
    if geteuid().is_root() {
        command.uid(65534).gid(65534);
    }

    let output = command.output().unwrap();

    assert_eq!(output.status.code(), Some(1));
    let log = stderr(&output);
    for part in [
        "not started as root",
        "sudo fartlek daemon run",
        "--simulate",
    ] {
        assert!(log.contains(part), "{log}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn dmn_5_a_second_daemon_reports_the_first_and_exits() {
    let dir = tempfile::tempdir().unwrap();
    let first = Running::start(dir.path(), &[]);
    let before = first.info().await;

    let second = daemon(dir.path()).output().unwrap();

    assert_eq!(second.status.code(), Some(1));
    let log = stderr(&second);
    let pid = first.child.id();
    assert!(
        log.contains(&format!("already running as process {pid}")),
        "{log}"
    );
    assert_eq!(first.info().await, before, "the first was disturbed");
}

#[tokio::test(flavor = "multi_thread")]
async fn dmn_24_the_socket_of_a_daemon_that_was_killed_is_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let killed = Running::start(dir.path(), &[]);
    let socket = killed.socket.clone();
    killed.end(Signal::KILL);
    assert!(socket.exists(), "nothing stale was left to replace");

    Running::start(dir.path(), &[]).info().await;
}

/// The socket and the state directory are where `Layout` says, and nothing else appears.
#[test]
fn dmn_11_dmn_12_files_are_where_the_layout_says_and_private() {
    let dir = tempfile::tempdir().unwrap();
    let _running = Running::start(dir.path(), &[]);

    let mut names: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    names.sort_unstable();
    assert_eq!(names, ["daemon.sock", "state"]);

    let mode = |path: &Path| std::fs::metadata(path).unwrap().mode() & 0o7777;
    let state = dir.path().join("state");
    assert_eq!(mode(&dir.path().join("daemon.sock")), 0o660);
    assert_eq!(mode(&state), 0o711);
    let mut files = 0;
    for entry in std::fs::read_dir(&state).unwrap() {
        let path = entry.unwrap().path();
        assert_eq!(mode(&path), 0o600, "{path:?}");
        files += 1;
    }
    assert!(files >= 2, "the store and the lock are there");
}

/// Compares the sockets the process has open with every network socket of the machine.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn dmn_20_it_opens_no_network_port() {
    let dir = tempfile::tempdir().unwrap();
    let running = Running::start(dir.path(), &[]);
    running.info().await;

    let proc = PathBuf::from(format!("/proc/{}", running.child.id()));
    let mut open = Vec::new();
    for entry in std::fs::read_dir(proc.join("fd")).unwrap() {
        let target = std::fs::read_link(entry.unwrap().path());
        let target = target.unwrap_or_default().to_string_lossy().into_owned();
        if let Some(inode) = target.strip_prefix("socket:[") {
            open.push(inode.trim_end_matches(']').to_owned());
        }
    }
    let inodes = |table: &str, column: usize| -> Vec<String> {
        std::fs::read_to_string(proc.join("net").join(table))
            .unwrap_or_default()
            .lines()
            .skip(1)
            .filter_map(|line| line.split_whitespace().nth(column).map(str::to_owned))
            .collect()
    };
    let unix = inodes("unix", 6);
    assert!(
        open.iter().any(|inode| unix.contains(inode)),
        "the daemon's own socket was not found, so this test proves nothing"
    );
    for table in ["tcp", "tcp6", "udp", "udp6", "raw", "raw6"] {
        for inode in inodes(table, 9) {
            assert!(!open.contains(&inode), "it has a {table} socket open");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn dmn_60_get_info_says_which_daemon_this_is() {
    let dir = tempfile::tempdir().unwrap();
    let before = SystemTime::now();
    let running = Running::start(dir.path(), &[]);
    let after = SystemTime::now();

    let info = running.info().await;

    assert_eq!(info.version, env!("CARGO_PKG_VERSION"));
    assert_eq!(info.api_version, "v1");
    let platform = if cfg!(target_os = "macos") {
        Platform::Macos
    } else {
        Platform::Linux
    };
    assert_eq!(info.platform(), platform);
    assert!(info.simulated);
    let started_at = SystemTime::try_from(info.started_at.unwrap()).unwrap();
    assert!(before <= started_at && started_at <= after);

    // It is when the daemon started, not when it was asked.
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(running.info().await.started_at, info.started_at);
}

#[tokio::test(flavor = "multi_thread")]
async fn dmn_80_dmn_81_either_format_logs_the_same_events_and_no_secret() {
    let mut messages = Vec::new();
    for format in ["text", "json"] {
        let dir = tempfile::tempdir().unwrap();
        let running = Running::start(dir.path(), &["--log-format", format]);
        running.info().await;
        let (_, log, _) = running.end(Signal::TERM);

        assert!(!log.contains(SECRET), "{log}");
        messages.push(
            log.lines()
                .map(|line| match format {
                    "json" => {
                        let event: serde_json::Value = serde_json::from_str(line).unwrap();
                        assert!(event["timestamp"].is_string());
                        assert_eq!(event["level"], "INFO");
                        event["message"].as_str().unwrap().to_owned()
                    }
                    _ => {
                        let (_, message) = line.split_once(" INFO ").unwrap();
                        message.split_inclusive('.').next().unwrap().to_owned()
                    }
                })
                .collect::<Vec<_>>(),
        );
    }
    assert_eq!(messages[0].len(), 3);
    assert_eq!(messages[0], messages[1]);
}

/// A daemon that cannot start logs that in the format it was asked for.
#[test]
fn dmn_80_a_failed_start_is_an_event_too() {
    let output = daemon(Path::new("/nonexistent/fartlek"))
        .args(["--log-format", "json"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    let event: serde_json::Value = serde_json::from_str(&stderr(&output)).unwrap();
    assert_eq!(event["level"], "ERROR");
    let message = event["message"].as_str().unwrap();
    assert!(message.contains("/nonexistent/fartlek"), "{message}");
}

#[test]
fn simulate_and_dir_are_only_accepted_together() {
    for args in [["--simulate"].as_slice(), &["--dir", "/tmp"]] {
        let output = Command::new(env!("CARGO_BIN_EXE_fartlek"))
            .args(["daemon", "run"])
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    }
}
