//! `fartlek daemon run`, as a person or the operating system starts it.

use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::{Duration, SystemTime};

use fartlek_api::daemon::v1::daemon_service_client::DaemonServiceClient;
use fartlek_api::daemon::v1::{GetInfoRequest, GetInfoResponse, Platform};
use rustix::process::{Signal, geteuid};
use tonic::Request;

use crate::harness::{SimulatedDaemon, fartlek};

const SECRET: &str = "ghs_not_a_real_token";

async fn info(daemon: &SimulatedDaemon) -> GetInfoResponse {
    let mut request = Request::new(GetInfoRequest {});
    let metadata = request.metadata_mut();
    metadata.insert("authorization", SECRET.parse().expect("a header"));
    let mut client = DaemonServiceClient::new(daemon.connect().await);
    let answer = client.get_info(request).await;
    answer.expect("an answer").into_inner()
}

#[tokio::test(flavor = "multi_thread")]
async fn dmn_1_it_logs_to_standard_error_and_stops_cleanly_on_either_signal() {
    for signal in [Signal::TERM, Signal::INT] {
        let dir = tempfile::tempdir().unwrap();
        let running = SimulatedDaemon::start_in(dir.path());
        info(&running).await;
        let socket = running.socket();

        let ended = running.end(signal);

        let log = ended.log;
        assert_eq!(ended.status.code(), Some(0), "{log}");
        assert!(log.contains("The daemon has stopped."), "{log}");
        assert_eq!(ended.stdout, "");
        assert!(!socket.exists());
    }
}

#[test]
fn dmn_3_without_root_it_refuses_to_start_and_says_why() {
    let mut command = fartlek(&["daemon", "run"]);
    if geteuid().is_root() {
        command = command.uid(65534);
    }

    let shown = command.run();

    assert_eq!(shown.code, 1);
    for part in [
        "not started as root",
        "sudo fartlek daemon run",
        "`fartlek daemon run --simulate`",
    ] {
        assert!(shown.stderr.contains(part), "{shown}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn dmn_5_a_second_daemon_reports_the_first_and_exits() {
    let dir = tempfile::tempdir().unwrap();
    let first = SimulatedDaemon::start_in(dir.path());
    let before = info(&first).await;

    let name = dir.path().to_str().unwrap();
    let second = fartlek(&["daemon", "run", "--simulate", "--dir", name]).run();

    assert_eq!(second.code, 1);
    let log = second.stderr;
    let pid = first.pid();
    assert!(
        log.contains(&format!("already running as process {pid}")),
        "{log}"
    );
    assert_eq!(info(&first).await, before, "the first was disturbed");
}

#[tokio::test(flavor = "multi_thread")]
async fn dmn_24_the_socket_of_a_daemon_that_was_killed_is_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let killed = SimulatedDaemon::start_in(dir.path());
    let socket = killed.socket();
    killed.end(Signal::KILL);
    assert!(socket.exists(), "nothing stale was left to replace");

    info(&SimulatedDaemon::start_in(dir.path())).await;
}

/// The socket and the state directory are where `Layout` says. Nothing else appears but what is
/// the pretend machine's own: its GitHub and its service manager.
#[test]
fn dmn_11_dmn_12_files_are_where_the_layout_says_and_private() {
    let dir = tempfile::tempdir().unwrap();
    let _running = SimulatedDaemon::start_in(dir.path());

    let mut names: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    names.sort_unstable();
    assert_eq!(names, ["daemon.sock", "github.sock", "services", "state"]);

    let mode = |path: &Path| std::fs::metadata(path).unwrap().mode() & 0o7777;
    let state = dir.path().join("state");
    assert_eq!(mode(&dir.path().join("daemon.sock")), 0o660);
    assert_eq!(mode(&dir.path().join("services")), 0o700);
    assert_eq!(mode(&state), 0o755);
    let mut files = 0;
    for entry in std::fs::read_dir(&state).unwrap() {
        let path = entry.unwrap().path();
        if path.ends_with("data") {
            // The storage root (STO-1), which accounts have to get into.
            assert_eq!(mode(&path), 0o755);
            continue;
        }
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
    let running = SimulatedDaemon::start_in(dir.path());
    info(&running).await;

    let proc = std::path::PathBuf::from(format!("/proc/{}", running.pid()));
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
    let running = SimulatedDaemon::start_in(dir.path());
    let after = SystemTime::now();

    let answer = info(&running).await;

    assert_eq!(answer.version, env!("CARGO_PKG_VERSION"));
    assert_eq!(answer.api_version, "v1");
    let platform = if cfg!(target_os = "macos") {
        Platform::Macos
    } else {
        Platform::Linux
    };
    assert_eq!(answer.platform(), platform);
    assert!(answer.simulated);
    let started_at = SystemTime::try_from(answer.started_at.unwrap()).unwrap();
    assert!(before <= started_at && started_at <= after);

    // It is when the daemon started, not when it was asked.
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(info(&running).await.started_at, answer.started_at);
}

#[tokio::test(flavor = "multi_thread")]
async fn dmn_80_dmn_81_either_format_logs_the_same_events_and_no_secret() {
    let mut messages = Vec::new();
    for format in ["text", "json"] {
        let dir = tempfile::tempdir().unwrap();
        let running = SimulatedDaemon::start_with(dir.path(), &["--log-format", format]);
        info(&running).await;
        let log = running.end(Signal::TERM).log;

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
    let command = [
        "daemon",
        "run",
        "--simulate",
        "--dir",
        "/nonexistent/fartlek",
    ];
    let shown = fartlek(&[&command[..], &["--log-format", "json"]].concat()).run();

    assert_eq!(shown.code, 1);
    let event: serde_json::Value = serde_json::from_str(&shown.stderr).unwrap();
    assert_eq!(event["level"], "ERROR");
    let message = event["message"].as_str().unwrap();
    assert!(message.contains("/nonexistent/fartlek"), "{message}");
}

#[test]
fn a_directory_is_only_for_a_pretend_machine() {
    assert_eq!(fartlek(&["daemon", "run", "--dir", "/tmp"]).run().code, 2);
}
