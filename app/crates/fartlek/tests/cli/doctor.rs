//! `fartlek doctor` (CLI-53, CLI-55), on machines on which something has been put wrong. What the daemon
//! finds is proven where it looks; here it is shown together with what only a client can see.

use std::fs;
use std::time::{Duration, Instant};

use fartlek_api::runners::v1::RunnerState;
use fartlek_api::simulation::v1::GithubFault;
use insta::assert_snapshot;
use rustix::process::{Signal, kill_process};
use serde_json::{Value, json};

use crate::harness::{ScriptedDaemon, Shown, SimulatedDaemon, fartlek};
use crate::running::{add_web, wait_for_state};
use crate::service::Machine;

const USER: &str = "GET /user";
const REPOSITORY: &str = "GET /repos/{owner}/{repo}";

fn json(shown: &Shown) -> Value {
    serde_json::from_str(&shown.stdout).expect("one JSON document")
}

fn rules(shown: &Shown) -> Vec<String> {
    let shown = json(shown);
    let findings = shown["findings"].as_array().expect("findings").iter();
    let rules = findings.map(|finding| finding["rule"].as_str().expect("a rule").to_owned());
    rules.collect()
}

fn unchecked(shown: &Shown) -> Vec<Value> {
    let shown = json(shown);
    let unchecked = shown["unchecked"].as_array().expect("a list").iter();
    unchecked
        .map(|unchecked| unchecked["rules"].clone())
        .collect()
}

/// Runs `doctor` on a pretend machine whose daemon may not run.
fn doctor(machine: &Machine, more: &[&str]) -> Shown {
    let dir = machine.dir.path().to_str().expect("text");
    let args = [&["doctor", "--simulate", "--dir", dir], more].concat();
    fartlek(&args).run()
}

#[tokio::test]
async fn cli_53_a_healthy_machine_gets_one_calm_line() {
    let daemon = SimulatedDaemon::start_with_account();
    let empty = daemon.run(&["doctor"]);
    assert_eq!(empty.code, 0, "{empty}");
    add_web(&daemon).await;
    assert_snapshot!("cli_53_healthy", daemon.run(&["doctor"]));
    let shown = daemon.run(&["doctor", "--json"]);
    assert_eq!((shown.code, &*shown.stderr), (0, ""), "{shown}");
    let version = env!("CARGO_PKG_VERSION");
    let expected = json!({
        "healthy": true,
        "client_version": version,
        "daemon_version": version,
        "login": "pretend-person",
        "runners": 1,
        "left": null,
        "findings": [],
        "unchecked": [],
        "notes": [],
        "accepted": [],
    });
    assert_eq!(json(&shown), expected);
}

#[tokio::test]
async fn cli_53_run_46_acc_43_each_finding_has_its_rule_and_its_fix() {
    let daemon = SimulatedDaemon::start_with_account();
    add_web(&daemon).await;
    let runners = daemon.dir().join("state/data/runners");
    fs::create_dir(runners.join("ghost")).unwrap();
    fs::create_dir(runners.join("Not a runner")).unwrap();
    daemon.set_user("boss", true, false).await;
    fs::create_dir_all(daemon.dir().join("homes")).unwrap();
    std::os::unix::fs::symlink("/", daemon.dir().join("homes/boss")).unwrap();
    let shown = daemon.run(&["doctor"]);
    let dir = daemon.dir().to_string_lossy();
    assert_snapshot!(
        "cli_53_unhealthy",
        shown.to_string().replace(&*dir, "[DIR]")
    );

    let shown = daemon.run(&["doctor", "--json"]);
    assert_eq!(shown.code, 5);
    assert_eq!(json(&shown)["healthy"], false);
    assert_eq!(rules(&shown), ["RUN-46", "RUN-46"]);
    assert_eq!(json(&shown)["findings"][1]["about"][0]["kind"], "directory");
    // What could not be checked is not healthy either.
    fs::remove_dir(runners.join("ghost")).unwrap();
    fs::remove_dir(runners.join("Not a runner")).unwrap();
    let shown = daemon.run(&["doctor", "--json"]);
    assert_eq!((shown.code, rules(&shown)), (5, vec![]));
    assert_eq!(unchecked(&shown), [json!(["ACC-43"])]);
}

