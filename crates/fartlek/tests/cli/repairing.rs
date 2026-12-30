//! `fartlek repair`, and runners that lose their registration, on a simulated daemon in a process of
//! its own.

use std::fs;

use fartlek_api::daemon::v1::{OperationState, Reason};
use fartlek_api::runners::v1::runners_service_client::RunnersServiceClient;
use fartlek_api::runners::v1::{
    FailedReason, RepairRunnerRequest, RunnerState, RunnerStatus, Secret,
};
use fartlek_api::simulation::v1::tell_pretend_runner_request::Order;
use fartlek_api::simulation::v1::{GithubFault, LoseRegistration};
use insta::assert_snapshot;
use tonic::Status;

use crate::adding::{app, end, error, runner};
use crate::harness::SimulatedDaemon;
use crate::running::wait_until;

const APP: &str = "pretend-person/app";
/// What GitHub's runner asks when it registers.
const REGISTER: &str = "POST /actions/runner-registration";

async fn status(daemon: &SimulatedDaemon) -> RunnerStatus {
    let web = runner(daemon, "web").await.expect("a runner");
    web.status.expect("a status")
}

async fn wait_for_state(daemon: &SimulatedDaemon, state: RunnerState) {
    let is_so = async || status(daemon).await.state() == state;
    wait_until(state.as_str_name(), is_so).await;
}

/// The runner `web`, which GitHub refused to register.
async fn refused() -> SimulatedDaemon {
    let daemon = SimulatedDaemon::start_with_account();
    daemon.break_github(REGISTER, GithubFault::Hide).await;
    assert_eq!(daemon.run(&["add", APP, "--name", "web"]).code, 1);
    daemon
        .break_github(REGISTER, GithubFault::Unspecified)
        .await;
    daemon
}

#[tokio::test]
async fn run_42_a_runner_that_github_forgot_is_repaired_with_one_command() {
    let daemon = SimulatedDaemon::start_with_account();
    assert_eq!(daemon.run(&["add", APP, "--name", "web"]).code, 0);
    wait_for_state(&daemon, RunnerState::Idle).await;
    let known = daemon.github().runners(&app()).await.unwrap();
    let forgotten = daemon.github().forget_runner(&app(), known[0].id).await;
    forgotten.unwrap();
    let lose = Order::LoseRegistration(LoseRegistration {});
    daemon.tell("web", lose).await;

    wait_for_state(&daemon, RunnerState::Failed).await;
    let lost = status(&daemon).await;
    assert_eq!(lost.failed_reason(), FailedReason::RegistrationLost);
    let shown = daemon.run(&["status", "web"]).stdout;
    let why = "web has failed, because GitHub does not know its registration any more. To register \
               it again, run `fartlek repair web`.";
    assert!(shown.contains(why), "{shown}");

    let repair = ["repair", "web"];
    assert_snapshot!("cli_21", daemon.run(&repair));
    assert_snapshot!(
        "cli_22",
        daemon.run(&[&repair[..], &["--dry-run"]].concat())
    );
    assert_eq!(daemon.command(&repair).typed("n\n").run().code, 7);
    assert_eq!(status(&daemon).await.state(), RunnerState::Failed);
    let repaired = daemon.command(&repair).typed("y\n").run();
    assert_snapshot!("cli_20_yes", repaired.without_starts());
    wait_for_state(&daemon, RunnerState::Idle).await;
    assert_eq!(runner(&daemon, "web").await.unwrap().registrations, 2);
    let known = daemon.github().runners(&app()).await.unwrap();
    assert_eq!(known.len(), 1);
}

/// The way out that `status` names for each of these.
#[tokio::test]
async fn run_5_run_42_run_47_a_runner_whose_files_are_gone_is_repaired_too() {
    let daemon = SimulatedDaemon::start_with_account();
    let added = daemon.run(&["add", APP, "--name", "web", "--stopped"]);
    assert_eq!(added.code, 0, "{added}");
    let files = daemon.dir().join("state/data/runners/web");
    fs::remove_file(files.join(".credentials")).unwrap();
    assert_eq!(daemon.run(&["start", "web"]).code, 0);
    wait_for_state(&daemon, RunnerState::Failed).await;
    let lost = status(&daemon).await;
    assert_eq!(lost.failed_reason(), FailedReason::RegistrationLost);
    assert_eq!(lost.why, "its registration is gone from this machine");
    assert_eq!(daemon.run(&["repair", "web", "--yes"]).code, 0);
    wait_for_state(&daemon, RunnerState::Idle).await;
}

