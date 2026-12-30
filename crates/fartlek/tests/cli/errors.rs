use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;

use insta::assert_snapshot;
use tonic::Status;

use crate::harness::{ScriptedDaemon, SimulatedDaemon, fartlek};

#[test]
fn cli_10_cli_13_without_a_daemon_it_says_why_and_what_to_do() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("daemon.sock");
    assert_snapshot!(fartlek(&["version"]).socket(&socket).run());
}

#[test]
fn cli_13_a_socket_left_by_a_dead_daemon_is_not_running() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("daemon.sock");
    drop(UnixListener::bind(&socket).unwrap());
    let shown = fartlek(&["version"]).socket(&socket).run();
    assert_eq!(shown.code, 3);
    assert!(shown.stderr.contains("it is not running"), "{shown}");
}

/// A user the operating system keeps away from the socket.
#[test]
fn cli_13_a_user_who_may_not_open_the_socket_is_refused() {
    let daemon = SimulatedDaemon::start();
    let mode = |path, mode| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    let command = fartlek(&["version"]).socket(&daemon.socket());
    let command = if rustix::process::geteuid().is_root() {
        mode(daemon.dir.path(), 0o755);
        command.uid(65534)
    } else {
        mode(&daemon.socket(), 0o000);
        command
    };
    let shown = command.run();
    assert_eq!(shown.code, 3);
    assert!(shown.stderr.contains("it refused this user"), "{shown}");
}

/// A user who can open the socket and is not in the control group.
#[test]
fn cli_13_a_user_the_daemon_refuses_is_told_so() {
    let daemon = ScriptedDaemon::answering(Err(Status::permission_denied("")));
    let shown = fartlek(&["version"]).socket(&daemon.socket()).run();
    assert_eq!(shown.code, 3);
    assert!(shown.stderr.contains("it refused this user"), "{shown}");
}

#[test]
fn a_daemon_that_never_answers_is_given_up_on() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("daemon.sock");
    let _listener = UnixListener::bind(&socket).unwrap();
    assert_snapshot!(fartlek(&["version"]).socket(&socket).run());
}

#[test]
fn cli_11_a_mistyped_command_gets_a_suggestion() {
    assert_snapshot!(fartlek(&["versoin"]).run());
}

#[test]
fn cli_11_a_mistyped_flag_gets_a_suggestion() {
    assert_snapshot!(fartlek(&["version", "--jsno"]).run());
}

#[test]
fn cli_1_a_result_that_cannot_be_written_is_a_failure() {
    // Only Linux has a file that is always full.
    if let Ok(full) = std::fs::File::options().write(true).open("/dev/full") {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_fartlek"))
            .args(["completions", "bash"])
            .stdout(full)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        let message = String::from_utf8(output.stderr).unwrap();
        assert!(
            message.starts_with("error: Could not print the result"),
            "{message}"
        );
    }
}

#[test]
fn a_reader_that_stops_early_is_not_a_failure() {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_fartlek"))
        .args(["completions", "bash"])
        .stdout(writer)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(output.stderr, b"");
}
