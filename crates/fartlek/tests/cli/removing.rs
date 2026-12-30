//! `fartlek rm`, on a simulated daemon in a process of its own.

use std::fs;
use std::time::Duration;

use fartlek_api::daemon::v1::daemon_service_client::DaemonServiceClient;
use fartlek_api::daemon::v1::watch_response::Event;
use fartlek_api::daemon::v1::{Reason, WatchRequest};
use fartlek_api::runners::v1::remove_runner_request::Registration;
use fartlek_api::runners::v1::runners_service_client::RunnersServiceClient;
use fartlek_api::runners::v1::{
    CheckRemovalRequest, FailedReason, NotOnGithub, RemoveRunnerRequest, RunnerState,
};
use fartlek_api::simulation::v1::tell_pretend_runner_request::Order;
use fartlek_api::simulation::v1::{GithubFault, LoseRegistration, RefuseToStop};
use insta::assert_snapshot;
use serde_json::{Value, json};
use tonic::Status;

use crate::adding::{app, error, runner};
use crate::harness::SimulatedDaemon;
use crate::running::wait_until;

const APP: &str = "pretend-person/app";
const LIST: &str = "GET /repos/{owner}/{repo}/actions/runners";
const FORGET: &str = "DELETE /repos/{owner}/{repo}/actions/runners/{id}";

/// A daemon with these runners, which are stopped.
fn with_stopped(names: &[&str]) -> SimulatedDaemon {
    let daemon = SimulatedDaemon::start_with_account();
    for name in names {
        let shown = daemon.run(&["add", APP, "--stopped", "--name", name]);
        assert_eq!(shown.code, 0, "{shown}");
    }
    daemon
}

pub async fn on_github(daemon: &SimulatedDaemon) -> Vec<String> {
    let known = daemon.github().runners(&app()).await.expect("the runners");
    known.into_iter().map(|runner| runner.name).collect()
}

/// What is left of runners on the machine.
fn directories(daemon: &SimulatedDaemon) -> usize {
    let places = ["runners", "logs"].map(|place| daemon.dir().join("state/data").join(place));
    let entries = |place: &std::path::PathBuf| fs::read_dir(place).map_or(0, Iterator::count);
    places.iter().map(entries).sum()
}

async fn wait_for_state(daemon: &SimulatedDaemon, state: RunnerState) {
    let is_so = async || {
        let web = runner(daemon, "web").await.expect("a runner");
        web.status.expect("a status").state() == state
    };
    wait_until(state.as_str_name(), is_so).await;
}

#[tokio::test]
async fn run_94_cli_20_cli_40_rm_says_what_goes_asks_and_removes_it() {
    let daemon = with_stopped(&["web"]);
    let started = daemon.run(&["start", "web"]);
    assert_eq!(started.code, 0, "{started}");
    let rm = ["rm", "web"];
    assert_snapshot!("cli_20_no", daemon.command(&rm).typed("n\n").run());
    assert_eq!(on_github(&daemon).await, ["web"]);
    let removed = daemon.command(&rm).typed("y\n").run();
    assert_snapshot!("cli_20_yes", removed.without_starts());
    assert!(on_github(&daemon).await.is_empty());
    assert_eq!(directories(&daemon), 0);
    assert_eq!(daemon.run(&["status", "web"]).code, 6);
    assert_eq!(daemon.run(&rm).code, 6);
}

#[tokio::test]
async fn cli_21_without_a_terminal_nobody_is_asked_and_nothing_happens() {
    let daemon = with_stopped(&["web"]);
    assert_snapshot!(daemon.run(&["rm", "web"]));
    assert_eq!(on_github(&daemon).await, ["web"]);
    assert_eq!(daemon.run(&["rm", "web", "--yes"]).code, 0);
}