#[tokio::test]
async fn run_28_a_repair_leaves_another_runner_alone_and_takes_its_name_only_when_told() {
    let daemon = SimulatedDaemon::start_with_account();
    daemon.add_github_runner(APP, "web").await;
    let theirs = daemon.github().runners(&app()).await.unwrap();
    let taken = daemon.run(&["add", APP, "--name", "web", "--stopped"]);
    let advice = "`fartlek repair web --replace`";
    assert!(taken.stderr.contains(advice), "{taken}");
    assert_snapshot!("another", daemon.run(&["repair", "web", "--yes"]));
    assert_eq!(daemon.run(&["repair", "web", "--dry-run"]).code, 7);
    assert_eq!(daemon.github().runners(&app()).await.unwrap(), theirs);
    assert_eq!(status(&daemon).await.state(), RunnerState::Failed);

    let replace = ["repair", "web", "--replace"];
    let dry_run = daemon.run(&[&replace[..], &["--dry-run"]].concat());
    assert_snapshot!("another_replaced", dry_run);
    assert_eq!(daemon.run(&replace).code, 7, "it asks");
    assert_eq!(daemon.github().runners(&app()).await.unwrap(), theirs);
    assert_eq!(daemon.run(&[&replace[..], &["--yes"]].concat()).code, 0);
    assert_eq!(status(&daemon).await.state(), RunnerState::Stopped);
    assert_eq!(marks(&daemon).await, [mark(&daemon).await]);
}

async fn mark(daemon: &SimulatedDaemon) -> String {
    runner(daemon, "web").await.expect("a runner").mark
}

/// The labels that people and Fartlek gave to the runners GitHub has.
async fn marks(daemon: &SimulatedDaemon) -> Vec<String> {
    let known = daemon.github().runners(&app()).await.expect("the runners");
    let labels = known.into_iter().flat_map(|runner| runner.labels);
    let chosen = labels.filter(|label| label.custom);
    chosen.map(|label| label.name).collect()
}

/// The runner is broken, and GitHub has its registration still.
#[tokio::test]
async fn run_28_a_repair_removes_the_runner_s_own_earlier_registration_first() {
    let daemon = SimulatedDaemon::start_with_account();
    assert_eq!(daemon.run(&["add", APP, "--name", "web"]).code, 0);
    wait_for_state(&daemon, RunnerState::Idle).await;
    let lose = Order::LoseRegistration(LoseRegistration {});
    daemon.tell("web", lose).await;
    wait_for_state(&daemon, RunnerState::Failed).await;
    let before = daemon.github().runners(&app()).await.unwrap();
    let forget = "DELETE /repos/{owner}/{repo}/actions/runners/{id}";
    // If GitHub does not forget it, nothing else happens.
    daemon
        .break_github(forget, GithubFault::Unprocessable)
        .await;
    let refused = daemon.run(&["repair", "web", "--yes"]);
    assert_eq!(refused.code, 1, "{refused}");
    assert_eq!(runner(&daemon, "web").await.unwrap().registrations, 1);
    daemon.break_github(forget, GithubFault::Unspecified).await;

    // It is gone, and there is no token for a new one. The next try goes on from there.
    let token = "POST /repos/{owner}/{repo}/actions/runners/registration-token";
    daemon.break_github(token, GithubFault::Fail).await;
    let refused = daemon.run(&["repair", "web", "--yes"]);
    assert!(
        refused.stderr.contains("removed from GitHub already"),
        "{refused}"
    );
    assert_eq!(marks(&daemon).await, <[String; 0]>::default());
    daemon.break_github(token, GithubFault::Unspecified).await;
    assert_eq!(daemon.run(&["repair", "web", "--yes"]).code, 0);
    wait_for_state(&daemon, RunnerState::Idle).await;

    let after = daemon.github().runners(&app()).await.unwrap();
    assert!(after.len() == 1 && after[0].id != before[0].id);
    assert_eq!(
        marks(&daemon).await,
        [mark(&daemon).await],
        "it never changes"
    );
}

