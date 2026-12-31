//! Several runners at once (CFG-3, CLI-30, RUN-92), on a simulated daemon in a process of its own.

use std::collections::BTreeSet;

use fartlek_api::daemon::v1::Reason;
use fartlek_api::simulation::v1::tell_pretend_runner_request::Order;
use fartlek_api::simulation::v1::{GithubFault, RefuseToStop};
use insta::assert_snapshot;
use serde_json::{Value, json};

use crate::adding::{app, create, error, request};
use crate::harness::{Shown, SimulatedDaemon};
use crate::running::wait_until;

const APP: &str = "pretend-person/app";
const TOKEN: &str = "POST /repos/{owner}/{repo}/actions/runners/registration-token";

fn json(shown: &Shown) -> Value {
    serde_json::from_str(&shown.stdout).unwrap_or_else(|error| panic!("{error}: {shown}"))
}

/// Adds the runners `web-1` to `web-<count>`, which are stopped.
fn add_pool(daemon: &SimulatedDaemon, count: &str) {
    let add = ["add", APP, "--name", "web", "--stopped", "--count", count];
    let shown = daemon.run(&add);
    assert_eq!(shown.code, 0, "{shown}");
}

/// The names of the runners there are.
fn names(daemon: &SimulatedDaemon) -> Vec<String> {
    let runners = json(&daemon.run(&["ls", "--json"]))["runners"].take();
    let names = runners.as_array().expect("a list").iter();
    let names = names.map(|runner| runner["name"].as_str().expect("text").to_owned());
    names.collect()
}

/// The names that GitHub has, sorted. GitHub lists them as they registered, and runners that are added
/// together do that in any order.
async fn on_github(daemon: &SimulatedDaemon) -> Vec<String> {
    let known = daemon.github().runners(&app()).await.expect("the runners");
    let mut names: Vec<_> = known.into_iter().map(|runner| runner.name).collect();
    names.sort();
    names
}

#[tokio::test]
async fn cfg_3_run_12_run_26_a_count_adds_runners_that_are_alike_but_for_their_names() {
    let daemon = SimulatedDaemon::start_with_account();
    let add = [
        "add",
        APP,
        "--name",
        "web",
        "--count",
        "3",
        "--labels",
        "xcode",
        "--stopped",
    ];
    let would = daemon.run(&[&add[..], &["--dry-run"]].concat());
    assert_eq!(names(&daemon), [""; 0]);
    let added = daemon.run(&add);
    assert_snapshot!("added", format!("{would}\n{}", added.without_starts()));
    assert_eq!(on_github(&daemon).await, ["web-1", "web-2", "web-3"]);

    let shown = json(&daemon.run(&["status", "web-1", "web-2", "web-3", "--json"]));
    let runners = shown["runners"].as_array().unwrap();
    let marks: BTreeSet<_> = runners.iter().map(|r| r["mark"].to_string()).collect();
    assert_eq!(marks.len(), 3, "each has its own");
    for runner in runners {
        let settings = (&runner["pool"], &runner["labels"], &runner["registrations"]);
        assert_eq!(settings, (&json!("web"), &json!(["xcode"]), &json!(1)));
    }
    // All of them came from one download.
    let log = daemon.log();
    assert_eq!(log.matches("Downloading GitHub's runner.").count(), 1);
}