#[tokio::test]
async fn cli_22_a_dry_run_says_the_same_and_does_nothing() {
    let daemon = with_stopped(&["api", "web"]);
    assert_snapshot!(daemon.run(&["rm", "api", "web", "--dry-run"]));
    let shown = daemon.run(&["rm", "web", "--dry-run", "--json"]);
    let shown: Value = serde_json::from_str(&shown.stdout).unwrap();
    assert_eq!(shown["dry_run"], true);
    assert_eq!(shown["changes"][0]["what"], "remove the runner `web`");
    assert_eq!(shown["changes"][0]["steps"].as_array().unwrap().len(), 2);
    assert_eq!(on_github(&daemon).await, ["api", "web"]);
    // No operation was started but the two that added them.
    assert_eq!(daemon.run(&["follow", "3"]).code, 6);
}

/// GitHub does not answer the client at all.
#[tokio::test]
async fn run_63_without_github_rm_stops_before_anything_and_local_says_what_stays() {
    let daemon = with_stopped(&["web"]);
    daemon.break_github(LIST, GithubFault::Fail).await;
    assert_snapshot!("no_github", daemon.run(&["rm", "web", "--yes"]));
    assert_eq!(directories(&daemon), 1);
    assert_snapshot!(
        "local_dry_run",
        daemon.run(&["rm", "web", "--local", "--dry-run"])
    );
    let removed = daemon.run(&["rm", "web", "--local", "--yes"]);
    assert_snapshot!("local", removed.without_starts());
    assert_eq!(directories(&daemon), 0);

    daemon.break_github(LIST, GithubFault::Unspecified).await;
    assert_eq!(on_github(&daemon).await, ["web"]);
    let added = daemon.run(&["add", APP, "--stopped", "--name=web", "--replace", "--yes"]);
    assert_eq!(added.code, 0, "{added}");
    let mark = runner(&daemon, "web").await.unwrap().mark;
    let shown = daemon.run(&["rm", "web", "--local", "--yes", "--json"]);
    let shown: Value = serde_json::from_str(&shown.stdout).unwrap();
    let left = json!([{
        "runner": "web",
        "target": APP,
        "url": "https://github.com/pretend-person/app/settings/actions/runners",
        "mark": mark,
    }]);
    assert_eq!(shown["left_on_github"], left);
    assert_eq!(shown["operations"][0]["state"], "succeeded");
}

/// GitHub answers the client, and then does not forget the runner.
#[tokio::test]
async fn run_94_run_97_when_github_refuses_the_runner_is_left_as_it_was() {
    let daemon = with_stopped(&["web"]);
    daemon.run(&["start", "web"]);
    wait_for_state(&daemon, RunnerState::Idle).await;
    let before = runner(&daemon, "web").await.unwrap();
    for (name, fault) in [
        ("github_refuses", GithubFault::Unprocessable),
        ("github_goes_away", GithubFault::Fail),
    ] {
        daemon.break_github(FORGET, fault).await;
        assert_snapshot!(name, daemon.run(&["rm", "web", "--yes"]));
        assert_eq!(on_github(&daemon).await, ["web"]);
        assert_eq!(runner(&daemon, "web").await.unwrap(), before);
    }
    daemon.break_github(FORGET, GithubFault::Unspecified).await;
    assert_eq!(daemon.run(&["rm", "web", "--yes"]).code, 0);
    assert!(on_github(&daemon).await.is_empty());
}

/// Whatever this machine still has of the registration, only GitHub's API is asked to remove it.
#[tokio::test]
async fn run_95_what_only_github_has_is_deleted_there_first() {
    let daemon = with_stopped(&["web"]);
    let files = daemon.dir().join("state/data/runners/web");
    fs::remove_file(files.join(".credentials")).unwrap();
    // If that does not work, nothing else happens.
    daemon.break_github(FORGET, GithubFault::Refuse).await;
    let refused = daemon.run(&["rm", "web", "--yes"]);
    assert_eq!(refused.code, 4, "{refused}");
    assert!(refused.stderr.contains("--local`"), "{refused}");
    assert!(files.exists());
    daemon.break_github(FORGET, GithubFault::Unspecified).await;
    assert_snapshot!(daemon.run(&["rm", "web", "--yes"]).without_starts());
    assert!(on_github(&daemon).await.is_empty());
    assert_eq!(directories(&daemon), 0);
}

