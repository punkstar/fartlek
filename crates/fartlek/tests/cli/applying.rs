//! `fartlek apply` (CFG-30 to CFG-35), on a simulated daemon in a process of its own.

use std::fs;

use fartlek_api::simulation::v1::GithubFault;
use fartlek_api::simulation::v1::tell_pretend_runner_request::Order;
use fartlek_core::Target;
use insta::assert_snapshot;
use serde_json::{Value, json};

use crate::adding::{REGISTER, app, until_registering};
use crate::config::{directory, file, json, run, runner};
use crate::harness::{Shown, SimulatedDaemon};
use crate::running::wait_until;
use crate::storage::{mkdir, volume};

const APP: &str = "pretend-person/app";
const ORG: &str = "pretend-org";
const SET_LABELS: &str = "PUT /repos/{owner}/{repo}/actions/runners/{id}/labels";

fn succeeds(daemon: &SimulatedDaemon, args: &[&str]) -> Shown {
    let shown = daemon.run(args);
    assert_eq!(shown.code, 0, "{shown}");
    shown
}

/// Applies a file and answers whatever it asks.
fn apply(daemon: &SimulatedDaemon, text: &str) -> Shown {
    run(daemon, text, &["apply", "--yes"])
}

/// What a person sees at the end. The steps before that come in an order that depends on the machine.
fn end(shown: &Shown) -> String {
    let errors = shown.stderr.find("error:");
    let errors = errors.map_or("", |at| &shown.stderr[at..]);
    format!("exit code {}\n{}---\n{errors}", shown.code, shown.stdout)
}

/// All runners, by name.
fn runners(daemon: &SimulatedDaemon) -> Vec<Value> {
    let shown = json(&succeeds(daemon, &["status", "--all", "--json"]));
    shown["runners"].as_array().expect("a list").clone()
}

fn names(daemon: &SimulatedDaemon) -> Vec<String> {
    let name = |runner: &Value| runner["name"].as_str().expect("a name").to_owned();
    runners(daemon).iter().map(name).collect()
}

fn state(daemon: &SimulatedDaemon, name: &str) -> Value {
    let mut runners = runners(daemon);
    let mut found = runners.iter_mut().filter(|runner| runner["name"] == name);
    found.next().expect("the runner")["state"].take()
}

async fn on_github(daemon: &SimulatedDaemon, target: &Target) -> Vec<String> {
    let known = daemon.github().runners(target).await.expect("the runners");
    let mut names: Vec<_> = known.into_iter().map(|runner| runner.name).collect();
    names.sort();
    names
}

/// There is nothing left to do, and nothing is done (CFG-33).
fn assert_as_the_file_says(daemon: &SimulatedDaemon, text: &str, args: &[&str]) {
    let before = daemon.log().matches("An operation started.").count();
    let again = run(daemon, text, &[&["apply"], args].concat());
    assert_eq!((again.code, &*again.stderr), (0, ""), "{again}");
    assert!(
        again.stdout.contains("There is nothing to change."),
        "{again}"
    );
    let after = daemon.log().matches("An operation started.").count();
    assert_eq!(after, before);
}