/// `status` says it for each runner, and leaves the rest to `doctor`.
#[tokio::test]
async fn run_5_a_runner_that_waits_for_somebody_is_found_and_is_in_status_once() {
    let daemon = SimulatedDaemon::start_with_account();
    add_web(&daemon).await;
    daemon.remove_user("ci").await;
    daemon.run(&["restart", "web", "--now"]);
    wait_for_state(&daemon, RunnerState::Blocked).await;
    let shown = daemon.run(&["doctor", "--json"]);
    assert_eq!((shown.code, rules(&shown)), (5, vec!["RUN-5".to_owned()]));
    let status = daemon.run(&["status"]);
    assert_eq!(status.code, 0);
    assert!(status.stdout.contains("web is blocked"), "{status}");
    assert!(!status.stdout.contains("fartlek doctor"), "{status}");

    let runners = daemon.dir().join("state/data/runners");
    fs::create_dir(runners.join("ghost")).unwrap();
    let status = daemon.run(&["status"]);
    let line = "\n1 thing needs attention. `fartlek doctor` says what, and what to do about it.\n";
    assert!(status.stdout.contains(line), "{status}");
}

#[tokio::test]
async fn gh_4_gh_8_what_is_wrong_with_the_sign_in_is_found() {
    let daemon = SimulatedDaemon::start_with_account();
    add_web(&daemon).await;
    let doctor = || daemon.run(&["doctor", "--json"]);
    for (call, fault, rule) in [
        (USER, GithubFault::BadToken, "GH-8"),
        (REPOSITORY, GithubFault::Hide, "GH-4"),
        (REPOSITORY, GithubFault::Refuse, "GH-4"),
    ] {
        daemon.break_github(call, fault).await;
        let shown = doctor();
        assert_eq!((shown.code, rules(&shown)), (5, vec![rule.to_owned()]));
        if fault == GithubFault::Hide {
            assert_snapshot!("gh_4_target", daemon.run(&["doctor"]));
        }
        daemon.break_github(call, GithubFault::Unspecified).await;
        assert_eq!(doctor().code, 0);
    }
    // GitHub says nothing about the token then.
    for call in [USER, REPOSITORY] {
        daemon.break_github(call, GithubFault::RateLimit).await;
        let shown = doctor();
        assert_eq!((shown.code, rules(&shown)), (5, vec![]));
        assert!(unchecked(&shown)[0].to_string().contains("GH-4"));
        daemon.break_github(call, GithubFault::Unspecified).await;
    }
}

/// A real daemon, as far as `doctor` can tell. It is an older one, or a newer one, that looks for
/// nothing. There is no token anywhere, so nothing is asked of GitHub.
#[test]
fn dmn_61_gh_6_another_version_and_no_token_are_found() {
    let home = tempfile::tempdir().unwrap();
    let doctor = |version: &str, more: &[&str]| {
        let daemon = ScriptedDaemon::with_version(version);
        let command = fartlek(&[&["doctor"], more].concat());
        command.socket(&daemon.socket()).home(home.path()).run()
    };
    assert_snapshot!("dmn_61_older_daemon", doctor("0.0.9", &[]));
    let older = doctor("0.0.9", &["--json"]);
    assert_eq!(rules(&older), ["DMN-61", "GH-6"]);
    let install = "sudo fartlek daemon install";
    assert_eq!(json(&older)["findings"][0]["command"], install);
    let newer = doctor("999.0.0", &["--json"]);
    assert_eq!(rules(&newer), ["DMN-61", "GH-6"]);
    assert_eq!(json(&newer)["findings"][0]["command"], Value::Null);
    let same = doctor(env!("CARGO_PKG_VERSION"), &["--json"]);
    assert_eq!(rules(&same), ["GH-6"]);
    assert_eq!(json(&same)["login"], Value::Null);
}

/// This is the real machine. Linux does not say yet where Fartlek's files go there, so there is nowhere
/// to look for a daemon, and `doctor` stops with that. macOS says it. What `doctor` finds on a real Mac
/// is proven once its daemon can be installed (F-021b).
#[cfg(target_os = "linux")]
#[test]
fn cli_1_cli_10_where_no_layout_is_known_doctor_says_so_and_what_to_do() {
    let home = tempfile::tempdir().unwrap();
    for more in [&[][..], &["--json"]] {
        let command = fartlek(&[&["doctor"], more].concat());
        let shown = command.home(home.path()).run();
        assert_eq!((shown.code, &*shown.stdout), (1, ""), "{shown}");
        for part in [
            "error: Could not look at the daemon,",
            "because Fartlek cannot say where its files go on ",
            "that part is not implemented.",
            "`--simulate --dir <directory>`",
        ] {
            assert!(shown.stderr.contains(part), "{part}: {shown}");
        }
        assert_eq!(fs::read_dir(home.path()).unwrap().count(), 0);
    }
}

