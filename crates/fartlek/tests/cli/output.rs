use insta::assert_snapshot;

use crate::harness::{ScriptedDaemon, SimulatedDaemon, fartlek};

const ESCAPE: char = '\x1b';

/// Everything that is not the result goes to standard error, `--verbose` included.
#[test]
fn cli_1_cli_7_verbose_says_what_it_is_doing_on_standard_error() {
    let daemon = ScriptedDaemon::with_version("0.0.9");
    let plain = fartlek(&["version"]).socket(&daemon.socket()).run();
    let verbose = fartlek(&["version", "--verbose"])
        .socket(&daemon.socket())
        .run();
    assert_eq!(plain.stdout, verbose.stdout);
    assert_snapshot!(verbose);
}

#[test]
fn cli_7_quiet_prints_only_errors() {
    let daemon = ScriptedDaemon::with_version("0.0.9");
    let quiet = fartlek(&["version", "--quiet"])
        .socket(&daemon.socket())
        .run();
    assert_eq!((quiet.stdout.as_str(), quiet.stderr.as_str()), ("", ""));
    assert_eq!(quiet.code, 0);

    let failed = fartlek(&["version", "--quiet"])
        .socket("/nonexistent/daemon.sock".as_ref())
        .run();
    assert_eq!((failed.code, failed.stdout.as_str()), (3, ""));
    assert!(failed.stderr.starts_with("error: "), "{failed}");
}

#[test]
fn cli_7_quiet_still_prints_json_that_was_asked_for() {
    let daemon = ScriptedDaemon::with_version("0.0.9");
    let shown = fartlek(&["version", "--quiet", "--json"])
        .socket(&daemon.socket())
        .run();
    serde_json::from_str::<serde_json::Value>(&shown.stdout).expect("one JSON document");
    assert_eq!(shown.stderr, "");
}

#[test]
fn cli_3_cli_4_a_terminal_gets_colour_and_the_same_words() {
    let daemon = ScriptedDaemon::with_version("0.0.9");
    let command = || fartlek(&["version"]).socket(&daemon.socket());
    let shown = command().on_terminal(80).run();

    let mut words = shown.stdout.clone() + &shown.stderr;
    for escape in ["\x1b[1m", "\x1b[33m", "\x1b[0m"] {
        words = words.replace(escape, "");
    }
    let plain = command().run();
    assert_eq!(words, plain.stdout + &plain.stderr);
    assert_snapshot!(shown);
}

#[test]
fn cli_3_each_stream_is_judged_by_itself() {
    let daemon = ScriptedDaemon::with_version("0.0.9");
    let shown = fartlek(&["version"])
        .socket(&daemon.socket())
        .stdout_on_terminal(80)
        .run();
    assert!(shown.stdout.contains(ESCAPE), "{shown}");
    assert!(!shown.stderr.contains(ESCAPE), "{shown}");
}

#[test]
fn cli_3_colour_can_be_turned_off_and_on() {
    let daemon = SimulatedDaemon::start();
    let colored = |args: &[&str], env: &[(&str, &str)], terminal: bool| {
        // A wrong command line follows the same rules as a command that works.
        [["version"].as_slice(), &["versoin"]].map(|command| {
            let mut run = fartlek(&[command, args].concat()).socket(&daemon.socket());
            if terminal {
                run = run.on_terminal(80);
            }
            for (name, value) in env {
                run = run.env(name, value);
            }
            let shown = run.run();
            (shown.stdout + &shown.stderr).contains(ESCAPE)
        })
    };
    let always = ["--color", "always"];

    assert_eq!(colored(&[], &[], true), [true; 2]);
    assert_eq!(colored(&[], &[], false), [false; 2]);
    assert_eq!(colored(&["--no-color"], &[], true), [false; 2]);
    assert_eq!(colored(&["--color", "never"], &[], true), [false; 2]);
    assert_eq!(colored(&[], &[("NO_COLOR", "1")], true), [false; 2]);
    assert_eq!(colored(&[], &[("TERM", "dumb")], true), [false; 2]);
    assert_eq!(colored(&always, &[], false), [true; 2]);
    assert_eq!(colored(&always, &[("NO_COLOR", "1")], false), [true; 2]);
}

#[test]
fn cli_5_a_table_fits_the_terminal() {
    let daemon = ScriptedDaemon::with_version("0.0.9-with-a-very-long-name");
    let shown = fartlek(&["version", "--no-color"])
        .socket(&daemon.socket())
        .stdout_on_terminal(28)
        .run();
    assert_snapshot!(shown);
}

#[test]
fn with_no_arguments_it_prints_help() {
    assert_snapshot!(fartlek(&[]).run());
}

#[test]
fn a_command_group_with_no_command_is_a_wrong_command_line() {
    let shown = fartlek(&["daemon"]).run();
    assert_eq!((shown.code, shown.stdout.as_str()), (2, ""));
}
