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