#[tokio::test]
async fn run_62_a_runner_that_github_has_forgotten_is_removed() {
    let daemon = with_stopped(&["web"]);
    let known = daemon.github().runners(&app()).await.unwrap();
    let forgotten = daemon.github().forget_runner(&app(), known[0].id).await;
    forgotten.unwrap();
    assert_snapshot!(daemon.run(&["rm", "web", "--dry-run"]));
    assert_eq!(daemon.run(&["rm", "web", "--yes"]).code, 0);
    assert_eq!(directories(&daemon), 0);
}

/// What the message about a name that is taken says to do. The model's `ForeignUntouched`.
#[tokio::test]
async fn run_96_a_runner_that_something_else_registered_is_left_alone_and_rm_says_so() {
    let daemon = SimulatedDaemon::start_with_account();
    daemon.add_github_runner(APP, "mini").await;
    let refused = daemon.run(&["add", APP, "--name", "mini"]);
    assert!(refused.stderr.contains("`fartlek rm mini`"), "{refused}");
    assert_snapshot!("another_dry_run", daemon.run(&["rm", "mini", "--dry-run"]));
    let removed = daemon.run(&["rm", "mini", "--yes"]);
    assert_snapshot!("another", removed.without_starts());
    assert_eq!(on_github(&daemon).await, ["mini"]);

    // The same for one that was registered once, and whose name another one has by now.
    let daemon = with_stopped(&["web"]);
    let known = daemon.github().runners(&app()).await.unwrap();
    let forgotten = daemon.github().forget_runner(&app(), known[0].id).await;
    forgotten.unwrap();
    daemon.add_github_runner(APP, "web").await;
    let removed = daemon.run(&["rm", "web", "--yes"]);
    assert_eq!(removed.code, 0, "{removed}");
    assert!(removed.stderr.contains("It was left alone"), "{removed}");
    assert_eq!(on_github(&daemon).await, ["web"]);
}

/// The client removed the registration, and died before it asked the daemon for anything.
#[tokio::test]
async fn run_97_a_client_that_died_after_github_forgot_the_runner_leaves_one_to_remove() {
    let daemon = with_stopped(&["api", "web"]);
    daemon.run(&["start", "web"]);
    wait_for_state(&daemon, RunnerState::Idle).await;
    for known in daemon.github().runners(&app()).await.unwrap() {
        let forgotten = daemon.github().forget_runner(&app(), known.id).await;
        forgotten.unwrap();
    }
    // What GitHub's runner does when it hears of that.
    let lose = Order::LoseRegistration(LoseRegistration {});
    daemon.tell("web", lose).await;
    wait_for_state(&daemon, RunnerState::Failed).await;
    let web = runner(&daemon, "web").await.unwrap().status.unwrap();
    assert_eq!(web.failed_reason(), FailedReason::RegistrationLost);
    let removed = daemon.run(&["rm", "api", "web", "--yes"]);
    assert_eq!(removed.code, 0, "{removed}");
    assert_eq!(directories(&daemon), 0);
}

/// The last moment at which something can come between: GitHub has forgotten the runner, and the
/// daemon refuses, because it began a job.
#[tokio::test]
async fn run_65_run_97_a_removal_that_stops_after_github_forgot_the_runner_says_how_to_finish() {
    let daemon = with_stopped(&["web"]);
    daemon.run(&["start", "web"]);
    wait_for_state(&daemon, RunnerState::Idle).await;
    daemon.break_github(FORGET, GithubFault::Hold).await;
    let rm = daemon.command(&["rm", "web", "--yes", "--verbose"]);
    let started = rm.start();
    // It has looked by then, and gets no further.
    started.wait_for_note("Removing its registration from GitHub.");
    daemon
        .tell("web", Order::StartJob("build".to_owned()))
        .await;
    daemon.break_github(FORGET, GithubFault::Unspecified).await;
    let refused = started.finish();
    assert_eq!(refused.code, 7, "{refused}");
    assert!(
        refused.stderr.contains("is removed from GitHub already"),
        "{refused}"
    );
    assert!(on_github(&daemon).await.is_empty());
    wait_for_state(&daemon, RunnerState::Busy).await;
    let removed = daemon.run(&["rm", "web", "--now", "--yes"]);
    assert_eq!(removed.code, 0, "{removed}");
    assert_eq!(directories(&daemon), 0);
}

