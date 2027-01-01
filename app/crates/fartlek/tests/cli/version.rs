use insta::assert_snapshot;

use crate::harness::{ScriptedDaemon, SimulatedDaemon, fartlek};

#[test]
fn version_flag_prints_the_version() {
    let shown = fartlek(&["--version"]).run();
    assert_eq!(shown.code, 0);
    let version = format!("fartlek {}\n", env!("CARGO_PKG_VERSION"));
    assert_eq!(shown.stdout, version);
}

#[test]
fn version_shows_the_client_and_the_daemon() {
    let daemon = SimulatedDaemon::start();
    assert_snapshot!(daemon.run(&["version"]));
}

#[test]
fn cli_2_json_is_one_document_and_nothing_else() {
    let daemon = SimulatedDaemon::start();
    let shown = daemon.run(&["version", "--json"]);
    serde_json::from_str::<serde_json::Value>(&shown.stdout).expect("one JSON document");
    assert_snapshot!(shown);
}

#[test]
fn cli_2_json_is_complete_without_a_daemon() {
    let dir = tempfile::tempdir().unwrap();
    let shown = fartlek(&["version", "--json"])
        .socket(&dir.path().join("daemon.sock"))
        .run();
    serde_json::from_str::<serde_json::Value>(&shown.stdout).expect("one JSON document");
    assert_snapshot!(shown);
}

#[test]
fn dmn_61_a_daemon_of_another_version_gets_one_warning_line() {
    let daemon = ScriptedDaemon::with_version("0.0.9");
    let shown = fartlek(&["version"]).socket(&daemon.socket()).run();
    assert_eq!(shown.stderr.lines().count(), 1);
    assert_snapshot!(shown);
}

#[test]
fn dmn_61_whoever_is_older_than_the_daemon_is_told_to_upgrade() {
    let daemon = ScriptedDaemon::with_version("999.0.0");
    let shown = fartlek(&["version"]).socket(&daemon.socket()).run();
    assert_eq!(shown.stderr.lines().count(), 1);
    assert_snapshot!(shown);
}

#[test]
fn dmn_61_the_same_version_gets_no_warning() {
    let daemon = ScriptedDaemon::with_version(env!("CARGO_PKG_VERSION"));
    let shown = fartlek(&["version"]).socket(&daemon.socket()).run();
    assert_eq!((shown.code, shown.stderr.as_str()), (0, ""));
}

#[test]
fn the_socket_option_wins_over_the_environment() {
    let daemon = SimulatedDaemon::start();
    let socket = daemon.socket();
    let shown = fartlek(&["version", "--socket", socket.to_str().unwrap()])
        .env("FARTLEK_SOCKET", "/nonexistent/daemon.sock")
        .run();
    assert_eq!(shown.code, 0, "{shown}");
}
