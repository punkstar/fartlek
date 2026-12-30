//! Following an operation (CLI-40, CLI-41), with one that only pretends to work.

use insta::assert_snapshot;
use serde_json::Value;

use crate::harness::{Fartlek, ScriptedDaemon, SimulatedDaemon, fartlek};

/// The first step of an operation that is slow enough to be seen from its start.
const FIRST: &str = "Prepare the pretend files";

fn on(daemon: &SimulatedDaemon, args: &[&str]) -> Fartlek {
    fartlek(args).socket(&daemon.socket())
}

#[test]
fn cli_40_an_operation_is_followed_step_by_step_to_its_result() {
    let daemon = SimulatedDaemon::start();
    assert_snapshot!(on(&daemon, &["pretend", "thing", "--step-time", "300"]).run());
}

#[test]
fn cli_40_the_command_fails_when_the_operation_does() {
    let daemon = SimulatedDaemon::start();
    let args = ["pretend", "thing", "--step-time", "300"];
    let args = [&args[..], &["--fail-at", "configure"]].concat();
    assert_snapshot!(on(&daemon, &args).run());

    // It fails again for whoever asks later.
    assert_eq!(on(&daemon, &["follow", "1"]).run().code, 1);
}

#[test]
fn cli_40_on_a_terminal_the_list_is_drawn_in_place() {
    let daemon = SimulatedDaemon::start();
    let args = ["pretend", "thing", "--step-time", "300"];
    let shown = on(&daemon, &args).on_terminal(80).run();

    assert_eq!(shown.code, 0, "{shown}");
    let frames: Vec<&str> = shown.stderr.split("\x1b[5A\x1b[J").collect();
    // One for each change, and those that turn the spinner.
    assert!(frames.len() > 6, "{shown}");
    for frame in &frames {
        assert_eq!(frame.lines().count(), 5, "{frame:?}");
    }
    assert!(frames[0].contains('·'), "{:?}", frames[0]);
    let last = frames.last().unwrap().replace("\x1b[32m", "");
    assert_eq!(
        last.replace("\x1b[0m", ""),
        "Operation 1: pretend to change thing\n  \
         ✓ Prepare the pretend files\n  \
         ✓ Register with nobody\n  \
         ✓ Configure nothing\n  \
         ✓ Finish pretending\n"
    );
}

#[test]
fn cli_2_cli_40_json_is_the_result_and_nothing_else() {
    let daemon = SimulatedDaemon::start();
    for (fail_at, code, state) in [("", 0, "succeeded"), ("register", 1, "failed")] {
        let args = ["pretend", "thing", "--step-time", "0", "--json"];
        let shown = on(&daemon, &[&args[..], &["--fail-at", fail_at]].concat()).run();
        assert_eq!(shown.code, code, "{shown}");
        let result: Value = serde_json::from_str(&shown.stdout).expect("one JSON document");
        assert_eq!(result["state"], state);
        assert_eq!(result["steps"].as_array().unwrap().len(), 4);
        assert!(result["finished_at"].as_str().unwrap().ends_with('Z'));
        if code == 1 {
            assert_eq!(result["error"]["reason"], "step_failed");
            assert_eq!(result["failed_step"], "register");
        }
    }
}

#[test]
fn cli_40_no_wait_prints_the_number_and_returns() {
    let daemon = SimulatedDaemon::start();
    let args = ["pretend", "thing", "--step-time", "1000", "--no-wait"];
    let shown = on(&daemon, &args).run();
    assert_eq!((shown.code, shown.stdout.as_str()), (0, "1\n"), "{shown}");
    assert_eq!(shown.stderr, "");

    // It is not over.
    let busy = on(&daemon, &["pretend", "thing"]).run();
    assert_snapshot!(busy);

    let args = [
        "pretend",
        "other",
        "--step-time",
        "0",
        "--no-wait",
        "--json",
    ];
    let shown = on(&daemon, &args).run();
    let started: Value = serde_json::from_str(&shown.stdout).expect("one JSON document");
    let id = started["operation"].as_u64().unwrap().to_string();
    let shown = on(&daemon, &["follow", &id]).run();
    assert_eq!(shown.code, 0, "{shown}");
}

#[test]
fn cli_41_ctrl_c_stops_following_and_not_the_operation() {
    let daemon = SimulatedDaemon::start();
    let shown = on(&daemon, &["pretend", "thing", "--step-time", "500"]).interrupted_at(FIRST);
    assert_snapshot!(shown);

    let shown = on(&daemon, &["follow", "1"]).run();
    assert_eq!(shown.code, 0, "{shown}");
    assert!(shown.stdout.contains("succeeded"), "{shown}");
}

#[test]
fn cli_7_quiet_follows_without_a_word() {
    let daemon = SimulatedDaemon::start();
    let args = ["pretend", "thing", "--step-time", "0", "--quiet"];
    let shown = on(&daemon, &args).run();
    assert_eq!((shown.code, shown.stdout.as_str()), (0, ""), "{shown}");
    assert_eq!(shown.stderr, "");
}

#[test]
fn a_daemon_that_dies_while_it_is_followed_is_not_the_operation_s_result() {
    let mut daemon = Some(SimulatedDaemon::start());
    let command = on(
        daemon.as_ref().unwrap(),
        &["pretend", "thing", "--step-time", "60000"],
    );
    let shown = command.run_with(FIRST, || drop(daemon.take()));
    assert_snapshot!(shown);
}

#[test]
fn dmn_33_the_exit_code_comes_from_the_daemon_s_reason() {
    let daemon = SimulatedDaemon::start();
    let unknown = on(&daemon, &["follow", "99"]).run();
    assert_eq!(unknown.code, 6, "{unknown}");
    assert!(unknown.stderr.contains("there is no operation 99"));
    let invalid = on(&daemon, &["pretend", "A thing"]).run();
    assert_eq!(invalid.code, 2, "{invalid}");
}

#[test]
fn only_a_simulated_daemon_is_asked_to_pretend() {
    let daemon = ScriptedDaemon::with_version(env!("CARGO_PKG_VERSION"));
    let shown = fartlek(&["pretend", "thing"])
        .socket(&daemon.socket())
        .run();
    assert_eq!(shown.code, 1);
    assert!(shown.stderr.contains("a real machine"), "{shown}");
    assert!(!fartlek(&["--help"]).run().stdout.contains("pretend"));
}
