//! `fartlek env` and `fartlek account path`, on a simulated daemon in a process of its own. What a job
//! finds of both is in `environment.rs`.

use fartlek_api::runners::v1::RunnerState;
use fartlek_api::simulation::v1::tell_pretend_runner_request::Order;
use insta::assert_snapshot;
use serde_json::{Value, json};

use crate::harness::{Between, Shown, SimulatedDaemon, fartlek};
use crate::running::wait_for_state;

const APP: &str = "pretend-person/app";

fn succeeds(daemon: &SimulatedDaemon, args: &[&str]) -> Shown {
    let shown = daemon.run(args);
    assert_eq!(shown.code, 0, "{shown}");
    shown
}

fn json_of(daemon: &SimulatedDaemon, args: &[&str]) -> Value {
    let shown = succeeds(daemon, &[args, &["--json"]].concat());
    serde_json::from_str(&shown.stdout).expect("one JSON document")
}

/// What each of these runners has.
fn env(daemon: &SimulatedDaemon, names: &[&str]) -> Vec<Value> {
    let mut shown = json_of(daemon, &[&["env"], names].concat());
    let runners = shown["runners"].as_array_mut().expect("runners");
    runners.iter_mut().map(|r| r["env"].take()).collect()
}

fn story(daemon: &SimulatedDaemon, commands: &[&[&str]]) -> String {
    let shown = commands.iter().map(|args| daemon.run(args).to_string());
    shown.collect::<Vec<_>>().join("\n")
}

#[tokio::test]
async fn run_3_cli_22_env_shows_and_changes_a_runner_s_variables() {
    let daemon = SimulatedDaemon::start_with_account();
    succeeds(&daemon, &["add", APP, "--name=web", "--env=KEEP=hunter1"]);
    wait_for_state(&daemon, RunnerState::Idle).await;
    succeeds(&daemon, &["add", APP, "--name=api", "--stopped"]);
    let story = story(
        &daemon,
        &[
            &["env", "api", "web"],
            &["env", "web", "A=hunter2", "B=", "--dry-run"],
            &["env", "web", "A=hunter2", "B="],
            &["env", "web", "--unset", "B", "--dry-run"],
            &["env", "web", "--unset", "B", "--unset", "GONE"],
            &["env", "api", "C=hunter3"],
            &["env", "web", "api", "D=hunter4", "--clear", "--dry-run"],
        ],
    );
    // Only what somebody typed has a value in it, and never what is printed.
    for line in story.lines().filter(|line| line.contains("hunter")) {
        assert!(line.starts_with("$ fartlek env "), "{line}");
    }
    assert_snapshot!(story);

    assert_eq!(
        env(&daemon, &["web", "api"]),
        [
            json!({ "KEEP": "hunter1", "A": "hunter2" }),
            json!({ "C": "hunter3" })
        ]
    );
    // One value can hold anything, and all of them can be replaced.
    succeeds(&daemon, &["env", "web", "api", "D=a=b c", "--clear"]);
    let replaced = json!({ "D": "a=b c" });
    assert_eq!(env(&daemon, &["web", "api"]), [replaced.clone(), replaced]);
    succeeds(&daemon, &["env", "web", "--clear"]);
    assert_eq!(env(&daemon, &["web"]), [json!({})]);
    assert!(!daemon.log().contains("hunter"), "{}", daemon.log());
}

/// Both have read what the runner has before either changes anything.
#[test]
fn run_3_two_people_who_change_one_runner_at_the_same_moment_undo_nothing() {
    let daemon = SimulatedDaemon::start_with_account();
    let add = ["add", APP, "--name=web", "--stopped"];
    succeeds(
        &daemon,
        &[&add[..], &["--env=KEEP=0", "--env=OLD=0"]].concat(),
    );
    let between = Between::gathering(&daemon, "ChangeRunnerEnv", 2);
    let start = |args: &[&str]| fartlek(args).socket(&between.socket()).start();
    let both = [
        start(&["env", "web", "A=1", "--unset=OLD"]),
        start(&["env", "web", "B=2"]),
    ];
    for shown in both.map(|started| started.finish()) {
        assert_eq!(shown.code, 0, "{shown}");
    }
    assert_eq!(
        env(&daemon, &["web"]),
        [json!({ "KEEP": "0", "A": "1", "B": "2" })]
    );
}

#[tokio::test]
async fn cli_22_a_dry_run_is_refused_where_the_change_would_be() {
    let daemon = SimulatedDaemon::start_with_account();
    succeeds(&daemon, &["add", APP, "--name=web"]);
    wait_for_state(&daemon, RunnerState::Idle).await;
    daemon.tell("web", Order::StartJob("build".into())).await;
    wait_for_state(&daemon, RunnerState::Busy).await;
    // It waits for the job, and is the operation in progress as long as that runs.
    succeeds(&daemon, &["stop", "web", "--no-wait"]);
    for (args, code) in [
        (&["env", "web", "A=1"][..], 1),
        (&["env", "wbe", "A=1"], 6),
        (&["account", "path", "ic", "/bin"], 6),
    ] {
        let dry = daemon.run(&[args, &["--dry-run"]].concat());
        let real = daemon.run(args);
        assert_eq!((dry.code, real.code), (code, code), "{dry}{real}");
        assert_eq!(dry.stderr, real.stderr);
        assert_eq!(dry.stdout, "");
    }
    succeeds(&daemon, &["add", APP, "--name=api", "--stopped"]);
    // One of two can be changed, and that is what the real command would do.
    let dry = daemon.run(&["env", "web", "api", "A=1", "--dry-run"]);
    assert_eq!(dry.code, 5, "{dry}");
    let (would, busy) = (&dry.stdout, &dry.stderr);
    assert!(would.contains("`api`") && !would.contains("`web`"), "{dry}");
    assert!(busy.contains("\"web\""), "{dry}");
    assert_eq!(env(&daemon, &["web", "api"]), [json!({}), json!({})]);
}