/// Every kind of change there is, on a machine that has something of each.
#[tokio::test]
async fn cfg_30_cfg_31_cfg_33_a_file_is_applied_and_then_there_is_nothing_to_do() {
    let daemon = SimulatedDaemon::start_with_account();
    daemon.set_user("me", false, false).await;
    succeeds(&daemon, &["account", "create", "old"]);
    for (name, more) in [
        ("web", &["--labels", "a", "--env", "A=hunter2"][..]),
        ("api", &["--account", "old"]),
        ("gone", &["--account", "old"]),
        // Its name is the one of several in the file.
        ("ios", &[]),
    ] {
        let add = ["add", APP, "--name", name, "--stopped"];
        let account = if more.contains(&"--account") {
            &[][..]
        } else {
            &["--account", "ci"]
        };
        succeeds(&daemon, &[&add[..], account, more].concat());
    }
    let text = [
        "version = 1\n[accounts.ci]\nkind = \"existing\"\nuser = \"ci\"\npath = \"/bin\"\n",
        "[accounts.me]\nkind = \"existing\"\nuser = \"me\"\n",
        "[accounts.new]\nkind = \"managed\"\npath = \"/usr/bin\"\n",
        &runner(
            "web",
            "account = \"ci\"\nlabels = [\"b\"]\nenv.B = \"hunter3\"",
        ),
        &runner("api", "account = \"new\"\nrun = \"stopped\""),
        &runner(
            "ios",
            "account = \"new\"\ncount = 2\nlabels = [\"xcode\"]\nrun = \"stopped\"",
        ),
        &runner(
            "mini",
            "account = \"me\"\norg = \"pretend-org\"\nrun = \"stopped\"",
        ),
    ]
    .concat();
    let applied = run(&daemon, &text, &["apply", "--prune", "--yes"]);
    assert_eq!(applied.code, 0, "{applied}");
    assert_snapshot!("applied", end(&applied));
    assert!(!format!("{applied}{}", daemon.log()).contains("hunter"));

    assert_eq!(names(&daemon), ["api", "ios-1", "ios-2", "mini", "web"]);
    let all = runners(&daemon);
    let web = &all[4];
    assert_eq!(
        (&web["labels"], &web["env"]),
        (&json!(["b"]), &json!({ "B": "hunter3" }))
    );
    assert_eq!(
        (&web["run"], &web["registrations"]),
        (&json!("running"), &json!(1))
    );
    assert_eq!(
        (&all[0]["account"], &all[1]["pool"]),
        (&json!("new"), &json!("ios"))
    );
    let accounts = json(&succeeds(&daemon, &["account", "ls", "--json"]))["accounts"].take();
    let accounts = accounts.as_array().unwrap().iter();
    let accounts: Vec<_> = accounts
        .map(|a| (a["name"].clone(), a["path"].clone()))
        .collect();
    let expected = [
        ("ci", json!("/bin")),
        ("me", Value::Null),
        ("new", json!("/usr/bin")),
    ];
    assert_eq!(accounts, expected.map(|(name, path)| (json!(name), path)));
    assert_eq!(
        on_github(&daemon, &app()).await,
        ["api", "ios-1", "ios-2", "web"]
    );
    assert_eq!(
        on_github(&daemon, &Target::parse(ORG).unwrap()).await,
        ["mini"]
    );

    assert_as_the_file_says(&daemon, &text, &[]);
    assert_as_the_file_says(&daemon, &text, &["--prune"]);
}

#[tokio::test]
async fn cfg_30_cli_20_cli_21_it_asks_before_something_is_removed_or_replaced() {
    let daemon = SimulatedDaemon::start_with_account();
    // Nothing is lost by this.
    let made = file(&(runner("web", "run = \"stopped\"") + &runner("api", "run = \"stopped\"")));
    assert_eq!(run(&daemon, &made, &["apply"]).code, 0);
    let web = &made[..made.find("[[runners]]\nname = \"api\"").unwrap()];
    let moved = web.replace("repo = \"pretend-person/app\"", "org = \"pretend-org\"");

    let dry = run(&daemon, &moved, &["apply", "--prune", "--dry-run"]);
    assert_eq!(dry.code, 0, "{dry}");
    let nobody = run(&daemon, &moved, &["apply", "--prune"]);
    assert_eq!(nobody.code, 7, "{nobody}");
    let dir = directory(&moved);
    let asked = |answer: &str| {
        let command = daemon.command(&["apply", "--prune"]).in_dir(dir.path());
        command.typed(answer).run()
    };
    let no = asked("n\n");
    assert_eq!(no.code, 7, "{no}");
    assert_snapshot!("asks", format!("{dry}\n{nobody}\n{no}"));
    assert_eq!(on_github(&daemon, &app()).await, ["api", "web"]);

    let yes = asked("y\n");
    assert_eq!(yes.code, 0, "{yes}");
    assert_eq!(names(&daemon), ["web"]);
    assert_eq!(runners(&daemon)[0]["target"], ORG);
    assert_eq!(on_github(&daemon, &app()).await, [""; 0]);
}