#[tokio::test]
async fn run_42_what_cannot_be_repaired_is_said_before_anybody_is_asked() {
    let daemon = refused().await;
    let added = daemon.run(&["add", APP, "--name", "api"]);
    assert_eq!(added.code, 0, "{added}");
    // Nothing happens to the one that could be.
    assert_snapshot!("not_failed", daemon.run(&["repair", "web", "api"]));
    let repo = "GET /repos/{owner}/{repo}";
    daemon.break_github(repo, GithubFault::Refuse).await;
    let shown = daemon.run(&["repair", "web", "--yes"]);
    assert_eq!(shown.code, 4, "{shown}");
    assert_eq!(daemon.run(&["repair", "wbe"]).code, 6);
    assert_eq!(status(&daemon).await.state(), RunnerState::Failed);
}

#[tokio::test]
async fn dmn_31_a_repair_without_a_token_changes_nothing() {
    let daemon = refused().await;
    let repair = async |dry_run| -> Result<u64, Status> {
        let mut client = RunnersServiceClient::new(daemon.connect().await);
        let request = RepairRunnerRequest {
            name: "web".to_owned(),
            dry_run,
            ..Default::default()
        };
        let answer = client.repair_runner(request).await?;
        Ok(answer.into_inner().operation_id)
    };
    assert_eq!(repair(true).await.unwrap(), 0);
    let wrong = error(&repair(false).await.unwrap_err());
    assert_eq!(wrong.reason(), Reason::InvalidField);
    assert_eq!(wrong.field, "registration_token");
    assert_eq!(status(&daemon).await.state(), RunnerState::Failed);
}

/// One person looks and sees that GitHub does not list the runner. Then another repairs it. The
/// first one's removal would leave the new registration there, so it looks again (RUN-68).
#[tokio::test]
async fn run_68_a_removal_looks_again_when_the_runner_was_repaired_meanwhile() {
    let daemon = SimulatedDaemon::start_with_account();
    assert_eq!(daemon.run(&["add", APP, "--name", "web"]).code, 0);
    wait_for_state(&daemon, RunnerState::Idle).await;
    let lose = Order::LoseRegistration(LoseRegistration {});
    daemon.tell("web", lose).await;
    wait_for_state(&daemon, RunnerState::Failed).await;
    // GitHub still lists it. While the first one has GitHub delete it, the second one is at work.
    let forget = "DELETE /repos/{owner}/{repo}/actions/runners/{id}";
    daemon.break_github(forget, GithubFault::Hold).await;
    let first = daemon.command(&["rm", "web", "--yes", "--verbose"]).start();
    first.wait_for_note("Removing its registration from GitHub.");
    let token = daemon.github().registration_token(&app()).await.unwrap();
    let request = RepairRunnerRequest {
        name: "web".to_owned(),
        registration_token: Some(Secret {
            value: token.expose().to_owned(),
        }),
        // GitHub has not forgotten the earlier registration yet.
        replace: true,
        ..Default::default()
    };
    let mut second = RunnersServiceClient::new(daemon.connect().await);
    let started = second.repair_runner(request).await.unwrap();
    let ended = end(&daemon, started.into_inner().operation_id).await;
    assert_eq!(ended.state(), OperationState::Succeeded, "{ended:?}");
    daemon.break_github(forget, GithubFault::Unspecified).await;
    let removed = first.finish();
    assert_eq!(removed.code, 0, "{removed}");
    assert!(removed.stderr.contains("Looking again."), "{removed}");
    assert_eq!(daemon.github().runners(&app()).await.unwrap(), []);
    assert_eq!(daemon.run(&["status", "web"]).code, 6);
}