/// It would do what is only to be looked at, if it were asked with a call that it knows.
#[test]
fn cli_22_dmn_61_a_daemon_that_is_too_old_for_a_dry_run_changes_nothing() {
    let daemon = SimulatedDaemon::start_with_account();
    succeeds(&daemon, &["add", APP, "--name=web", "--stopped"]);
    let old = Between::without(&daemon, &["ChangeRunnerEnv", "CheckAccountPath"]);
    for args in [
        &["env", "web", "A=1", "--dry-run"][..],
        &["env", "web", "A=1"],
        &["account", "path", "ci", "/bin", "--dry-run"],
    ] {
        let shown = fartlek(args).socket(&old.socket()).run();
        assert_eq!(shown.code, 1, "{shown}");
        let next = "`sudo fartlek daemon install`";
        assert!(shown.stderr.contains(next), "{shown}");
    }
    assert_eq!(env(&daemon, &["web"]), [json!({})]);
    let path = json_of(&daemon, &["account", "path", "ci"]);
    assert_eq!(path["default"], true);
}

#[test]
fn run_4_dmn_31_env_refuses_what_belongs_to_github_and_changes_nothing() {
    let daemon = SimulatedDaemon::start_with_account();
    succeeds(
        &daemon,
        &["add", APP, "--name=web", "--env=A=1", "--stopped"],
    );
    for (args, code) in [
        (&["web", "FINE=1", "GITHUB_TOKEN=hunter2"][..], 2),
        (&["web", "ACTIONS_X=hunter2"], 2),
        (&["web", "RUNNER_X=hunter2"], 2),
        (&["web", "a-b=hunter2"], 2),
        (&["web", "=hunter2"], 2),
        (&["web", "--unset", "GITHUB_TOKEN"], 2),
        (&["web", "FINE=1", "--unset", "FINE"], 2),
        (&["web", "--unset", "A", "--clear"], 2),
        (&["FINE=hunter2"], 2),
        (&["web", "wbe", "FINE=1"], 6),
    ] {
        let shown = daemon.run(&[&["env"], args].concat());
        assert_eq!(shown.code, code, "{shown}");
        let quiet = !shown.stderr.contains("hunter2") && !shown.stdout.contains("hunter2");
        assert!(quiet, "{shown}");
        assert_eq!(env(&daemon, &["web"]), [json!({ "A": "1" })]);
    }
}

#[tokio::test]
async fn acc_30_run_34_cli_22_account_path_shows_sets_and_resets() {
    let daemon = SimulatedDaemon::start_with_account();
    succeeds(&daemon, &["add", APP, "--name=web"]);
    wait_for_state(&daemon, RunnerState::Idle).await;
    let story = story(
        &daemon,
        &[
            &["account", "path", "ci"],
            &["account", "path", "ci", "/opt/tools:/bin", "--dry-run"],
            &["account", "path", "ci", "/opt/tools:/bin"],
            &["account", "path", "ci"],
            &["account", "path", "ci", "--json"],
            &["account", "path", "ci", "--default"],
            &["account", "path", "ci", "bin"],
            &["account", "path", "ci", ""],
            &["account", "path", "ic"],
        ],
    );
    assert_snapshot!(story);
    let shown = json_of(&daemon, &["account", "path", "ci"]);
    assert_eq!(shown["default"], true);
    let both = daemon.run(&["account", "path", "ci", "/bin", "--default"]);
    assert_eq!(both.code, 2, "{both}");
}

#[test]
fn acc_25_acc_30_an_account_can_have_a_path_from_the_start() {
    let daemon = SimulatedDaemon::start();
    let path = |name: &str| json_of(&daemon, &["account", "path", name])["path"].take();
    let create = ["account", "create", "builds"];
    let adopt = ["account", "adopt", "ci", "--user=ci"];
    for args in [&create[..], &adopt] {
        let wrong = daemon.run(&[args, &["--path=~/bin"]].concat());
        assert_eq!(wrong.code, 2, "{wrong}");
        succeeds(&daemon, &[args, &["--path=/a:/b", "--dry-run"]].concat());
    }
    assert_eq!(json_of(&daemon, &["account", "ls"])["accounts"], json!([]));

    succeeds(&daemon, &[&adopt[..], &["--path", "/a:/b"]].concat());
    assert_eq!(path("ci"), "/a:/b");
    succeeds(&daemon, &[&create[..], &["--path", "/c"]].concat());
    assert_eq!(path("builds"), "/c");
    // Creating it again finishes it, and leaves alone what nobody mentioned.
    succeeds(&daemon, &create);
    assert_eq!(path("builds"), "/c");
    succeeds(&daemon, &[&create[..], &["--path", "/d"]].concat());
    assert_eq!(path("builds"), "/d");
    // Another account by that name has nothing of it.
    succeeds(&daemon, &["account", "rm", "builds", "--yes"]);
    succeeds(&daemon, &create);
    let shown = json_of(&daemon, &["account", "path", "builds"]);
    assert_eq!(shown["default"], true);
}
