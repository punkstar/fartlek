//! The small things under "Delights" in `specs/cli/spec.md`, and listings that are drawn again as things
//! change (CLI-42). How long each step of an operation took is in the snapshot of `checklist.rs`, and
//! durations in words are in those of `status` and `jobs`.

use fartlek_api::runners::v1::target::Kind;
use fartlek_api::runners::v1::{
    FailedReason, Run, RunnerIdentity, RunnerSettings, RunnerState, RunnerStatus, Target,
};
use fartlek_api::simulation::v1::AddPretendRunnerRequest;
use fartlek_api::simulation::v1::tell_pretend_runner_request::Order;
use insta::assert_snapshot;
use rustix::process::Signal;

use crate::adding::runner;
use crate::harness::{Shown, SimulatedDaemon};
use crate::running::{wait_for_state, wait_until};

const APP: &str = "pretend-person/app";

/// A runner that has been idle since long ago, so that what is said of it does not change.
fn idle(name: &str, pool: &str) -> AddPretendRunnerRequest {
    AddPretendRunnerRequest {
        identity: Some(RunnerIdentity {
            name: name.to_owned(),
            target: Some(Target {
                host: "github.com".to_owned(),
                kind: Some(Kind::Repository("acme/web".to_owned())),
            }),
            account: "ci".to_owned(),
            pool: pool.to_owned(),
            ..Default::default()
        }),
        settings: Some(RunnerSettings {
            run: Run::Running.into(),
            ..Default::default()
        }),
        status: Some(RunnerStatus {
            state: RunnerState::Idle.into(),
            since: Some("1970-01-02T00:00:00Z".parse().expect("a time")),
            ..Default::default()
        }),
        registrations: 1,
    }
}

/// Days since 1970, which `ls` shows for [`idle`] ones.
fn without_days(shown: &str) -> String {
    let days = |line: &str| match line.rsplit_once("  ") {
        Some((line, time)) if time.ends_with('d') => format!("{line}  [DAYS]\n"),
        _ => format!("{line}\n"),
    };
    shown.lines().map(days).collect()
}

fn succeeds(daemon: &SimulatedDaemon, args: &[&str]) -> Shown {
    let shown = daemon.run(args);
    assert_eq!(shown.code, 0, "{shown}");
    shown
}

#[tokio::test]
async fn ls_puts_the_runners_of_a_pool_together_below_a_line_that_sums_up() {
    let daemon = SimulatedDaemon::start_with_account();
    for (name, pool) in [
        ("web-10", "web"),
        ("web-2", "web"),
        // By name, these three would stand between or before the ones above.
        ("web-1a", ""),
        ("web-1", ""),
        ("api-1", "api"),
        ("docs", ""),
    ] {
        daemon.add_runner(idle(name, pool)).await.unwrap();
    }
    let shown = daemon.run(&["ls"]).to_string();
    assert_snapshot!(without_days(&shown));
}

#[tokio::test]
async fn cli_15_whatever_changed_several_runners_ends_with_a_sum() {
    let daemon = SimulatedDaemon::start_with_account();
    for name in ["web", "api"] {
        succeeds(&daemon, &["add", APP, "--name", name, "--stopped"]);
    }
    let mut lost = idle("lost", "");
    lost.status = Some(RunnerStatus {
        state: RunnerState::Failed.into(),
        failed_reason: FailedReason::RegistrationLost.into(),
        why: "its registration is gone".to_owned(),
        ..Default::default()
    });
    daemon.add_runner(lost).await.unwrap();
    let some = daemon.run(&["start", "web", "lost", "api"]);
    assert_eq!(some.code, 5, "{some}");
    let all = daemon.run(&["stop", "web", "api", "--now"]);
    let story = [some, all].map(|shown| shown.without_starts().to_string());
    assert_snapshot!(story.join("\n"));

    // One alone needs no sum, and nothing is added to JSON.
    let one = succeeds(&daemon, &["start", "web"]);
    assert!(!one.stdout.contains("1 started"), "{one}");
    let json = succeeds(&daemon, &["restart", "web", "api", "--json"]);
    serde_json::from_str::<serde_json::Value>(&json.stdout).expect("one JSON document");
}

#[test]
fn status_with_nothing_wrong_is_one_calm_line() {
    let daemon = SimulatedDaemon::start();
    succeeds(&daemon, &["account", "create", "ci"]);
    succeeds(&daemon, &["add", APP, "--name=web", "--stopped"]);
    succeeds(&daemon, &["add", APP, "--name=api", "--stopped"]);
    assert_snapshot!(daemon.run(&["status"]));
}

