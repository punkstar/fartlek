//! Runners in the API, and `fartlek ls` and `fartlek status`, on pretend runners.

use fartlek_api::daemon::v1::daemon_service_client::DaemonServiceClient;
use fartlek_api::daemon::v1::watch_response::Event;
use fartlek_api::daemon::v1::{Error, Reason, WatchRequest};
use fartlek_api::runners::v1::runners_service_client::RunnersServiceClient;
use fartlek_api::runners::v1::target::Kind;
use fartlek_api::runners::v1::{
    BlockedReason, FailedReason, GetRunnerRequest, ListRunnersRequest, Run, Runner, RunnerIdentity,
    RunnerSettings, RunnerState, RunnerStatus, Target,
};
use fartlek_api::simulation::v1::AddPretendRunnerRequest;
use insta::assert_snapshot;
use serde_json::Value;
use tonic::{Code, Status};

use crate::harness::{ScriptedDaemon, SimulatedDaemon};

fn target(kind: Kind) -> Option<Target> {
    Some(Target {
        host: "github.com".to_owned(),
        kind: Some(kind),
    })
}

/// An idle runner for `acme/web`.
fn runner(name: &str) -> AddPretendRunnerRequest {
    AddPretendRunnerRequest {
        identity: Some(RunnerIdentity {
            name: name.to_owned(),
            target: target(Kind::Repository("acme/web".to_owned())),
            account: "ci".to_owned(),
            ..Default::default()
        }),
        settings: Some(RunnerSettings {
            run: Run::Running.into(),
            ..Default::default()
        }),
        status: Some(in_state(RunnerState::Idle)),
        registrations: 1,
    }
}

fn in_state(state: RunnerState) -> RunnerStatus {
    RunnerStatus {
        state: state.into(),
        ..Default::default()
    }
}

async fn list(daemon: &SimulatedDaemon) -> Vec<Runner> {
    let mut client = RunnersServiceClient::new(daemon.connect().await);
    let answer = client.list_runners(ListRunnersRequest {}).await;
    answer.expect("an answer").into_inner().runners
}

fn error(status: &Status) -> Error {
    Error::from_status(status).expect("a reason")
}

fn json(daemon: &SimulatedDaemon, args: &[&str]) -> Value {
    let shown = daemon.run(&[args, &["--json"]].concat());
    assert_eq!(shown.code, 0, "{shown}");
    serde_json::from_str(&shown.stdout).expect("one JSON document")
}

#[test]
fn ls_shows_every_runner() {
    let daemon = SimulatedDaemon::start_with_runners();
    assert_snapshot!(daemon.run(&["ls"]));
}

#[test]
fn ls_without_runners_says_how_to_add_one() {
    let daemon = SimulatedDaemon::start();
    assert_snapshot!(daemon.run(&["ls"]));
    assert_eq!(json(&daemon, &["ls"])["runners"], Value::Array(vec![]));
    let status = daemon.run(&["status"]);
    assert_eq!(status.stdout, daemon.run(&["ls"]).stdout);
}

#[test]
fn cli_4_cli_5_cli_6_ls_on_a_terminal_has_colour_and_links_and_fits() {
    let daemon = SimulatedDaemon::start_with_runners();
    let shown = daemon
        .command(&["ls"])
        .on_terminal(60)
        .env("FORCE_HYPERLINK", "1")
        .run();
    assert_snapshot!(shown);
}

#[tokio::test]
async fn cli_2_a_runner_as_json() {
    let daemon = SimulatedDaemon::start_with_account();
    let mut shared = runner("shared");
    let identity = shared.identity.as_mut().unwrap();
    identity.target = target(Kind::Organisation("example-org".to_owned()));
    identity.group = "Mac minis".to_owned();
    identity.pool = "shared".to_owned();
    let settings = shared.settings.as_mut().unwrap();
    settings.labels = vec!["xcode".to_owned(), "gpu".to_owned()];
    settings.env = [("CI_FAST".to_owned(), "1".to_owned())].into();
    shared.registrations = 2;
    shared.status = Some(RunnerStatus {
        failed_reason: FailedReason::KeepsDying.into(),
        why: "it died 5 times within 10 minutes".to_owned(),
        since: Some("2026-12-29T12:00:00Z".parse().unwrap()),
        ..in_state(RunnerState::Failed)
    });
    daemon.add_runner(shared).await.unwrap();

    let shown = daemon.run(&["status", "shared", "--json"]);
    assert_snapshot!(shown);
    assert_eq!(shown.stdout, daemon.run(&["ls", "--json"]).stdout);
}

#[test]
fn run_5_status_of_the_machine_says_what_needs_someone() {
    let daemon = SimulatedDaemon::start_with_runners();
    assert_snapshot!(daemon.run(&["status"]));
    let status = json(&daemon, &["status"]);
    assert_eq!(status["total"], 6);
    assert_eq!(status["states"]["idle"], 2);
    assert_eq!(status["processor_cores"], 8);
    assert_eq!(status["needs_attention"][1]["name"], "mac-app");
}

