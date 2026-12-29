//! Adding a runner, on a simulated daemon in a process of its own.

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use fartlek_api::daemon::v1::daemon_service_client::DaemonServiceClient;
use fartlek_api::daemon::v1::{Error, Operation, OperationState, Reason, WatchOperationRequest};
use fartlek_api::runners::v1::runners_service_client::RunnersServiceClient;
use fartlek_api::runners::v1::target::Kind;
use fartlek_api::runners::v1::{
    CreateRunnerRequest, FailedReason, GetRunnerRequest, Run, Runner, RunnerIdentity,
    RunnerSettings, RunnerState, Secret, Target,
};
use fartlek_core::Repository;
use tonic::{Code, Status};

use crate::harness::SimulatedDaemon;

/// What GitHub's runner asks when it registers.
const REGISTER: &str = "POST /actions/runner-registration";

fn app() -> Repository {
    Repository::parse("pretend-person/app").expect("a repository")
}

/// A request that works.
async fn request(daemon: &SimulatedDaemon, name: &str) -> CreateRunnerRequest {
    let token = daemon
        .github()
        .registration_token(&app())
        .await
        .expect("a token");
    CreateRunnerRequest {
        identity: Some(RunnerIdentity {
            name: name.to_owned(),
            target: Some(Target {
                host: "github.com".to_owned(),
                kind: Some(Kind::Repository(app().to_string())),
            }),
            account: "ci".to_owned(),
            ..Default::default()
        }),
        settings: Some(RunnerSettings {
            run: Run::Stopped.into(),
            ..Default::default()
        }),
        replace: false,
        registration_token: Some(Secret {
            value: token.expose().to_owned(),
        }),
    }
}

async fn create(daemon: &SimulatedDaemon, request: CreateRunnerRequest) -> Result<u64, Status> {
    let mut client = RunnersServiceClient::new(daemon.connect().await);
    let answer = client.create_runner(request).await?;
    Ok(answer.into_inner().operation_id)
}

async fn runner(daemon: &SimulatedDaemon, name: &str) -> Option<Runner> {
    let mut client = RunnersServiceClient::new(daemon.connect().await);
    let name = name.to_owned();
    let answer = client.get_runner(GetRunnerRequest { name }).await;
    answer.ok()?.into_inner().runner
}

/// Follows an operation to its end.
async fn end(daemon: &SimulatedDaemon, operation_id: u64) -> Operation {
    let mut client = DaemonServiceClient::new(daemon.connect().await);
    let request = WatchOperationRequest { operation_id };
    let mut stream = client
        .watch_operation(request)
        .await
        .expect("a stream")
        .into_inner();
    let mut last = None;
    while let Some(answer) = stream.message().await.expect("no error") {
        last = answer.operation;
    }
    last.expect("a result")
}

