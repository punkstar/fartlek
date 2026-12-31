//! What a shell offers when somebody presses Tab (CLI-31). The scripts themselves come from a library
//! and are not snapshots. bash is on every machine that runs these tests, and the others may not be, so
//! what they are told is looked at instead.

use std::os::unix::net::UnixListener;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use crate::harness::{ScriptedDaemon, Shown, SimulatedDaemon, fartlek};

const APP: &str = "pretend-person/app";

#[test]
fn completions_prints_a_script_for_each_shell() {
    for (shell, sign) in [
        ("bash", "complete -o nospace -o bashdefault"),
        ("zsh", "#compdef fartlek"),
        (
            "fish",
            "complete --keep-order --exclusive --command fartlek",
        ),
    ] {
        let shown = fartlek(&["completions", shell]).run();
        assert_eq!((shown.code, shown.stderr.as_str()), (0, ""), "{shell}");
        assert!(shown.stdout.contains(sign), "{shown}");
        assert!(shown.stdout.contains("FARTLEK_COMPLETE"), "{shown}");
    }
}

/// What bash offers for the last of these words, one a line. Anything that is said on standard error
/// would land in the middle of what somebody types.
fn offered(socket: &Path, words: &str) -> Vec<String> {
    let program = Path::new(env!("CARGO_BIN_EXE_fartlek"));
    let script = fartlek(&["completions", "bash"]).run().stdout;
    // As bash does it when Tab is pressed after them.
    let ask = format!(
        "{script}\nCOMP_WORDS=({words}); COMP_CWORD=$((${{#COMP_WORDS[@]}} - 1)); COMP_TYPE=9\n\
         _clap_complete_fartlek fartlek \"${{COMP_WORDS[COMP_CWORD]}}\" ''\n\
         printf '%s\\n' \"${{COMPREPLY[@]}}\""
    );
    let system = std::env::var("PATH").expect("a path");
    let path = format!(
        "{}:{system}",
        program.parent().expect("a directory").display()
    );
    let output = Command::new("bash")
        .args(["--norc", "-c", &ask])
        .env("PATH", path)
        .env("FARTLEK_SOCKET", socket)
        .output()
        .expect("bash");
    let error = String::from_utf8_lossy(&output.stderr);
    assert_eq!(error, "", "{words}");
    let offered = String::from_utf8(output.stdout).expect("text");
    let offered = offered.lines().filter(|line| !line.is_empty());
    offered.map(str::to_owned).collect()
}

/// How long the program gives the daemon to say its names. After that it offers none, and does not say
/// why (CLI-31).
const PATIENCE: Duration = Duration::from_millis(300);

/// Asks until it is certain that the daemon has answered. On a busy machine it may be too late, and then
/// there are no names, whatever the daemon has. If there are none and all of it took less than the
/// daemon is given, the daemon has none.
fn answered(ask: impl Fn() -> Vec<String>) -> Vec<String> {
    let given_up = Instant::now() + Duration::from_secs(60);
    loop {
        let asked = Instant::now();
        let names = ask();
        if !names.is_empty() || asked.elapsed() < PATIENCE {
            return names;
        }
        assert!(Instant::now() < given_up, "it never answered in time");
    }
}

/// The same without the flags.
fn names(socket: &Path, words: &str) -> Vec<String> {
    let mut names = offered(socket, words);
    names.retain(|name| !name.starts_with('-'));
    names
}

#[test]
fn cli_31_commands_flags_and_values_are_completed() {
    let nowhere = Path::new("/nonexistent/daemon.sock");
    assert_eq!(offered(nowhere, "fartlek ver"), ["version"]);
    assert_eq!(offered(nowhere, "fartlek version --js"), ["--json"]);
    assert_eq!(offered(nowhere, "fartlek account cr"), ["create"]);
    assert_eq!(offered(nowhere, "fartlek --color al"), ["always"]);
    assert_eq!(offered(nowhere, "fartlek pre"), <[&str; 0]>::default());
}

/// Its history can be asked for, but nobody is reminded of it (RUN-83).
#[tokio::test]
async fn cli_31_run_83_the_name_of_a_runner_that_is_gone_is_not_offered() {
    let daemon = SimulatedDaemon::start_with_runners();
    let names = || answered(|| names(&daemon.socket(), "fartlek jobs ''"));
    assert!(names().contains(&"web".to_owned()));
    let removed = daemon.run(&["rm", "web", "--yes", "--local"]);
    assert_eq!(removed.code, 0, "{removed}");
    assert_eq!(daemon.run(&["jobs", "web"]).code, 0);
    let left = names();
    assert!(
        !left.is_empty() && !left.contains(&"web".to_owned()),
        "{left:?}"
    );
}