#[test]
fn run_5_status_of_runners_names_the_command_that_leads_on() {
    let daemon = SimulatedDaemon::start_with_runners();
    assert_snapshot!(daemon.run(&["status", "shared", "ios-app-1", "api"]));
    // Nothing of it is cut off, however narrow the terminal is.
    let narrow = daemon.command(&["status", "mac-app"]).on_terminal(40).run();
    let stdout = narrow.stdout;
    assert!(stdout.contains("run `fartlek stop mac-app`."), "{stdout}");
}

/// Every state there is can be recorded, listed and shown, each with its way out.
#[tokio::test]
async fn run_5_run_6_every_state_can_be_shown() {
    let daemon = SimulatedDaemon::start_with_account();
    let mut statuses = vec![];
    for state in 1..=10 {
        let state = RunnerState::try_from(state).unwrap();
        let status = RunnerStatus {
            job: "build".to_owned(),
            why: "it broke".to_owned(),
            ..in_state(state)
        };
        match state {
            RunnerState::Blocked => statuses.extend((1..=3).map(|reason| RunnerStatus {
                blocked_reason: BlockedReason::try_from(reason).unwrap().into(),
                ..status.clone()
            })),
            RunnerState::Failed => statuses.extend((1..=5).map(|reason| RunnerStatus {
                failed_reason: FailedReason::try_from(reason).unwrap().into(),
                ..status.clone()
            })),
            _ => statuses.push(status),
        }
    }
    let mut page = String::new();
    for (number, status) in statuses.into_iter().enumerate() {
        let request = AddPretendRunnerRequest {
            status: Some(status),
            ..runner(&format!("web-{number:02}"))
        };
        let status = daemon.add_runner(request).await.unwrap().status.unwrap();
        let way_out = status.way_out.expect("a way out");
        assert!(way_out.advice.contains(&way_out.command));
    }
    for runner in json(&daemon, &["ls"])["runners"].as_array().unwrap() {
        let text = |field: &str| runner[field].as_str().unwrap_or("-").to_owned();
        page += &format!("{} {} {}\n", text("state"), text("reason"), text("why"));
        page += &format!("  {}\n", runner["way_out"]["advice"].as_str().unwrap());
    }
    assert_snapshot!(page);
}

#[tokio::test]
async fn run_68_status_reports_how_often_a_runner_was_registered() {
    let daemon = SimulatedDaemon::start_with_account();
    for (name, registrations, shown) in [("a", 0, "never"), ("b", 1, "once"), ("c", 3, "3 times")] {
        let request = AddPretendRunnerRequest {
            registrations,
            ..runner(name)
        };
        let added = daemon.add_runner(request).await.unwrap();
        assert_eq!(added.registrations, registrations);
        let status = daemon.run(&["status", name]);
        let line = format!("Registered  {shown}\n");
        assert!(status.stdout.contains(&line), "{status}");
        let status = json(&daemon, &["status", name]);
        assert_eq!(status["runners"][0]["registrations"], registrations);
    }
}

#[test]
fn cli_11_cli_12_a_mistyped_runner_gets_a_suggestion() {
    let daemon = SimulatedDaemon::start_with_runners();
    assert_snapshot!(daemon.run(&["status", "web", "ios-ap-1"]));
}

#[tokio::test]
async fn run_1_dmn_31_a_name_that_is_taken_changes_nothing() {
    let daemon = SimulatedDaemon::start_with_account();
    let first = daemon.add_runner(runner("web")).await.unwrap();
    let mut second = runner("web");
    let elsewhere = target(Kind::Repository("acme/api".to_owned()));
    second.identity.as_mut().unwrap().target = elsewhere;

    let status = daemon.add_runner(second).await.unwrap_err();
    assert_eq!(status.code(), Code::InvalidArgument);
    let error = error(&status);
    assert_eq!(
        (error.reason(), &*error.field),
        (Reason::InvalidField, "name")
    );
    assert_eq!(list(&daemon).await, [first]);
}

/// Each way a request can be wrong names the field and leaves nothing behind. What is wrong
/// about a value is tested in `fartlek-core`.
#[tokio::test]
async fn run_2_run_4_dmn_31_a_wrong_field_is_named_and_nothing_is_recorded() {
    type Change = fn(&mut RunnerIdentity, &mut RunnerSettings);
    let daemon = SimulatedDaemon::start_with_account();
    let wrong: [(&str, Change); 12] = [
        ("name", |identity, _| identity.name = "../web".to_owned()),
        ("target", |identity, _| identity.target = None),
        ("host", |identity, _| {
            identity.target.as_mut().unwrap().host.clear();
        }),
        ("target", |identity, _| {
            identity.target.as_mut().unwrap().kind = None;
        }),
        ("target", |identity, _| {
            identity.target = target(Kind::Organisation("acme/web".to_owned()));
        }),
        ("account", |identity, _| identity.account.clear()),
        ("group", |identity, _| identity.group = "Default".to_owned()),
        ("pool", |identity, _| identity.pool = "A B".to_owned()),
        ("labels", |_, settings| {
            settings.labels = vec!["a,b".to_owned()]
        }),
        ("labels", |_, settings| {
            settings.labels = vec!["fartlek-mini".to_owned()]
        }),
        ("env", |_, settings| {
            settings.env = [("GITHUB_TOKEN".to_owned(), String::new())].into();
        }),
        ("run", |_, settings| settings.run = 0),
    ];
    for (field, change) in wrong {
        let mut request = runner("web");
        let settings = request.settings.as_mut().unwrap();
        change(request.identity.as_mut().unwrap(), settings);
        let status = daemon.add_runner(request).await.unwrap_err();
        assert_eq!(error(&status).field, field, "{status:?}");
    }
    assert_eq!(list(&daemon).await, []);
}