/// More than work at the same time, so the last tokens are asked for once others are done.
#[tokio::test]
async fn gh_23_run_92_a_pool_larger_than_4_is_added_with_a_token_for_each() {
    let daemon = SimulatedDaemon::start_with_account();
    let add = ["add", APP, "--stopped", "--count", "6", "--json"];
    let added = daemon.run(&add);
    assert_eq!(added.code, 0, "{added}");
    let added = json(&added);
    let operations = added["operations"].as_array().unwrap();
    assert_eq!(operations.len(), 6);
    assert!(operations.iter().all(|one| one["state"] == "succeeded"));
    let expected: Vec<_> = (1..=6).map(|number| format!("app-{number}")).collect();
    assert_eq!(names(&daemon), expected);
    // The fifth is asked for, with its token, only once the first is done.
    let log = daemon.log();
    let at = |event: &str, operation: u32| {
        let mut lines = log.lines();
        let is_it =
            |line: &str| line.contains(event) && line.contains(&format!(" operation={operation} "));
        lines.position(is_it).expect(&log)
    };
    assert!(at("An operation finished.", 1) < at("An operation started.", 5));

    // Nobody waits for these, so they all start.
    let add = ["add", APP, "--stopped", "--count", "5", "--no-wait"];
    let started = daemon.run(&add);
    assert_eq!(started.stdout.lines().count(), 5, "{started}");
    for id in started.stdout.lines() {
        assert_eq!(daemon.run(&["follow", id]).code, 0);
    }
    // The names from `app-2` on are runners' by now.
    assert!(names(&daemon).contains(&"app-7-5".to_owned()));
}

/// GitHub has one of the names already, for another machine's runner.
#[tokio::test]
async fn run_92_cli_15_one_that_cannot_be_added_does_not_stop_the_others() {
    let daemon = SimulatedDaemon::start_with_account();
    daemon.add_github_runner(APP, "web-2").await;
    let add = ["add", APP, "--name", "web", "--count", "3", "--stopped"];
    let added = daemon.run(&add);
    assert_eq!(added.code, 5, "{added}");
    // Not the steps, because it depends on the machine which of them had ended when they were looked at.
    let errors = added.stderr.find("error:").expect("what went wrong");
    assert_snapshot!(
        "some_failed",
        format!("{}\n{}", added.stdout, &added.stderr[errors..])
    );
    let states = json(&daemon.run(&["ls", "--json"]))["runners"].take();
    let states: Vec<_> = states.as_array().unwrap().iter().collect();
    let states: Vec<_> = states.iter().map(|runner| &runner["state"]).collect();
    assert_eq!(states, ["stopped", "failed", "stopped"]);
    // A name that Fartlek chooses is one of which nothing is taken there either.
    daemon.add_github_runner(APP, "app-2").await;
    assert_eq!(
        daemon.run(&["add", APP, "--stopped", "--count", "2"]).code,
        0
    );
    assert!(names(&daemon).contains(&"app-3-1".to_owned()));

    daemon.break_github(TOKEN, GithubFault::Fail).await;
    let before = names(&daemon);
    let all = daemon.run(&["add", APP, "--name", "x", "--count", "2"]);
    assert_eq!(all.code, 1, "{all}");
    assert_eq!(names(&daemon), before);
}

/// A name never stands for a runner and for a pool.
#[tokio::test]
async fn cfg_3_cli_30_a_name_that_is_taken_is_refused_before_anything_happens() {
    let daemon = SimulatedDaemon::start_with_account();
    add_pool(&daemon, "2");
    let shown = daemon.run(&["add", APP, "--name", "api", "--stopped"]);
    assert_eq!(shown.code, 0, "{shown}");
    let before = names(&daemon);
    let mut story = String::new();
    for args in [
        &["--name", "web"][..],
        &["--name", "api", "--count", "2"],
        &["--name", "web", "--count", "3"],
        &["--name", "web", "--count", "0"],
    ] {
        let shown = daemon.run(&[&["add", APP][..], args].concat());
        assert_eq!(shown.code, 2, "{shown}");
        story += &format!("{shown}\n");
    }
    assert_snapshot!("taken", story);

    // The daemon does not rely on the client for it.
    for (name, pool, field) in [
        ("web", "", "name"),
        ("api-1", "api", "pool"),
        ("other", "web", "pool"),
        ("web-0", "web", "pool"),
    ] {
        let mut request = request(&daemon, name).await;
        request.identity.as_mut().unwrap().pool = pool.to_owned();
        let refused = error(&create(&daemon, request).await.unwrap_err());
        assert_eq!(
            (refused.reason(), &*refused.field),
            (Reason::InvalidField, field)
        );
    }
    assert_eq!(names(&daemon), before);
    // One more of a pool that is there is what a file with a larger count asks for.
    let mut more = request(&daemon, "web-3").await;
    more.identity.as_mut().unwrap().pool = "web".to_owned();
    create(&daemon, more).await.unwrap();
}