/// One of each that fails, and what does not depend on it goes on.
#[tokio::test]
async fn cfg_32_what_fails_does_not_stop_the_rest() {
    let daemon = SimulatedDaemon::start_with_account();
    daemon.set_user("boss", true, true).await;
    for name in ["labels", "kept"] {
        succeeds(&daemon, &["add", APP, "--name", name, "--stopped"]);
    }
    daemon.add_github_runner(APP, "taken").await;
    daemon.break_github(SET_LABELS, GithubFault::Fail).await;
    let text = [
        &file("[accounts.boss]\nkind = \"existing\"\nuser = \"boss\"\n"),
        // Its account cannot be one, because its user controls the daemon.
        &runner("bossy", "account = \"boss\"\nrun = \"stopped\""),
        // GitHub refuses the labels, and the variables are set all the same.
        &runner(
            "labels",
            "account = \"ci\"\nlabels = [\"x\"]\nenv.A = \"1\"\nrun = \"stopped\"",
        ),
        &runner("kept", "account = \"ci\"\nenv.A = \"1\"\nrun = \"stopped\""),
        &runner("taken", "account = \"ci\"\nrun = \"stopped\""),
        &runner("nowhere", "account = \"ci\"").replace(APP, "pretend-person/gone"),
        &runner("new", "account = \"ci\"\nrun = \"stopped\""),
    ]
    .map(ToString::to_string)
    .concat();
    let applied = apply(&daemon, &text);
    assert_eq!(applied.code, 5, "{applied}");
    assert_snapshot!("some_failed", end(&applied));
    let all = runners(&daemon);
    let known: Vec<_> = all
        .iter()
        .map(|r| (r["name"].as_str().unwrap(), &r["env"]))
        .collect();
    let (one, none) = (json!({ "A": "1" }), json!({}));
    assert_eq!(
        known,
        [
            ("kept", &one),
            ("labels", &one),
            ("new", &none),
            ("taken", &none)
        ]
    );

    let works = GithubFault::Unspecified;
    daemon.break_github(SET_LABELS, works).await;
    // The same as data. Whatever has to be repaired is among it now.
    let again = json(&run(&daemon, &text, &["apply", "--yes", "--json"]));
    let results = again["results"].as_array().unwrap();
    let result = |name: &str| results.iter().find(|one| one["name"] == name).expect(name);
    assert_eq!(result("labels")["succeeded"], true, "{again}");
    assert_eq!(result("taken")["succeeded"], false);
    assert!(
        result("taken")["errors"][0]["next"]
            .as_str()
            .unwrap()
            .contains("--replace")
    );
    assert_eq!(again["not_possible"][0]["name"], "nowhere");
}

/// A runner with an operation at work on it cannot be changed, whatever that is about, and no other runner
/// has to do with it (CLI-15 says otherwise for `label` with several names).
#[tokio::test]
async fn cfg_32_dmn_45_one_runner_that_is_busy_stops_no_other() {
    let daemon = SimulatedDaemon::start_with_account();
    let pool = |more: &str| file(&runner("web", &format!("count = 2\n{more}")));
    assert_eq!(apply(&daemon, &pool("")).code, 0);
    wait_until("idle", async || {
        state(&daemon, "web-1") == "idle" && state(&daemon, "web-2") == "idle"
    })
    .await;
    daemon.tell("web-1", Order::StartJob("build".into())).await;
    wait_until("busy", async || state(&daemon, "web-1") == "busy").await;
    // It waits for the job.
    succeeds(&daemon, &["stop", "web-1", "--no-wait"]);
    wait_until("draining", async || state(&daemon, "web-1") == "draining").await;
    let applied = apply(&daemon, &pool("labels = [\"gpu\"]\nenv.A = \"1\""));
    assert_eq!(applied.code, 5, "{applied}");
    let all = runners(&daemon);
    let has = [0, 1].map(|at| (&all[at]["labels"], &all[at]["env"]));
    let (none, nothing) = (json!([]), json!({}));
    let (gpu, one) = (json!(["gpu"]), json!({ "A": "1" }));
    assert_eq!(has, [(&none, &nothing), (&gpu, &one)]);
    // The other one goes on with what it was started with.
    assert!(
        applied.stdout.contains("run `fartlek restart web-2`"),
        "{applied}"
    );
}

/// A job is never cancelled by a file. The message says how the runner can be replaced.
#[tokio::test]
async fn cfg_32_run_65_a_runner_that_runs_a_job_is_not_replaced() {
    let daemon = SimulatedDaemon::start_with_account();
    let text = file(&(runner("web", "") + &runner("api", "run = \"stopped\"")));
    assert_eq!(apply(&daemon, &text).code, 0);
    wait_until("idle", async || state(&daemon, "web") == "idle").await;
    daemon.tell("web", Order::StartJob("build".into())).await;
    wait_until("busy", async || state(&daemon, "web") == "busy").await;
    let moved = text.replace("repo = \"pretend-person/app\"", "org = \"pretend-org\"");
    let applied = apply(&daemon, &moved);
    assert_eq!(applied.code, 5, "{applied}");
    assert!(applied.stderr.contains("`fartlek stop web`"), "{applied}");
    let all = runners(&daemon);
    assert_eq!([&all[0]["target"], &all[1]["target"]], [ORG, APP]);
    assert_eq!(all[1]["state"], "busy");
    assert_eq!(on_github(&daemon, &app()).await, ["web"]);
}