#[tokio::test]
async fn cli_42_ls_is_shown_again_whenever_something_changes() {
    let daemon = SimulatedDaemon::start_with_account();
    let ls = daemon.command(&["ls", "--watch"]).start();
    ls.wait_for("This machine has no runners yet.");
    daemon.add_runner(idle("web", "")).await.unwrap();
    ls.wait_for("1 runner: 1 idle.");
    daemon.add_runner(idle("api", "")).await.unwrap();
    ls.wait_for("2 runners: 2 idle.");
    let ended = daemon.end(Signal::TERM);
    assert!(ended.status.success(), "{}", ended.log);
    let shown = ls.finish();
    assert_eq!(shown.code, 3, "{shown}");
    assert_snapshot!(without_days(&shown.stdout));
    let why = "Could not go on showing the runners, because";
    assert!(shown.stderr.contains(why), "{shown}");
}

#[tokio::test]
async fn cli_42_on_a_terminal_the_list_is_drawn_in_place() {
    let daemon = SimulatedDaemon::start_with_account();
    daemon.add_runner(idle("web", "")).await.unwrap();
    let ls = daemon.command(&["ls", "--watch"]).on_terminal(80).start();
    ls.wait_for("1 runner: 1 idle.");
    daemon.add_runner(idle("api", "")).await.unwrap();
    ls.wait_for("2 runners: 2 idle.");
    daemon.end(Signal::TERM);
    let shown = ls.finish().stdout;
    // The first page has four lines, and the second one takes their place.
    let (first, second) = shown.split_once("\x1b[4A\x1b[J").expect("two pages");
    assert!(first.starts_with("1 runner: 1 idle.\n\n"), "{first:?}");
    assert!(second.starts_with("2 runners: 2 idle.\n\n"), "{second:?}");
}

#[tokio::test]
async fn cli_42_accounts_and_jobs_can_be_watched_too() {
    let daemon = SimulatedDaemon::start_with_account();
    let accounts = daemon.command(&["account", "ls", "--watch"]).start();
    accounts.wait_for("ci");
    succeeds(&daemon, &["account", "create", "builds"]);
    accounts.wait_for("_fartlek-builds");

    succeeds(&daemon, &["add", APP, "--name=web", "--account=ci"]);
    wait_for_state(&daemon, RunnerState::Idle).await;
    let jobs = daemon.command(&["jobs", "--watch"]).start();
    jobs.wait_for("No runner has run a job");
    daemon.tell("web", Order::StartJob("build".into())).await;
    jobs.wait_for("running");

    for list in [&["ls"][..], &["jobs"], &["account", "ls"]] {
        let both = daemon.run(&[list, &["--watch", "--json"]].concat());
        assert_eq!(both.code, 2, "{both}");
        // There would be nothing to see.
        let quiet = succeeds(&daemon, &[list, &["--watch", "--quiet"]].concat());
        assert_eq!(quiet.stdout, "");
    }
}

/// The name of a pool stands for its runners, and for no others.
#[tokio::test]
async fn cli_30_cli_42_the_jobs_of_a_pool_can_be_watched() {
    let daemon = SimulatedDaemon::start_with_account();
    succeeds(&daemon, &["add", APP, "--name=web", "--count=2"]);
    succeeds(&daemon, &["add", APP, "--name=other"]);
    for name in ["web-1", "web-2", "other"] {
        let is_idle = async || {
            let runner = runner(&daemon, name).await.expect("a runner");
            runner.status.expect("a status").state() == RunnerState::Idle
        };
        wait_until("idle", is_idle).await;
    }
    let start = async |name: &str, job: &str| {
        daemon.tell(name, Order::StartJob(job.into())).await;
        let known = async || daemon.run(&["jobs", "--json"]).stdout.contains(job);
        wait_until(job, known).await;
    };
    let jobs = daemon.command(&["jobs", "web", "--watch"]).start();
    jobs.wait_for("There is no such job.");
    // The daemon knows of this one before the pool has any, so the next page would have it.
    start("other", "not-of-the-pool").await;
    start("web-2", "second-of-the-pool").await;
    jobs.wait_for("second-of-the-pool");
    start("web-1", "first-of-the-pool").await;
    jobs.wait_for("first-of-the-pool");
    daemon.end(Signal::TERM);
    let shown = jobs.finish();
    assert_eq!(shown.code, 3, "{shown}");
    assert!(!shown.stdout.contains("not-of-the-pool"), "{shown}");
    // The last page has both.
    let (_, last) = shown.stdout.rsplit_once("RESULT").expect("a table");
    for (runner, job) in [
        ("web-1", "first-of-the-pool"),
        ("web-2", "second-of-the-pool"),
    ] {
        let has = |line: &str| line.contains(runner) && line.contains(job);
        assert!(last.lines().any(has), "{shown}");
    }
}
