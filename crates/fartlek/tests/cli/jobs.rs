//! `fartlek jobs`, on the history of a new pretend machine and on what real processes print.

use std::str::FromStr;
use std::time::SystemTime;

use fartlek_api::simulation::v1::tell_pretend_runner_request::Order;
use insta::assert_snapshot;
use prost_types::Timestamp;
use rustix::process::Signal;
use serde_json::{Value, json};

use crate::harness::{Shown, SimulatedDaemon};
use crate::running::{add_web, wait_until};

fn jobs(shown: &Shown) -> Vec<Value> {
    assert_eq!(shown.code, 0, "{shown}");
    let shown: Value = serde_json::from_str(&shown.stdout).expect("one JSON document");
    shown["jobs"].as_array().expect("jobs").clone()
}

#[test]
fn run_80_run_83_jobs_lists_the_history_newest_first() {
    let daemon = SimulatedDaemon::start_with_runners();
    assert_snapshot!("jobs", daemon.run(&["jobs"]));
    assert_snapshot!("jobs_of_one", daemon.run(&["jobs", "web"]));
    let several = daemon.run(&["jobs", "web", "ios-app-2", "--json"]);
    assert_eq!(jobs(&several).len(), 4);
}

#[test]
fn run_80_since_and_result_choose_which() {
    let daemon = SimulatedDaemon::start_with_runners();
    let names = |args: &[&str]| -> Vec<_> {
        let shown = daemon.run(&[&["jobs", "--json"], args].concat());
        let jobs = jobs(&shown).into_iter();
        jobs.map(|job| (job["runner"].clone(), job["result"].clone()))
            .collect()
    };
    // The one that runs has no result.
    let recent = [
        (json!("ios-app-1"), json!(null)),
        (json!("ios-app-2"), json!("succeeded")),
    ];
    assert_eq!(names(&["--since", "1h"]), recent);
    let bad = [
        (json!("ios-app-1"), json!("failed")),
        (json!("web"), json!("canceled")),
    ];
    assert_eq!(names(&["--result", "failed", "--result", "cancelled"]), bad);
    assert_eq!(names(&["--result", "failed", "--since", "1h"]), []);
    assert_snapshot!("none_like_that", daemon.run(&["jobs", "--since", "1m"]));
    assert_snapshot!("not_a_result", daemon.run(&["jobs", "--result", "bad"]));
    let wrong = daemon.run(&["jobs", "--since", "yesterday"]);
    assert_eq!(wrong.code, 2, "{wrong}");
}

#[test]
fn cli_11_cli_12_a_runner_that_never_was_has_no_history() {
    let daemon = SimulatedDaemon::start_with_runners();
    assert_snapshot!("mistyped", daemon.run(&["jobs", "webb"]));
    assert_eq!(daemon.run(&["jobs", "NOT A NAME"]).code, 6);
    // One that has not run a job is no mistake.
    assert_snapshot!("nothing_yet", daemon.run(&["jobs", "shared"]));
}

/// From what a process prints, over a daemon that is killed, to what a person sees.
#[tokio::test]
async fn run_80_run_84_the_history_is_what_the_runner_said() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = SimulatedDaemon::start_in(dir.path());
    daemon.adopt_ci();
    let nothing = daemon.run(&["jobs"]);
    assert_eq!(
        nothing.stdout,
        "No runner has run a job in the last 90 days.\n"
    );
    assert_eq!(jobs(&daemon.run(&["jobs", "--json"])), Vec::<Value>::new());

    add_web(&daemon).await;
    let start = |name: &str| Order::StartJob(name.to_owned());
    daemon.tell("web", start("build")).await;
    let finish = Order::FinishJob("Failed".to_owned());
    daemon.tell("web", finish).await;
    daemon.tell("web", start("test")).await;
    let count = async |count| {
        let shown = daemon.run(&["jobs", "--json"]);
        jobs(&shown).len() == count
    };
    wait_until("two jobs", async || count(2).await).await;
    let before = daemon.run(&["jobs", "--json"]).stdout;
    daemon.end(Signal::KILL);

    let daemon = SimulatedDaemon::start_in(dir.path());
    assert_eq!(daemon.run(&["jobs", "--json"]).stdout, before);
    // Its log is as good as GitHub's word, because nobody asks GitHub.
    let text = "2026-12-29 17:18:00Z: Job test completed with result: Succeeded\n";
    daemon.tell("web", Order::Print(text.into())).await;
    let done = async || jobs(&daemon.run(&["jobs", "--json"]))[0]["result"] == "succeeded";
    wait_until("the end", done).await;
    let shown = jobs(&daemon.run(&["jobs", "--json"]));
    let [test, build] = &shown[..] else {
        panic!("{shown:?}");
    };
    assert_eq!(
        (&test["name"], &build["name"]),
        (&json!("test"), &json!("build"))
    );
    assert_eq!(build["result"], "failed");
    // Not as text: a time in whole seconds is written without a fraction, and sorts wrongly.
    let time = |job: &Value, field: &str| {
        let time = job[field].as_str().expect("a time");
        let time = Timestamp::from_str(time).expect("a time");
        SystemTime::try_from(time).expect("a time")
    };
    assert!(time(build, "started_at") <= time(build, "ended_at"));
    assert!(time(build, "ended_at") <= time(test, "started_at"));
}