#[tokio::test]
async fn cfg_32_acc_11_what_the_file_cannot_say_is_named() {
    let daemon = SimulatedDaemon::start_with_account();
    daemon.set_user("root2", true, false).await;
    let text = file("[accounts.admin]\nkind = \"existing\"\nuser = \"root2\"\n");
    let applied = apply(&daemon, &text);
    assert_eq!(applied.code, 5, "{applied}");
    let command = "`fartlek account adopt admin --user root2 --allow-admin`";
    assert!(applied.stderr.contains(command), "{applied}");
    succeeds(
        &daemon,
        &[
            "account",
            "adopt",
            "admin",
            "--user",
            "root2",
            "--allow-admin",
        ],
    );
    assert_as_the_file_says(&daemon, &text, &[]);
}

/// The person goes away while the first runners are being registered.
#[tokio::test]
async fn cfg_34_cli_41_an_apply_that_is_interrupted_is_finished_by_the_next() {
    let daemon = SimulatedDaemon::start_with_account();
    let text = file(&runner("web", "count = 6\nrun = \"stopped\""));
    // Longer than it takes to see it. What has begun goes on, and ends well.
    daemon.slow_github(REGISTER, 2_000).await;
    let dir = directory(&text);
    let command = daemon.command(&["apply"]).in_dir(dir.path());
    let interrupted = command.interrupted_at("egister");
    assert_eq!(interrupted.code, 130, "{interrupted}");
    assert!(
        interrupted.stderr.contains("Run the command again"),
        "{interrupted}"
    );
    assert!(names(&daemon).len() < 6, "{interrupted}");
    daemon.slow_github(REGISTER, 0).await;
    wait_until("done with the first", async || {
        runners(&daemon)
            .iter()
            .all(|runner| runner["state"] == "stopped")
    })
    .await;

    let finished = apply(&daemon, &text);
    assert_eq!(finished.code, 0, "{finished}");
    assert_eq!(names(&daemon).len(), 6);
    assert_eq!(on_github(&daemon, &app()).await.len(), 6);
    assert_as_the_file_says(&daemon, &text, &[]);
}

/// The daemon dies while it registers a runner, which has to be repaired then.
#[tokio::test]
async fn cfg_34_run_27_an_apply_whose_daemon_died_is_finished_by_the_next() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = SimulatedDaemon::start_in(dir.path());
    daemon.adopt_ci();
    daemon.slow_github(REGISTER, 60_000).await;
    let text = file(&(runner("web", "run = \"stopped\"") + &runner("api", "run = \"stopped\"")));
    let place = directory(&text);
    let applying = daemon.command(&["apply"]).in_dir(place.path()).start();
    wait_until("both", async || names(&daemon).len() == 2).await;
    until_registering(&daemon, "web").await;
    until_registering(&daemon, "api").await;
    daemon.kill();
    let failed = applying.finish();
    assert_eq!(failed.code, 5, "{failed}");

    let daemon = SimulatedDaemon::start_in(dir.path());
    wait_until("failed", async || {
        runners(&daemon)
            .iter()
            .all(|runner| runner["state"] == "failed")
    })
    .await;
    // The daemon says whether something still holds one of them.
    wait_until("left alone", async || {
        let repair = ["repair", "web", "api", "--dry-run"];
        daemon.run(&repair).code == 0
    })
    .await;
    let plan = run(&daemon, &text, &["plan"]);
    assert!(
        plan.stdout.contains("runner web: repair it, because"),
        "{plan}"
    );
    // Repairing deletes what is in a runner's directory (CLI-20).
    assert_eq!(run(&daemon, &text, &["apply"]).code, 7);
    let finished = apply(&daemon, &text);
    assert_eq!(finished.code, 0, "{finished}");
    assert_as_the_file_says(&daemon, &text, &[]);
    assert_eq!(on_github(&daemon, &app()).await, ["api", "web"]);
}