/// What a person sees who has a token for github.com, or one that is no good.
#[cfg(target_os = "linux")]
#[test]
fn gh_1_gh_8_a_real_daemon_s_client_uses_the_person_s_own_token() {
    use crate::harness::DotCom;
    use fartlek_github::fake::PRETEND_TOKEN;

    let dot_com = DotCom::start();
    let daemon = ScriptedDaemon::with_version(env!("CARGO_PKG_VERSION"));
    let doctor = |token: &str| {
        let command = dot_com
            .command(&["doctor", "--json"])
            .env("GH_TOKEN", token);
        command.socket(&daemon.socket()).run()
    };
    let good = doctor(PRETEND_TOKEN);
    assert_eq!(rules(&good), [""; 0]);
    assert_eq!(json(&good)["login"], "pretend-person");
    let bad = doctor("ghp_not_a_real_token");
    assert_eq!(rules(&bad), ["GH-8"]);
    assert!(bad.stdout.contains("GH_TOKEN"), "{bad}");
    assert!(!bad.to_string().contains("ghp_"), "{bad}");
}

#[test]
fn dmn_2_without_a_daemon_that_is_the_first_finding() {
    let empty = Machine::new();
    let absent = doctor(&empty, &[]);
    assert_snapshot!("dmn_2_not_installed", empty.named(&absent));
    let nothing = fs::read_dir(empty.dir.path()).unwrap().count();
    assert_eq!(nothing, 0, "looking changed something");

    let machine = Machine::installed_with_account();
    assert_eq!(doctor(&machine, &[]).code, 0);
    let process = machine.daemon();
    kill_process(process, Signal::KILL).unwrap();
    let given_up = Instant::now() + Duration::from_secs(20);
    let dead = loop {
        let shown = doctor(&machine, &["--json"]);
        // Until it has gone, it may answer still, or be a service that runs and does not answer.
        if shown.stdout.contains("daemon restart") {
            break shown;
        }
        assert!(Instant::now() < given_up, "{shown}");
    };
    assert_eq!(dead.code, 5);
    let restart = json(&dead)["findings"][0]["command"].clone();
    assert!(
        restart
            .as_str()
            .unwrap()
            .starts_with("fartlek daemon restart --simulate")
    );
    assert_eq!(json(&dead)["left"], Value::Null);
    assert_snapshot!("dmn_2_not_running", machine.named(&doctor(&machine, &[])));

    // What was installed is another version, although nothing of it runs.
    let record = machine.dir.path().join("daemon-service.json");
    let text = fs::read_to_string(&record).unwrap();
    let version = format!("{:?}", env!("CARGO_PKG_VERSION"));
    fs::write(&record, text.replace(&version, "\"0.0.9\"")).unwrap();
    let older = doctor(&machine, &["--json"]);
    assert_eq!(rules(&older), ["DMN-2", "DMN-61"], "{older}");
    machine.does(&["install"]);
    assert_eq!(doctor(&machine, &[]).code, 0);
}

#[test]
fn dmn_2_a_daemon_that_was_started_by_hand_is_found() {
    let machine = Machine::new();
    let by_hand = SimulatedDaemon::start_with(machine.dir.path(), &["--empty"]);
    let shown = doctor(&machine, &["--json"]);
    assert_eq!(rules(&shown), ["DMN-2"], "{shown}");
    // Its socket says nothing about a service.
    assert_eq!(by_hand.run(&["doctor"]).code, 0);
}

/// Each command that CLI-55 lists, and what `doctor` says before and after.
#[test]
fn cli_55_after_everything_was_removed_nothing_is_left() {
    let machine = Machine::installed_with_account();
    machine.run(&["account", "create", "builds"]);
    for (name, account) in [("one", "ci"), ("two", "builds")] {
        let add = [
            "add",
            "pretend-person/app",
            "--name",
            name,
            "--account",
            account,
        ];
        machine.run(&add);
    }
    assert_eq!(doctor(&machine, &[]).code, 0);
    machine.run(&["rm", "one", "two", "--yes"]);
    // Somebody forgets one.
    machine.does(&["uninstall", "--yes"]);
    let shown = doctor(&machine, &[]);
    assert_snapshot!("cli_55_an_account_is_left", machine.named(&shown));
    let left = json(&doctor(&machine, &["--json"]))["left"].take();
    assert_eq!(left["users"], json!(["_fartlek-builds"]));
    assert_eq!(left["services"], json!([]));

    machine.does(&["install"]);
    machine.run(&["account", "rm", "builds", "--yes"]);
    machine.run(&["account", "rm", "ci", "--yes"]);
    machine.does(&["uninstall", "--yes"]);
    let shown = doctor(&machine, &[]);
    assert_snapshot!("cli_55_nothing_is_left", machine.named(&shown));
    let shown = doctor(&machine, &["--json"]);
    assert_eq!(rules(&shown), ["DMN-2"], "{shown}");
    assert_eq!(unchecked(&shown), [Value::Null; 0]);
    assert!(!machine.dir.path().join("state").exists());
    let left = json(&doctor(&machine, &["--json"]))["left"].take();
    let nothing = json!({
        "services": [], "users": [], "program": null, "state_directory": null
    });
    assert_eq!(left, nothing);
}