fn states(daemon: &SimulatedDaemon) -> Vec<String> {
    let runners = json(&daemon.run(&["ls", "--json"]))["runners"].take();
    let runners = runners.as_array().expect("a list").iter();
    let named = |runner: &Value| format!("{} {}", runner["name"], runner["run"]).replace('"', "");
    runners.map(named).collect()
}

/// Every command that takes the name of a runner takes that of a pool, and `--all`.
#[tokio::test]
async fn cli_30_a_pool_s_name_and_all_stand_for_runners_wherever_a_name_does() {
    let daemon = SimulatedDaemon::start_with_account();
    add_pool(&daemon, "3");
    assert_eq!(
        daemon.run(&["add", APP, "--name", "api", "--stopped"]).code,
        0
    );
    let does = |args: &[&str]| {
        let shown = daemon.run(args);
        assert_eq!(shown.code, 0, "{shown}");
        shown
    };
    let run = |web: &str, api: &str| {
        let web = (1..=3).map(|number| format!("web-{number} {web}"));
        [format!("api {api}")]
            .into_iter()
            .chain(web)
            .collect::<Vec<_>>()
    };
    does(&["start", "web"]);
    assert_eq!(states(&daemon), run("running", "stopped"));
    does(&["restart", "web", "--now"]);
    // One that is named twice is one runner.
    let stopped = json(&does(&["stop", "web-2", "web", "--now", "--json"]));
    let stopped = stopped["operations"].as_array().unwrap().iter();
    let stopped: Vec<_> = stopped.map(|one| one["what"].as_str().unwrap()).collect();
    let expected = ["web-2", "web-1", "web-3"].map(|name| format!("stop the runner {name}"));
    assert_eq!(stopped, expected);
    assert_eq!(states(&daemon), run("stopped", "stopped"));
    does(&["start", "--all"]);
    assert_eq!(states(&daemon), run("running", "running"));
    does(&["restart", "--all", "--now"]);
    does(&["stop", "--all", "--now"]);
    assert_eq!(states(&daemon), run("stopped", "stopped"));

    let shown = |args: &[&str]| {
        let runners = json(&does(args))["runners"].take();
        let names = runners.as_array().unwrap().iter();
        names
            .map(|one| one["name"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        shown(&["status", "web", "--json"]),
        ["web-1", "web-2", "web-3"]
    );
    assert_eq!(shown(&["status", "--all", "--json"]), names(&daemon));
    does(&["jobs", "web"]);
    does(&["jobs", "--all"]);

    let removed = does(&["rm", "web", "--yes"]);
    assert!(removed.stdout.contains("\n3 removed.\n"), "{removed}");
    assert_eq!(names(&daemon), ["api"]);
    assert_eq!(on_github(&daemon).await, ["api"]);
    // The pool went with its last runner, and its name is free.
    assert_eq!(daemon.run(&["status", "web"]).code, 6);
    does(&["add", APP, "--name", "web", "--stopped"]);
}

/// The same for the two that change a runner's settings.
#[tokio::test]
async fn cli_30_run_3_label_and_env_take_a_pool_s_name_and_all() {
    let daemon = SimulatedDaemon::start_with_account();
    add_pool(&daemon, "2");
    let api = daemon.run(&["add", APP, "--name", "api", "--stopped"]);
    assert_eq!(api.code, 0, "{api}");
    // What each runner has, in the order `api`, `web-1`, `web-2`.
    let have = |field: &str| {
        let shown = json(&daemon.run(&["status", "--all", "--json"]))["runners"].take();
        let runners = shown.as_array().expect("a list").iter();
        runners.map(|r| r[field].clone()).collect::<Vec<_>>()
    };
    let does = |args: &[&str]| {
        let shown = daemon.run(args);
        assert_eq!(shown.code, 0, "{shown}");
        format!("{shown}\n")
    };
    let mut story = does(&["label", "web", "--labels", "gpu", "--dry-run"]);
    assert_eq!(have("labels"), [json!([]), json!([]), json!([])]);
    // One that is named twice is one runner.
    story += &does(&["label", "web-2", "web", "--labels", "gpu"]);
    assert_eq!(have("labels"), [json!([]), json!(["gpu"]), json!(["gpu"])]);
    let known = daemon.github().runners(&app()).await.expect("the runners");
    for runner in known {
        let has = runner.labels.iter().any(|label| label.name == "gpu");
        assert_eq!(has, runner.name != "api", "{}", runner.name);
    }
    does(&["label", "--all", "--labels", "m4"]);
    assert_eq!(have("labels"), vec![json!(["m4"]); 3]);

    story += &does(&["env", "web", "A=1", "--dry-run"]);
    assert_eq!(have("env"), vec![json!({}); 3]);
    story += &does(&["env", "web", "A=1"]);
    let one = json!({ "A": "1" });
    assert_eq!(have("env"), [json!({}), one.clone(), one]);
    does(&["env", "--all", "B=2", "--unset", "A"]);
    assert_eq!(have("env"), vec![json!({ "B": "2" }); 3]);
    story += &does(&["env", "--all"]);
    for args in [
        &["env", "--all", "web", "C=3"][..],
        &["env", "C=3"],
        &["env"],
        &["label", "--all", "web", "--clear"],
        &["label", "--clear"],
    ] {
        let shown = daemon.run(args);
        assert_eq!(shown.code, 2, "{shown}");
        story += &format!("{shown}\n");
    }
    assert_eq!(daemon.run(&["env", "wbe", "C=3"]).code, 6);
    assert_eq!(have("env"), vec![json!({ "B": "2" }); 3]);
    assert_snapshot!("label_and_env", story);
}

/// Something is being done to one runner of the pool. `label` looks at every runner first, so it does
/// nothing to any. `env` changes the others.
#[tokio::test]
async fn cli_30_cli_15_label_and_env_of_a_pool_with_a_busy_runner() {
    let daemon = SimulatedDaemon::start_with_account();
    let add = ["add", APP, "--name", "web", "--count", "2"];
    assert_eq!(daemon.run(&add).code, 0);
    let state = || json(&daemon.run(&["status", "web-1", "--json"]))["runners"][0]["state"].take();
    wait_until("idle", async || state() == "idle").await;
    daemon.tell("web-1", Order::StartJob("build".into())).await;
    wait_until("busy", async || state() == "busy").await;
    // It waits for the job, and nothing else can change the runner meanwhile (DMN-45).
    assert_eq!(daemon.run(&["stop", "web-1", "--no-wait"]).code, 0);
    let label = daemon.run(&["label", "web", "--labels", "gpu"]);
    assert_eq!(label.code, 1, "{label}");
    let env = daemon.run(&["env", "web", "A=1"]);
    assert_eq!(env.code, 5, "{env}");
    let shown = json(&daemon.run(&["status", "web", "--json"]))["runners"].take();
    let has = [0, 1].map(|at| (&shown[at]["labels"], &shown[at]["env"]));
    let (none, nothing, one) = (json!([]), json!({}), json!({ "A": "1" }));
    assert_eq!(has, [(&none, &nothing), (&none, &one)]);
}

/// What CLI-55 begins with: everything goes, here and on GitHub.
#[tokio::test]
async fn cli_30_cli_55_rm_all_removes_every_runner_and_can_be_run_again() {
    let daemon = SimulatedDaemon::start_with_account();
    add_pool(&daemon, "5");
    let all = ["rm", "--all", "--yes"];
    assert_eq!(daemon.run(&["rm", "--all"]).code, 7, "it asks");
    let removed = daemon.run(&all);
    assert_eq!(removed.code, 0, "{removed}");
    assert_eq!(names(&daemon), [""; 0]);
    assert_eq!(on_github(&daemon).await, [""; 0]);
    let mut story = String::new();
    for args in [
        &all[..],
        &["rm", "--all", "--dry-run"],
        &["rm", "--all", "--yes", "--json"],
        &["stop", "--all"],
        &["start", "--all"],
        &["restart", "--all"],
        &["repair", "--all"],
        &["status", "--all"],
        &["logs", "--all"],
        &["logs", "--all", "--json"],
        &["label", "--all", "--clear"],
        &["label", "--all", "--clear", "--dry-run"],
        &["env", "--all"],
        &["env", "--all", "A=1"],
        &["env", "--all", "A=1", "--json"],
    ] {
        let shown = daemon.run(args);
        assert_eq!(shown.code, 0, "{shown}");
        story += &format!("{shown}\n");
    }
    for args in [&["rm"][..], &["rm", "--all", "web"], &["stop", "wbe"]] {
        let shown = daemon.run(args);
        assert_ne!(shown.code, 0, "{shown}");
        story += &format!("{shown}\n");
    }
    assert_snapshot!("nobody", story);
}

/// Of the runners that were named together, only the ones that have to be are repaired.
#[tokio::test]
async fn cli_30_run_42_repair_leaves_alone_what_nothing_is_wrong_with() {
    let daemon = SimulatedDaemon::start_with_account();
    add_pool(&daemon, "3");
    let nothing = daemon.run(&["repair", "web", "--yes"]);
    assert_eq!(nothing.code, 0, "{nothing}");
    assert!(nothing.stdout.contains("None of these"), "{nothing}");
    assert_eq!(daemon.run(&["repair", "web-1", "--yes"]).code, 1);
    assert_eq!(daemon.run(&["start", "web"]).code, 0);
    let lose = Order::LoseRegistration(Default::default());
    daemon.tell("web-2", lose).await;
    let state = || json(&daemon.run(&["status", "web-2", "--json"]))["runners"][0]["state"].take();
    wait_until("failed", async || state() == "failed").await;
    for name in ["web", "--all"] {
        let would = daemon.run(&["repair", name, "--dry-run", "--json"]);
        let changes = json(&would)["changes"].take();
        assert_eq!(changes.as_array().unwrap().len(), 1, "{would}");
        assert_eq!(changes[0]["what"], "repair the runner `web-2`");
    }
    let repaired = daemon.run(&["repair", "web", "--yes", "--verbose"]);
    assert_eq!(repaired.code, 0, "{repaired}");
    let left = "Leaving `web-1`, because nothing is wrong with it.";
    assert!(repaired.stderr.contains(left), "{repaired}");
    assert_ne!(state(), "failed");
}

#[tokio::test]
async fn cli_30_run_72_the_logs_of_several_runners_say_whose_each_line_is() {
    let daemon = SimulatedDaemon::start_with_account();
    let add = ["add", APP, "--name", "web", "--count", "2"];
    assert_eq!(daemon.run(&add).code, 0);
    let has = |name: &str, text: &str| daemon.runner_log(name).contains(text);
    for name in ["web-1", "web-2"] {
        wait_until("listening", async || has(name, "Listening for Jobs")).await;
        let text = format!("only {name}\n");
        daemon
            .tell(name, Order::Print(text.clone().into_bytes()))
            .await;
        wait_until("printed", async || has(name, &text)).await;
    }
    let last = |lines: &str| {
        let shown = daemon.run(&["logs", "web", "--lines", lines]);
        assert_eq!(shown.code, 0, "{shown}");
        shown.stdout
    };
    assert_eq!(last("1"), "web-1 | only web-1\nweb-2 | only web-2\n");
    let logs = json(&daemon.run(&["logs", "--all", "--lines", "1", "--json"]))["logs"].take();
    let texts = [0, 1].map(|at| (&logs[at]["runner"], &logs[at]["lines"][0]["text"]));
    let (one, two) = (json!("only web-1"), json!("only web-2"));
    assert_eq!(texts, [(&json!("web-1"), &one), (&json!("web-2"), &two)]);

    // Followed, a line is held back until it is whole, whatever the other one prints.
    let following = daemon.command(&["logs", "web", "--follow", "--lines", "0"]);
    let following = following.start();
    // Until it follows both, it misses what they print.
    wait_until("following", async || {
        for name in ["web-1", "web-2"] {
            daemon.tell(name, Order::Print(b"hello\n".to_vec())).await;
        }
        let so_far = following.stdout_so_far();
        ["web-1 | hello", "web-2 | hello"]
            .iter()
            .all(|line| so_far.contains(line))
    })
    .await;
    daemon.tell("web-1", Order::Print(b"half a".to_vec())).await;
    wait_until("half", async || has("web-1", "half a")).await;
    daemon
        .tell("web-2", Order::Print(b"whole\n".to_vec()))
        .await;
    following.wait_for("web-2 | whole\n");
    daemon
        .tell("web-1", Order::Print(b" line\n".to_vec()))
        .await;
    following.wait_for("web-1 | half a line\n");
    // It ends with the last of them.
    assert_eq!(daemon.run(&["rm", "web", "--now", "--yes"]).code, 0);
    let ended = following.finish();
    assert_eq!(ended.code, 0, "{ended}");
}

/// Of two runners the second one is done first, because the first one does not stop until the test says
/// so. What a person reads is in the order of their names all the same. Adding and repairing several are
/// followed and printed by the same code.
#[tokio::test]
async fn run_92_cli_40_what_is_printed_does_not_depend_on_which_runner_is_done_first() {
    let daemon = SimulatedDaemon::start_with_account();
    let add = ["add", APP, "--name", "web", "--count", "2"];
    assert_eq!(daemon.run(&add).code, 0);
    let registrations = |name: &str| {
        let shown = json(&daemon.run(&["status", name, "--json"]));
        let web = &shown["runners"][0];
        (web["state"] == "idle", web["registrations"].as_u64())
    };
    // Both have to be repaired then (RUN-49).
    daemon.remove_user("ci").await;
    daemon.set_user("ci", false, false).await;
    for name in ["web-1", "web-2"] {
        wait_until("idle", async || registrations(name).0).await;
    }
    let refuse = Order::RefuseToStop(RefuseToStop {});
    daemon.tell("web-1", refuse).await;
    let repair = daemon.command(&["repair", "web-1", "web-2", "--yes"]);
    let repairing = repair.start();
    wait_until("repaired", async || {
        registrations("web-2") == (true, Some(2))
    })
    .await;
    assert_eq!(registrations("web-1").1, Some(1), "it has not even begun");
    daemon.tell("web-1", Order::End(0)).await;
    let repaired = repairing.finish();
    assert_eq!(repaired.code, 0, "{repaired}");
    let rows = |text: &str, start: &str| -> Vec<String> {
        let lines = text.lines().filter(|line| line.starts_with(start));
        let name = |line: &str| line.rsplit(' ').next().expect("a name").to_owned();
        lines.map(name).collect()
    };
    assert_eq!(rows(&repaired.stdout, "3 "), ["web-1"]);
    assert_eq!(rows(&repaired.stdout, "4 "), ["web-2"]);
    assert_eq!(rows(&repaired.stderr, "Operation "), ["web-1", "web-2"]);
    let (one, two) = (repaired.stdout.find("web-1"), repaired.stdout.find("web-2"));
    assert!(one < two, "{repaired}");
}

/// GitHub has the name of one runner of the pool, so that one failed when it was added.
#[tokio::test]
async fn cli_30_cli_15_stopping_all_leaves_alone_what_has_failed() {
    let daemon = SimulatedDaemon::start_with_account();
    daemon.add_github_runner(APP, "web-2").await;
    let add = ["add", APP, "--name", "web", "--count", "3"];
    assert_eq!(daemon.run(&add).code, 5);
    assert_eq!(daemon.run(&["add", APP, "--name", "api"]).code, 0);
    // In the order `api`, `web-1`, `web-2`, `web-3`.
    let states = || {
        let shown = json(&daemon.run(&["ls", "--json"]))["runners"].take();
        let runners = shown.as_array().expect("a list").iter();
        let state = |one: &Value| one["state"].as_str().expect("a state").to_owned();
        runners.map(state).collect::<Vec<_>>()
    };
    let run = ["idle", "idle", "failed", "idle"];
    let is = async |expected: [&str; 4]| {
        wait_until(&expected.join(", "), async || states() == expected).await;
    };
    let mut story = String::new();
    let mut does = |args: &[&str], code: i32| {
        let shown = daemon.run(args).without_starts();
        assert_eq!(shown.code, code, "{shown}");
        story += &format!("{shown}\n");
        shown
    };

    is(run).await;
    let would = does(&["stop", "--all", "--dry-run"], 0);
    assert!(!would.stdout.contains("web-2"), "{would}");
    let web = does(&["stop", "web"], 0);
    assert!(web.stdout.contains("\n2 stopped.\n"), "{web}");
    is(["idle", "stopped", "failed", "stopped"]).await;
    let all = daemon.run(&["stop", "--all", "--verbose"]);
    assert_eq!(all.code, 0, "{all}");
    let left = "Leaving `web-2` alone, because it has failed";
    assert!(all.stderr.contains(left), "{all}");
    is(["stopped", "stopped", "failed", "stopped"]).await;

    // Whoever names it hears that it cannot be stopped, also next to its pool.
    does(&["stop", "web-2"], 1);
    assert_eq!(daemon.run(&["stop", "web-2", "web"]).code, 5);
    // The others start, and are what the command was meant for as much as this one.
    assert_eq!(daemon.run(&["start", "--all"]).code, 5);
    is(run).await;

    let rm = ["rm", "api", "web-1", "web-3", "--now", "--yes"];
    assert_eq!(daemon.run(&rm).code, 0);
    does(&["stop", "--all"], 0);
    does(&["stop", "--all", "--dry-run"], 0);
    assert_snapshot!("stop_failed", story);
}

/// Four runners are held in the middle of being added, which takes all places.
#[tokio::test]
async fn run_92_stopping_at_once_does_not_wait_for_installations() {
    const REGISTER: &str = "POST /actions/runner-registration";
    let daemon = SimulatedDaemon::start_with_account();
    for name in ["web", "api"] {
        assert_eq!(daemon.run(&["add", APP, "--name", name]).code, 0);
    }
    let state = |name: &str| {
        let shown = json(&daemon.run(&["status", name, "--json"]));
        shown["runners"][0]["state"].as_str().unwrap().to_owned()
    };
    let is = async |name: &str, expected: &str| {
        wait_until(expected, async || state(name) == expected).await;
    };
    is("web", "idle").await;
    is("api", "idle").await;
    daemon.break_github(REGISTER, GithubFault::Hold).await;
    let add = ["add", APP, "--name", "new", "--count", "4", "--stopped"];
    let adding = daemon.run(&[&add[..], &["--no-wait"]].concat());
    assert_eq!(adding.code, 0, "{adding}");
    for number in 1..=4 {
        is(&format!("new-{number}"), "registering").await;
    }

    let polite = daemon.run(&["stop", "api", "--no-wait"]);
    assert_eq!(polite.code, 0, "{polite}");
    // With `--no-wait`, so that this test ends if it does wait.
    let now = daemon.run(&["stop", "web", "--now", "--no-wait"]);
    assert_eq!(now.code, 0, "{now}");
    is("web", "stopped").await;
    assert_ne!(state("api"), "stopped");

    daemon
        .break_github(REGISTER, GithubFault::Unspecified)
        .await;
    let operations = adding.stdout.lines().chain(polite.stdout.lines());
    for id in operations {
        let followed = daemon.run(&["follow", id]);
        assert_eq!(followed.code, 0, "{followed}");
    }
    assert_eq!(state("api"), "stopped");
}