async fn until_registering(daemon: &SimulatedDaemon, name: &str) {
    let given_up = Instant::now() + Duration::from_secs(20);
    loop {
        let state = runner(daemon, name)
            .await
            .expect("a runner")
            .status
            .expect("a status")
            .state();
        if state == RunnerState::Registering {
            return;
        }
        assert!(Instant::now() < given_up, "it is still {state:?}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

fn error(status: &Status) -> Error {
    Error::from_status(status).expect("a reason")
}

/// Looks for a text in every file under a directory.
fn not_in_files(dir: &Path, text: &str) {
    for entry in fs::read_dir(dir).expect("a directory") {
        let path = entry.expect("a file").path();
        if path.is_dir() {
            not_in_files(&path, text);
        } else if path.is_file() {
            let content = fs::read(&path).expect("its content");
            let found = content.windows(text.len()).any(|w| w == text.as_bytes());
            assert!(!found, "it is in {path:?}");
        }
    }
}

#[tokio::test]
async fn run_20_a_runner_is_created_through_the_api() {
    let daemon = SimulatedDaemon::start_with_account();
    let id = create(&daemon, request(&daemon, "web").await)
        .await
        .unwrap();
    let ended = end(&daemon, id).await;
    assert_eq!(ended.state(), OperationState::Succeeded, "{ended:?}");
    let web = runner(&daemon, "web").await.unwrap();
    assert_eq!(web.status.unwrap().state(), RunnerState::Stopped);
    assert_eq!(web.registrations, 1);
    let known = daemon.github().runners(&app()).await.unwrap();
    assert_eq!(known.len(), 1);
}

#[tokio::test]
async fn dmn_31_a_request_that_cannot_work_leaves_no_runner() {
    type Change = fn(&mut CreateRunnerRequest);
    let daemon = SimulatedDaemon::start_with_account();
    let wrong: [(&str, Change); 6] = [
        ("name", |request| {
            request.identity.as_mut().unwrap().name = "../web".to_owned();
        }),
        ("name", |request| request.identity = None),
        ("run", |request| {
            request.settings.as_mut().unwrap().run = Run::Running.into();
        }),
        ("run", |request| request.settings = None),
        ("registration_token", |request| {
            request.registration_token = None
        }),
        ("registration_token", |request| {
            request.registration_token.as_mut().unwrap().value = "hush hush".to_owned();
        }),
    ];
    for (field, change) in wrong {
        let mut request = request(&daemon, "web").await;
        change(&mut request);
        let refused = create(&daemon, request).await.unwrap_err();
        assert_eq!(refused.code(), Code::InvalidArgument);
        assert_eq!(error(&refused).field, field);
        assert!(!refused.message().contains("hush"), "{refused:?}");
    }
    let mut nobody_s = request(&daemon, "web").await;
    nobody_s.identity.as_mut().unwrap().account = "nobody".to_owned();
    let refused = create(&daemon, nobody_s).await.unwrap_err();
    assert_eq!(error(&refused).reason(), Reason::NoSuchAccount);
    assert_eq!(runner(&daemon, "web").await, None);
}

#[tokio::test]
async fn run_1_dmn_41_one_name_is_one_runner_and_one_operation() {
    let daemon = SimulatedDaemon::start_with_account();
    daemon.slow_github(REGISTER, 60_000).await;
    let first = create(&daemon, request(&daemon, "web").await)
        .await
        .unwrap();
    let refused = create(&daemon, request(&daemon, "web").await).await;
    let refused = error(&refused.unwrap_err());
    assert_eq!(refused.reason(), Reason::OperationInProgress);
    assert_eq!(refused.operation_id, first);

    daemon.slow_github(REGISTER, 0).await;
    let other = create(&daemon, request(&daemon, "api").await)
        .await
        .unwrap();
    // It does not wait for the first.
    assert_eq!(end(&daemon, other).await.state(), OperationState::Succeeded);
    let refused = create(&daemon, request(&daemon, "api").await).await;
    assert_eq!(error(&refused.unwrap_err()).field, "name");
}

#[tokio::test]
async fn run_25_dmn_43_a_daemon_that_is_killed_while_registering_leaves_a_runner_to_repair() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = SimulatedDaemon::start_in(dir.path());
    daemon.adopt_ci();
    daemon.slow_github(REGISTER, 60_000).await;
    let id = create(&daemon, request(&daemon, "web").await)
        .await
        .unwrap();
    until_registering(&daemon, "web").await;
    daemon.kill();

    let daemon = SimulatedDaemon::start_in(dir.path());
    let ended = end(&daemon, id).await;
    assert_eq!(ended.error.unwrap().reason(), Reason::SecretLost);
    let web = runner(&daemon, "web").await.unwrap();
    let status = web.status.unwrap();
    assert_eq!(
        status.failed_reason(),
        FailedReason::RegistrationInterrupted
    );
    assert_eq!(status.way_out.unwrap().command, "fartlek repair web");
    assert!(dir.path().join("state/data/runners/web/config.sh").exists());
}

#[tokio::test]
async fn run_21_dmn_35_dmn_81_the_token_is_in_no_file_and_no_log() {
    let daemon = SimulatedDaemon::start_with_account();
    let request = request(&daemon, "web").await;
    let token = request.registration_token.clone().unwrap().value;
    daemon.slow_github(REGISTER, 60_000).await;
    create(&daemon, request.clone()).await.unwrap();
    until_registering(&daemon, "web").await;
    // The script has it now.
    not_in_files(daemon.dir(), &token);

    // The one that is refused comes back with its token in the request.
    let refused = create(&daemon, request).await.unwrap_err();
    assert!(!format!("{refused:?}").contains(&token));
    daemon.slow_github(REGISTER, 0).await;
    daemon
        .break_github(REGISTER, fartlek_api::simulation::v1::GithubFault::Hide)
        .await;
    let other = self::request(&daemon, "api").await;
    let other_token = other.registration_token.clone().unwrap().value;
    let id = create(&daemon, other).await.unwrap();
    let ended = end(&daemon, id).await;
    assert_eq!(ended.state(), OperationState::Failed);
    for token in [token, other_token] {
        assert!(token.starts_with("pretend-registration-token-"), "{token}");
        assert!(!format!("{ended:?}").contains(&token));
        not_in_files(daemon.dir(), &token);
        assert!(!daemon.log().contains(&token), "{}", daemon.log());
    }
}
