//! `fartlek export` (CFG-40, CFG-41), on a simulated daemon in a process of its own.

use fartlek_api::simulation::v1::GithubFault;
use insta::assert_snapshot;

use crate::adding::REGISTER;
use crate::config::{file, run, runner};
use crate::harness::{Shown, SimulatedDaemon};
use crate::storage::{mkdir, volume};

const APP: &str = "pretend-person/app";

fn succeeds(daemon: &SimulatedDaemon, args: &[&str]) -> Shown {
    let shown = daemon.run(args);
    assert_eq!(shown.code, 0, "{shown}");
    shown
}

/// Neither `plan` nor `apply` finds anything to do with what was exported.
fn assert_changes_nothing(daemon: &SimulatedDaemon, text: &str) {
    for command in ["plan", "apply"] {
        let shown = run(daemon, text, &[command, "--prune"]);
        assert_eq!((shown.code, &*shown.stderr), (0, ""), "{shown}\n{text}");
        assert_eq!(shown.stdout.lines().count(), 1, "{shown}");
        assert!(
            shown.stdout.contains("There is nothing to change."),
            "{shown}"
        );
    }
}

#[test]
fn cfg_40_cfg_41_what_is_exported_changes_nothing_when_it_is_applied() {
    let daemon = SimulatedDaemon::start_with_account();
    assert_changes_nothing(&daemon, &succeeds(&daemon, &["export"]).stdout);
    for args in [
        &["account", "create", "new", "--path", "/usr/bin:/bin"][..],
        &[
            "add",
            APP,
            "--name",
            "web",
            "--account",
            "ci",
            "--count",
            "3",
            "--labels",
            "xcode,gpu",
        ],
        &[
            "add",
            "pretend-org",
            "--name",
            "mini",
            "--account",
            "new",
            "--group",
            "Default",
        ],
        &["env", "web", "A=x \"y\"", "B="],
        &[
            "add",
            APP,
            "--name",
            "api",
            "--account",
            "ci",
            "--count",
            "2",
            "--stopped",
        ],
        &["label", "api-2", "--labels", "slow"],
    ] {
        succeeds(&daemon, args);
    }
    let exported = succeeds(&daemon, &["export"]);
    assert_eq!(exported.stderr, "");
    let dir = daemon.dir().to_string_lossy().into_owned();
    assert_snapshot!("exported", exported.stdout.replace(&dir, "[DIR]"));
    assert_changes_nothing(&daemon, &exported.stdout);
    // It is what was asked for (CLI-7).
    assert_eq!(
        succeeds(&daemon, &["export", "--quiet"]).stdout,
        exported.stdout
    );
}

/// The pretend machine that people try things on has a bit of everything.
#[test]
fn cfg_40_the_pretend_machine_is_described_too() {
    let daemon = SimulatedDaemon::start_with_runners();
    let exported = succeeds(&daemon, &["export"]);
    let plan = run(&daemon, &exported.stdout, &["plan", "--prune"]);
    assert_eq!(plan.code, 0, "{plan}");
    // Only what has failed is repaired, and `export` has said so.
    let changes = plan.stdout.lines().filter(|line| line.starts_with("  "));
    for line in changes {
        assert!(line.contains("repair it, because"), "{plan}");
        let name = line
            .trim()
            .trim_start_matches("runner ")
            .split(':')
            .next()
            .unwrap();
        let said = format!("The runner `{name}` has failed.");
        assert!(exported.stderr.contains(&said), "{exported}");
    }
}

#[tokio::test]
async fn cfg_40_a_runner_that_has_failed_is_exported_with_a_warning() {
    let daemon = SimulatedDaemon::start_with_account();
    daemon.break_github(REGISTER, GithubFault::Hide).await;
    let failed = daemon.run(&["add", APP, "--name", "web", "--stopped"]);
    assert_eq!(failed.code, 1, "{failed}");
    let exported = succeeds(&daemon, &["export"]);
    assert!(exported.stdout.contains("name = \"web\""), "{exported}");
    assert_eq!(
        exported.stderr,
        "warning: The runner `web` has failed. Applying the file repairs it.\n"
    );
}

/// The storage root is the one that the machine has, also after a file chose it.
#[tokio::test]
async fn cfg_33_cfg_40_a_storage_root_that_was_chosen_is_exported() {
    let daemon = SimulatedDaemon::start_with_account();
    daemon.set_volume(volume(&daemon)).await;
    let path = mkdir(&daemon, "Data/fartlek");
    let line = format!("root = {path:?}");
    let text = file(&format!(
        "[storage]\n{line}\n{}",
        runner("web", "run = \"stopped\"")
    ));
    let applied = run(&daemon, &text, &["apply", "--yes"]);
    assert_eq!(applied.code, 0, "{applied}");
    let exported = succeeds(&daemon, &["export"]).stdout;
    assert!(exported.contains(&line), "{exported}");
    assert_changes_nothing(&daemon, &exported);
    assert_changes_nothing(&daemon, &text);
}

/// Applying what was exported turns metrics on again, and off only if the file says so.
#[test]
fn cfg_40_met_6_metrics_are_exported_and_applied() {
    let daemon = SimulatedDaemon::start_with_account();
    let off = succeeds(&daemon, &["export"]).stdout;
    assert!(!off.contains("metrics"), "{off}");
    succeeds(&daemon, &["metrics", "on", "--listen", "127.0.0.1:0"]);
    let on = succeeds(&daemon, &["export"]).stdout;
    assert!(on.contains("[metrics]\nlisten = \"127.0.0.1:0\"\n"), "{on}");
    assert_changes_nothing(&daemon, &on);
    // A file that says nothing of them leaves them alone, also with `--prune`.
    assert_changes_nothing(&daemon, &off);

    let is_on = || succeeds(&daemon, &["metrics", "status", "--json"]).stdout;
    let say_off = on.replace("127.0.0.1:0", "off");
    let applied = run(&daemon, &say_off, &["apply"]);
    assert_eq!(applied.code, 0, "{applied}");
    assert_snapshot!("metrics_turned_off", applied);
    assert!(is_on().contains("\"on\": false"), "{}", is_on());
    assert_changes_nothing(&daemon, &say_off);
    let applied = run(&daemon, &on, &["apply"]);
    assert_eq!(applied.code, 0, "{applied}");
    assert!(is_on().contains("\"on\": true"), "{}", is_on());

    let everywhere = on.replace("127.0.0.1:0", "0.0.0.0:10062");
    let refused = run(&daemon, &everywhere, &["apply"]);
    assert_eq!(refused.code, 5, "{refused}");
    assert_snapshot!("metrics_not_possible", refused);
}