/// No token waits while another runner is worked on: a runner is begun only when it can be worked on, and
/// its token is asked for then.
#[tokio::test]
async fn cfg_35_gh_23_a_token_is_got_just_before_it_is_used() {
    let daemon = SimulatedDaemon::start_with_account();
    let text = file(&runner("web", "count = 6\nrun = \"stopped\""));
    let applied = run(&daemon, &text, &["apply", "--verbose"]);
    assert_eq!(applied.code, 0, "{applied}");
    let log = daemon.log();
    let at = |event: &str, operation: u32| {
        let is_it =
            |line: &str| line.contains(event) && line.contains(&format!(" operation={operation} "));
        log.lines().position(is_it).expect(&log)
    };
    // `create` asks for the token and then begins, for one runner after the other.
    assert!(at("An operation finished.", 1) < at("An operation started.", 5));
    assert!(at("An operation finished.", 2) < at("An operation started.", 6));
}

/// A file for a machine with nothing on it, whose runners' files go into this directory.
fn on_storage(root: &str) -> String {
    let account = "[accounts.builds]\nkind = \"managed\"\n";
    let web = runner("web", "count = 2\nrun = \"stopped\"");
    format!("version = 1\n[storage]\nroot = {root:?}\n{account}{web}")
}

#[tokio::test]
async fn cfg_22_cfg_30_cfg_31_cfg_33_the_storage_root_is_chosen_first_and_only_once() {
    let daemon = SimulatedDaemon::start();
    daemon.set_volume(volume(&daemon)).await;
    let path = mkdir(&daemon, "Data/fartlek");
    let text = on_storage(&path);
    // It asks, although nothing is removed (CLI-20, CLI-21).
    let nobody = run(&daemon, &text, &["apply"]);
    assert_eq!(nobody.code, 7, "{nobody}");
    let dir = directory(&text);
    let command = daemon.command(&["apply"]).in_dir(dir.path());
    let no = command.typed("n\n").run();
    assert_eq!(no.code, 7, "{no}");
    assert_eq!(fs::read_dir(&path).unwrap().count(), 0);

    let applied = apply(&daemon, &text);
    assert_eq!(applied.code, 0, "{applied}");
    let place = daemon.dir().to_string_lossy().into_owned();
    let story = format!("{no}\n{}", end(&applied)).replace(&place, "[DIR]");
    assert_snapshot!("storage_chosen", story);
    // The account and the runners came after it, or they would be in the other one.
    for made in ["homes/builds", "runners/web-1", "runners/web-2"] {
        assert!(fs::exists(format!("{path}/{made}")).unwrap(), "{made}");
        assert!(!daemon.dir().join("state/data").join(made).exists());
    }
    assert_as_the_file_says(&daemon, &text, &[]);
    // From now on it cannot be another one (STO-14).
    let other = on_storage(&mkdir(&daemon, "Data/other"));
    let refused = apply(&daemon, &other);
    assert_eq!((refused.code, &*refused.stdout), (1, ""), "{refused}");
    assert!(
        refused.stderr.contains("only while there is no runner"),
        "{refused}"
    );
}

#[tokio::test]
async fn cfg_22_cfg_32_without_the_storage_root_nothing_is_begun() {
    let daemon = SimulatedDaemon::start();
    daemon.set_volume(volume(&daemon)).await;
    // Known before anything is asked: there is no plan.
    let gone = daemon.dir().join("Volumes/Data/gone");
    let refused = apply(&daemon, &on_storage(gone.to_str().unwrap()));
    assert_eq!((refused.code, &*refused.stdout), (1, ""), "{refused}");
    assert!(
        refused.stderr.contains("because there is nothing at"),
        "{refused}"
    );

    // It was all right when the person was asked, and is not once they answer.
    let path = mkdir(&daemon, "Data/fartlek");
    let dir = directory(&on_storage(&path));
    let command = daemon.command(&["apply"]).in_dir(dir.path());
    let asking = command.stdin_on_terminal().start();
    asking.wait_for_note("Go ahead?");
    fs::write(format!("{path}/something"), "").unwrap();
    asking.type_in("y\n");
    let failed = asking.finish();
    assert_eq!(failed.code, 5, "{failed}");
    let place = daemon.dir().to_string_lossy().into_owned();
    assert_snapshot!("storage_not_chosen", end(&failed).replace(&place, "[DIR]"));

    assert_eq!(names(&daemon), [""; 0]);
    let accounts = json(&succeeds(&daemon, &["account", "ls", "--json"]));
    assert_eq!(accounts["accounts"], json!([]));
    assert_eq!(on_github(&daemon, &app()).await, [""; 0]);
}