#[tokio::test]
async fn run_65_run_94_a_busy_runner_needs_now_and_is_stopped_first() {
    let daemon = with_stopped(&["api", "web"]);
    daemon.run(&["start", "web"]);
    wait_for_state(&daemon, RunnerState::Idle).await;
    daemon
        .tell("web", Order::StartJob("build / test".to_owned()))
        .await;
    // Said before anybody is asked, and before anything happens to the other one.
    assert_snapshot!("busy", daemon.run(&["rm", "api", "web", "--yes"]));
    assert_eq!(on_github(&daemon).await, ["api", "web"]);
    wait_for_state(&daemon, RunnerState::Busy).await;
    assert_snapshot!(
        "busy_dry_run",
        daemon.run(&["rm", "web", "--now", "--dry-run"])
    );
    // It is stopped before GitHub is told anything, and that is all that has happened if GitHub
    // refuses (RUN-94, RUN-97).
    daemon
        .break_github(FORGET, GithubFault::Unprocessable)
        .await;
    let refused = daemon.run(&["rm", "web", "--now", "--yes"]);
    assert_snapshot!("busy_refused", refused.without_starts());
    assert_eq!(on_github(&daemon).await, ["api", "web"]);
    wait_for_state(&daemon, RunnerState::Stopped).await;
    daemon.break_github(FORGET, GithubFault::Unspecified).await;
    assert_eq!(daemon.run(&["start", "web"]).code, 0);
    wait_for_state(&daemon, RunnerState::Idle).await;
    let job = Order::StartJob("build / test".to_owned());
    daemon.tell("web", job).await;
    let removed = daemon.run(&["rm", "web", "--now", "--yes"]);
    assert_snapshot!("busy_now", removed.without_starts());
    let jobs = daemon.run(&["jobs", "web", "--json"]);
    let jobs: Value = serde_json::from_str(&jobs.stdout).unwrap();
    assert_eq!(jobs["jobs"][0]["result"], "canceled");
}

/// GitHub can only be asked once the runner has stopped, so that is waited for.
#[tokio::test]
async fn run_65_now_waits_until_the_runner_has_stopped_whatever_it_was_told() {
    let daemon = with_stopped(&["web"]);
    daemon.run(&["start", "web"]);
    wait_for_state(&daemon, RunnerState::Idle).await;
    let job = Order::StartJob("build".to_owned());
    daemon.tell("web", job).await;
    wait_for_state(&daemon, RunnerState::Busy).await;
    let removing = daemon.run(&["rm", "web", "--now", "--no-wait", "--yes"]);
    assert_eq!(removing.code, 0, "{removing}");
    let log = &removing.stderr;
    assert!(log.contains("✓ Stop its service"), "{removing}");
    assert!(on_github(&daemon).await.is_empty());
    // The rest is not waited for. Only its number is printed.
    let id = removing.stdout.trim().to_owned();
    assert_eq!(daemon.run(&["follow", &id]).code, 0);
    assert_eq!(directories(&daemon), 0);
}

#[tokio::test]
async fn run_94_several_runners_are_removed_with_one_command() {
    let daemon = with_stopped(&["api", "web"]);
    // A name that is given twice is one runner.
    let removed = daemon.run(&["rm", "api", "web", "api", "--yes", "--json"]);
    assert_eq!(removed.code, 0, "{removed}");
    let removed: Value = serde_json::from_str(&removed.stdout).unwrap();
    assert_eq!(removed["operations"].as_array().unwrap().len(), 2);
    assert_eq!(removed["left_on_github"], Value::Null);
    assert_eq!(directories(&daemon), 0);
}