#[test]
fn cli_31_names_are_the_ones_that_the_daemon_has_at_that_moment() {
    let daemon = SimulatedDaemon::start_with_account();
    let names = |words: &str| answered(|| names(&daemon.socket(), words));
    assert_eq!(names("fartlek stop ''"), <[&str; 0]>::default());
    for name in ["web", "web-2", "api"] {
        let added = daemon.run(&["add", APP, "--name", name, "--stopped"]);
        assert_eq!(added.code, 0, "{added}");
    }
    assert_eq!(names("fartlek stop ''"), ["api", "web", "web-2"]);
    assert_eq!(names("fartlek stop w"), ["web", "web-2"]);
    // Each of several, also after a flag.
    assert_eq!(names("fartlek restart web --now a"), ["api"]);
    let pool = daemon.run(&["add", APP, "--name", "ios", "--count", "2", "--stopped"]);
    assert_eq!(pool.code, 0, "{pool}");
    // Wherever a runner's name goes, a pool's does too (CLI-30).
    for command in [
        "start", "stop", "restart", "rm", "repair", "status", "label", "env", "logs", "jobs",
    ] {
        assert_eq!(names(&format!("fartlek {command} a")), ["api"]);
        let ios = names(&format!("fartlek {command} i"));
        assert_eq!(ios, ["ios", "ios-1", "ios-2"], "{command}");
    }
    assert_eq!(names("fartlek add p"), [APP]);
    assert_eq!(names("fartlek add x/y --account c"), ["ci"]);
    assert_eq!(names("fartlek account rm ''"), ["ci"]);
    assert_eq!(names("fartlek setup --account c"), ["ci"]);
    assert_eq!(names("fartlek setup --runner p"), [APP]);
    // Something new has no name yet.
    assert_eq!(names("fartlek add x/y --name i"), <[&str; 0]>::default());
    assert_eq!(names("fartlek account create ''"), <[&str; 0]>::default());

    let removed = daemon.run(&["rm", "web", "--yes"]);
    assert_eq!(removed.code, 0, "{removed}");
    assert_eq!(names("fartlek stop w"), ["web-2"]);
    // The daemon that the command would talk to is the one that is asked.
    let other = SimulatedDaemon::start_with_runners();
    let socket = other.socket();
    let line = format!("fartlek --socket {} stop i", socket.display());
    assert_eq!(names(&line), ["ios-app", "ios-app-1", "ios-app-2"]);
}

/// Asks as the script for a shell does.
fn ask(shell: &str, socket: &Path, words: &[&str]) -> Shown {
    let last = (words.len() - 1).to_string();
    fartlek(&[&["--"], words].concat())
        .env("FARTLEK_COMPLETE", shell)
        .env("_CLAP_COMPLETE_INDEX", &last)
        .socket(socket)
        .run()
}

#[test]
fn cli_31_zsh_and_fish_get_the_same_names() {
    let daemon = SimulatedDaemon::start_with_runners();
    for shell in ["zsh", "fish"] {
        let names = answered(|| {
            let shown = ask(shell, &daemon.socket(), &["fartlek", "stop", "i"]);
            assert_eq!((shown.code, &*shown.stderr), (0, ""), "{shown}");
            shown.stdout.lines().map(str::to_owned).collect()
        });
        assert_eq!(names, ["ios-app", "ios-app-1", "ios-app-2"], "{shell}");
    }
}

/// None of these says a word, or ends as a failure. That the one who never answers is not waited for
/// longer than half a second is tested in `completion.rs`.
#[test]
fn cli_31_without_an_answer_there_are_no_names_and_no_error() {
    let dir = tempfile::tempdir().unwrap();
    let silent = dir.path().join("daemon.sock");
    let _listener = UnixListener::bind(&silent).unwrap();
    let too_old = ScriptedDaemon::with_version("0.0.1");
    let absent = dir.path().join("absent.sock");
    for socket in [&silent, &too_old.socket(), &absent] {
        assert_eq!(names(socket, "fartlek stop ''"), <[&str; 0]>::default());
        // What the program knows by itself is still there.
        assert_eq!(
            offered(socket, "fartlek stop --no"),
            ["--now", "--no-wait", "--no-color"]
        );
        for shell in ["bash", "zsh", "fish", "tcsh", ""] {
            for words in [
                &["fartlek", "stop", ""][..],
                &["fartlek", "nonsense", "x", ""],
            ] {
                let shown = ask(shell, socket, words);
                assert_eq!((shown.code, &*shown.stderr), (0, ""), "{shown}");
            }
        }
    }
}

/// The variable alone does not keep the program from doing what it is told.
#[test]
fn cli_31_only_the_script_gets_completions() {
    let shown = fartlek(&["--version"])
        .env("FARTLEK_COMPLETE", "bash")
        .run();
    assert!(shown.stdout.starts_with("fartlek "), "{shown}");
}

#[test]
fn completions_for_an_unknown_shell_is_a_wrong_command_line() {
    let shown = fartlek(&["completions", "fsh"]).run();
    assert_eq!(shown.code, 2);
    assert!(shown.stderr.contains("fish"), "{shown}");
}