#[tokio::test]
async fn run_90_run_91_many_runners_share_a_target_and_an_account() {
    let daemon = SimulatedDaemon::start_with_account();
    let mut added = vec![];
    for number in 0..40 {
        let request = runner(&format!("web-{number:02}"));
        added.push(daemon.add_runner(request).await.unwrap());
    }
    // Each has a state of its own.
    let request = AddPretendRunnerRequest {
        status: Some(in_state(RunnerState::Stopped)),
        ..runner("web-40")
    };
    added.push(daemon.add_runner(request).await.unwrap());
    assert_eq!(list(&daemon).await, added);
}

#[tokio::test]
async fn run_93_more_runners_than_cores_gets_a_warning() {
    let daemon = SimulatedDaemon::start_with_account();
    for number in 0..8 {
        daemon
            .add_runner(runner(&number.to_string()))
            .await
            .unwrap();
    }
    // Neither of these is to run.
    let mut stopped = runner("stopped");
    stopped.settings.as_mut().unwrap().run = Run::Stopped.into();
    stopped.status = Some(in_state(RunnerState::Stopped));
    daemon.add_runner(stopped).await.unwrap();
    let leaving = AddPretendRunnerRequest {
        status: Some(in_state(RunnerState::Removing)),
        ..runner("leaving")
    };
    daemon.add_runner(leaving).await.unwrap();
    assert_eq!(daemon.run(&["ls"]).stderr, "");

    daemon.add_runner(runner("one-more")).await.unwrap();
    let shown = daemon.run(&["ls"]);
    assert_eq!(
        (shown.code, shown.stderr.lines().count()),
        (0, 1),
        "{shown}"
    );
    assert_snapshot!(shown.stderr);
    assert_eq!(daemon.run(&["status"]).stderr, shown.stderr);
    assert_eq!(daemon.run(&["ls", "--json"]).stderr, shown.stderr);
}

#[tokio::test]
async fn a_runner_is_got_by_its_name_and_survives_the_daemon() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = SimulatedDaemon::start_in(dir.path());
    daemon.adopt_ci();
    let added = daemon.add_runner(runner("web")).await.unwrap();
    let log = daemon.kill().log;
    assert!(log.contains("A runner was recorded."), "{log}");

    let daemon = SimulatedDaemon::start_in(dir.path());
    let mut client = RunnersServiceClient::new(daemon.connect().await);
    let mut get = async |name: &str| {
        let name = name.to_owned();
        client.get_runner(GetRunnerRequest { name }).await
    };
    let found = get("web").await.unwrap().into_inner().runner;
    assert_eq!(found, Some(added));
    for name in ["wbe", "", "A B"] {
        let status = get(name).await.unwrap_err();
        assert_eq!(status.code(), Code::NotFound);
        assert_eq!(error(&status).reason(), Reason::NoSuchRunner);
    }
}

#[tokio::test]
async fn dmn_50_runners_are_watched_with_everything_else() {
    let daemon = SimulatedDaemon::start_with_account();
    let before = daemon.add_runner(runner("before")).await.unwrap();
    let mut client = DaemonServiceClient::new(daemon.connect().await);
    let stream = client.watch(WatchRequest {}).await.unwrap();
    let mut stream = stream.into_inner();
    let mut next = async || stream.message().await.unwrap().unwrap().event.unwrap();

    assert!(matches!(next().await, Event::Storage(_)));
    assert!(matches!(next().await, Event::Account(_)));
    assert_eq!(next().await, Event::Runner(before));
    assert!(matches!(next().await, Event::SnapshotComplete(_)));
    let after = daemon.add_runner(runner("after")).await.unwrap();
    assert_eq!(next().await, Event::Runner(after));
}

/// An older daemon has no such call.
#[test]
fn dmn_61_a_daemon_that_knows_no_runners_is_said_to_be_too_old() {
    let daemon = ScriptedDaemon::with_version("0.0.9");
    let shown = crate::harness::fartlek(&["ls"])
        .socket(&daemon.socket())
        .run();
    assert_eq!(shown.code, 1);
    assert!(shown.stderr.contains("not the same version"), "{shown}");
    let next = "Bring it up to date with `sudo fartlek daemon install`";
    assert!(shown.stderr.contains(next), "{shown}");
}