/// Without the user, nothing can run as the account. What it left goes all the same.
#[tokio::test]
async fn run_64_run_98_a_runner_whose_user_was_deleted_is_removed() {
    let daemon = with_stopped(&["api", "web"]);
    daemon.run(&["start", "web"]);
    wait_for_state(&daemon, RunnerState::Idle).await;
    daemon.remove_user("ci").await;
    wait_for_state(&daemon, RunnerState::Blocked).await;
    let removed = daemon.run(&["rm", "web", "--yes"]);
    assert_eq!(removed.code, 0, "{removed}");
    assert_eq!(on_github(&daemon).await, ["api"]);
    let removed = daemon.run(&["rm", "api", "--local", "--yes"]);
    assert_eq!(removed.code, 0, "{removed}");
    assert_eq!(on_github(&daemon).await, ["api"]);
    assert_eq!(directories(&daemon), 0);
}

async fn check(daemon: &SimulatedDaemon) -> Result<(u32, bool), Status> {
    let mut client = RunnersServiceClient::new(daemon.connect().await);
    let request = CheckRemovalRequest {
        name: "web".to_owned(),
        now: false,
        leave_data: false,
    };
    let answer = client.check_removal(request).await?.into_inner();
    let on_github = answer.on_github;
    Ok((answer.runner.expect("a runner").registrations, on_github))
}

async fn remove(
    daemon: &SimulatedDaemon,
    registrations: u32,
    registration: Option<Registration>,
) -> Result<u64, Status> {
    let mut client = RunnersServiceClient::new(daemon.connect().await);
    let request = RemoveRunnerRequest {
        name: "web".to_owned(),
        registrations,
        now: false,
        registration,
        leave_data: false,
    };
    let answer = client.remove_runner(request).await?;
    Ok(answer.into_inner().operation_id)
}

#[tokio::test]
async fn run_68_dmn_31_the_api_refuses_what_makes_no_sense() {
    let daemon = with_stopped(&["web"]);
    let seen = check(&daemon).await.unwrap();
    assert_eq!(seen, (1, true));
    let gone = || Some(Registration::NotOnGithub(NotOnGithub {}));
    let stale = remove(&daemon, 0, gone()).await.unwrap_err();
    assert_eq!(error(&stale).reason(), Reason::RunnerChanged);
    let silent = remove(&daemon, 1, None).await.unwrap_err();
    assert_eq!(error(&silent).field, "registration");
    assert_eq!(directories(&daemon), 1);
}

#[tokio::test]
async fn dmn_50_whoever_watches_is_told_that_a_runner_is_gone() {
    let daemon = with_stopped(&["web"]);
    let mut client = DaemonServiceClient::new(daemon.connect().await);
    let watched = client.watch(WatchRequest {}).await.unwrap();
    let mut events = watched.into_inner();
    assert_eq!(daemon.run(&["rm", "web", "--yes"]).code, 0);
    loop {
        let next = tokio::time::timeout(Duration::from_secs(20), events.message()).await;
        let event = next.expect("an event in time").unwrap().unwrap().event;
        if let Some(Event::DeletedRunner(name)) = event {
            assert_eq!(name, "web");
            break;
        }
    }
}

/// The daemon is killed in the middle, and the next one goes on.
#[tokio::test]
async fn run_66_dmn_42_a_daemon_that_is_killed_in_the_middle_is_followed_by_one_that_finishes() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = SimulatedDaemon::start_in(dir.path());
    daemon.adopt_ci();
    assert_eq!(daemon.run(&["add", APP, "--name", "web"]).code, 0);
    wait_for_state(&daemon, RunnerState::Idle).await;
    let refuse = Order::RefuseToStop(RefuseToStop {});
    daemon.tell("web", refuse).await;
    let started = daemon.run(&["rm", "web", "--yes", "--no-wait"]);
    let id = started.stdout.trim().to_owned();
    daemon.kill();
    let daemon = SimulatedDaemon::start_in(dir.path());
    wait_for_state(&daemon, RunnerState::Removing).await;
    // It would be killed after 30 seconds.
    daemon.tell("web", Order::End(0)).await;
    let ended = daemon.run(&["follow", &id]);
    assert_eq!(ended.code, 0, "{ended}");
    assert_eq!(daemon.run(&["status", "web"]).code, 6);
    assert_eq!(directories(&daemon), 0);
    assert!(on_github(&daemon).await.is_empty());
}
