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
use fartlek_core::Target as Named;
use fartlek_core::runner::Mark;
use tonic::{Code, Status};

use crate::harness::SimulatedDaemon;

/// What GitHub's runner asks when it registers.
pub const REGISTER: &str = "POST /actions/runner-registration";

pub fn app() -> Named {
    Named::parse("pretend-person/app").expect("a repository")
}

/// A request that works.
pub async fn request(daemon: &SimulatedDaemon, name: &str) -> CreateRunnerRequest {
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
        dry_run: false,
    }
}

pub async fn create(daemon: &SimulatedDaemon, request: CreateRunnerRequest) -> Result<u64, Status> {
    let mut client = RunnersServiceClient::new(daemon.connect().await);
    let answer = client.create_runner(request).await?;
    Ok(answer.into_inner().operation_id)
}

pub async fn runner(daemon: &SimulatedDaemon, name: &str) -> Option<Runner> {
    let mut client = RunnersServiceClient::new(daemon.connect().await);
    let name = name.to_owned();
    let answer = client.get_runner(GetRunnerRequest { name }).await;
    answer.ok()?.into_inner().runner
}

/// Follows an operation to its end.
pub async fn end(daemon: &SimulatedDaemon, operation_id: u64) -> Operation {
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

pub async fn until_registering(daemon: &SimulatedDaemon, name: &str) {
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

pub fn error(status: &Status) -> Error {
    Error::from_status(status).expect("a reason")
}

/// Looks for a text in every file under a directory.
pub fn not_in_files(dir: &Path, text: &str) {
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
    let wrong: [(&str, Change); 5] = [
        ("name", |request| {
            request.identity.as_mut().unwrap().name = "../web".to_owned();
        }),
        ("name", |request| request.identity = None),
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
async fn run_27_dmn_43_a_daemon_that_is_killed_while_registering_leaves_a_runner_to_repair() {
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

mod command {
    use fartlek_api::simulation::v1::GithubFault;
    use insta::assert_snapshot;
    use serde_json::Value;

    use super::*;
    use crate::harness::Shown;

    const APP: &str = "pretend-person/app";

    fn json(daemon: &SimulatedDaemon, args: &[&str]) -> Value {
        let shown = daemon.run(&[args, &["--json"]].concat());
        serde_json::from_str(&shown.stdout).expect("one JSON document")
    }

    /// The names of the runners, and the state of each. One that starts is idle soon after, so
    /// both are `running` here.
    fn listed(daemon: &SimulatedDaemon) -> Vec<(String, String)> {
        let runners = json(daemon, &["ls"])["runners"].take();
        let text = |runner: &Value, field: &str| runner[field].as_str().unwrap_or("").to_owned();
        let runners = runners.as_array().expect("runners").iter();
        runners
            .map(|runner| {
                let state = text(runner, "state");
                let runs = ["starting", "idle"].contains(&&*state);
                let state = if runs { "running".to_owned() } else { state };
                (text(runner, "name"), state)
            })
            .collect()
    }

    /// Checks that registering failed and that the download was undone, and leaves out the steps.
    fn undone(shown: Shown) -> Shown {
        let text = shown.to_string();
        for end in [
            "  ✗ Register it with GitHub (failed, undone)\n",
            "  ↺ Download and unpack GitHub's runner (undone)\n",
        ] {
            assert!(text.contains(end), "{text}");
        }
        shown.without_steps()
    }

    fn all(state: &str, names: &[&str]) -> Vec<(String, String)> {
        let entry = |name: &&str| ((*name).to_owned(), state.to_owned());
        names.iter().map(entry).collect()
    }

    #[test]
    fn cli_40_cli_50_add_shows_each_step_and_names_the_runner_after_the_repository() {
        let daemon = SimulatedDaemon::start_with_account();
        assert_snapshot!(daemon.run(&["add", APP]).without_starts());
        assert_eq!(listed(&daemon), all("running", &["app"]));
        assert_eq!(daemon.run(&["stop", "app", "--now"]).code, 0);
        let shown = daemon.run(&["add", APP, "--stopped"]);
        assert!(!shown.stderr.contains("service"), "{shown}");
        assert_eq!(listed(&daemon), all("stopped", &["app", "app-2"]));
    }

    #[tokio::test]
    async fn cli_50_cli_51_adding_again_adds_more_and_replaces_none() {
        let daemon = SimulatedDaemon::start_with_account();
        for _ in 0..3 {
            assert_eq!(daemon.run(&["add", APP]).code, 0);
        }
        assert_eq!(listed(&daemon), all("running", &["app", "app-2", "app-3"]));
        let known = daemon.github().runners(&app()).await.unwrap();
        assert_eq!(known.len(), 3);
        for name in ["app", "app-2", "app-3"] {
            assert_eq!(runner(&daemon, name).await.unwrap().registrations, 1);
        }
    }

    /// Another machine has a runner for the repository already.
    #[tokio::test]
    async fn cli_50_a_name_that_only_github_knows_is_taken_too() {
        let daemon = SimulatedDaemon::start_with_account();
        daemon.add_github_runner(APP, "app").await;
        assert_eq!(daemon.run(&["add", APP]).code, 0);
        assert_eq!(listed(&daemon), all("running", &["app-2"]));
        // Whoever wants to take it over gets that name.
        assert_eq!(daemon.run(&["add", APP, "--replace", "--yes"]).code, 0);
        assert_eq!(listed(&daemon), all("running", &["app", "app-2"]));
    }

    #[tokio::test]
    async fn run_4_run_26_what_was_asked_for_reaches_the_runner_and_github() {
        let daemon = SimulatedDaemon::start_with_account();
        let shown = daemon.run(&[
            "add",
            "Pretend-Person/APP",
            "--name=mini",
            "--account=ci",
            "--labels=xcode,gpu",
            "--labels=fast",
            "--env=A=1=2",
            "--env=B=",
        ]);
        assert_eq!(shown.code, 0, "{shown}");
        let mini = json(&daemon, &["status", "mini"])["runners"][0].take();
        // In GitHub's spelling.
        assert_eq!(mini["target"], APP);
        assert_eq!(mini["account"], "ci");
        assert_eq!(mini["run"], "running");
        assert_eq!(mini["labels"], serde_json::json!(["fast", "gpu", "xcode"]));
        assert_eq!(mini["env"], serde_json::json!({ "A": "1=2", "B": "" }));
        let known = daemon.github().runners(&app()).await.unwrap();
        let labels = known[0].labels.iter().filter(|label| label.custom);
        let labels: Vec<_> = labels.map(|label| &*label.name).collect();
        // GitHub knows the runner by its mark, which `status` shows, and which stays.
        let mark = mini["mark"].as_str().unwrap();
        assert!(Mark::parse(mark).is_some(), "{mark}");
        assert_eq!(labels, ["fast", "gpu", "xcode", mark]);
        let shown = daemon.run(&["status", "mini"]).stdout;
        assert!(shown.contains(mark), "{shown}");
        assert_eq!(daemon.run(&["stop", "mini"]).code, 0);
        assert_eq!(
            json(&daemon, &["status", "mini"])["runners"][0]["mark"],
            mark
        );

        let second = daemon.run(&["add", APP, "--stopped"]);
        assert_eq!(second.code, 0, "{second}");
        let app = json(&daemon, &["status", "app"])["runners"][0].take();
        assert_ne!(app["mark"], mark);
    }

    #[tokio::test]
    async fn run_22_run_23_what_github_refuses_is_said_and_stays_visible() {
        let daemon = SimulatedDaemon::start_with_account();
        daemon.break_github(REGISTER, GithubFault::Hide).await;
        assert_snapshot!("refused", undone(daemon.run(&["add", APP])));
        let status = daemon.run(&["status", "app"]).stdout;
        let why = "app has failed, because GitHub's runner could not register with \
                   pretend-person/app: Response status code does not indicate success: 404. To \
                   register it again, run `fartlek repair app`.";
        assert!(status.contains(why), "{status}");
        let runners = daemon.dir().join("state/data/runners");
        assert_eq!(fs::read_dir(runners).unwrap().count(), 0);
        assert_eq!(daemon.github().runners(&app()).await.unwrap(), []);
    }

    #[tokio::test]
    async fn run_22_a_name_that_github_has_needs_replace() {
        let daemon = SimulatedDaemon::start_with_account();
        for name in ["mini", "maxi"] {
            daemon.add_github_runner(APP, name).await;
        }
        assert_snapshot!(
            "name_taken",
            undone(daemon.run(&["add", APP, "--name", "mini"]))
        );
        let shown = daemon.run(&["add", APP, "--name", "maxi", "--replace", "--yes"]);
        assert_eq!(shown.code, 0, "{shown}");
        assert_eq!(daemon.github().runners(&app()).await.unwrap().len(), 2);
        // What this machine has is never replaced (CLI-51).
        let taken = daemon.run(&["add", APP, "--name", "maxi", "--replace", "--yes"]);
        assert_eq!(taken.code, 2, "{taken}");
        assert!(taken.stderr.contains("already has a runner called `maxi`"));
    }

    #[tokio::test]
    async fn cli_20_cli_21_a_name_is_taken_over_only_after_a_yes() {
        let daemon = SimulatedDaemon::start_with_account();
        daemon.add_github_runner(APP, "mini").await;
        let add = ["add", APP, "--name", "mini", "--replace"];
        assert_eq!(daemon.run(&add).code, 7);
        assert_snapshot!("cli_20_no", daemon.command(&add).typed("n\n").run());
        assert_eq!(listed(&daemon), []);
        assert_eq!(daemon.command(&add).typed("y\n").run().code, 0);
        assert_eq!(listed(&daemon), all("running", &["mini"]));
        // Without anything to replace, nobody is asked.
        let other = daemon.run(&["add", APP, "--name", "maxi", "--replace"]);
        assert_eq!(other.code, 0, "{other}");
    }

    #[tokio::test]
    async fn cli_22_add_says_what_it_would_do() {
        let daemon = SimulatedDaemon::start_with_account();
        assert_snapshot!("cli_22_add", daemon.run(&["add", APP, "--dry-run"]));
        daemon.add_github_runner(APP, "mini").await;
        let add = ["add", APP, "--name", "mini", "--stopped", "--dry-run"];
        assert_snapshot!("cli_22_name_taken", daemon.run(&add));
        let replace = daemon.run(&[&add[..], &["--replace"]].concat());
        assert_snapshot!("cli_22_replace", replace);
        assert_eq!(listed(&daemon), []);
        assert_eq!(daemon.run(&["follow", "1"]).code, 6);
    }

    /// The daemon is asked, because only it can see these.
    #[tokio::test]
    async fn cli_22_run_48_a_dry_run_reports_what_the_daemon_would_refuse() {
        let daemon = SimulatedDaemon::start_with_account();
        assert_eq!(daemon.run(&["add", APP, "--stopped"]).code, 0);
        let left = daemon.dir().join("state/data/runners/left");
        fs::create_dir(&left).unwrap();
        let add = |name, more: &[&str]| {
            let add = ["add", APP, "--name", name];
            daemon.run(&[&add[..], more].concat())
        };
        for name in ["app", "left"] {
            let refused = add(name, &["--dry-run"]);
            assert_eq!(refused.code, 2, "{refused}");
            assert_eq!(refused.stdout, "");
            // It is what the command would say.
            assert_eq!(refused.stderr, add(name, &[]).stderr);
        }
        let refused = add("left", &["--dry-run"]).stderr;
        assert!(refused.contains("belongs to no runner"), "{refused}");
        // Nobody is asked about a name that cannot be taken over.
        let refused = add("left", &["--replace"]);
        assert_eq!(refused.code, 2, "{refused}");
        fs::remove_dir(&left).unwrap();
        assert_eq!(add("left", &["--dry-run"]).code, 0);
        assert!(!left.exists());

        let ask = async |name: &str| {
            let request = CreateRunnerRequest {
                registration_token: None,
                dry_run: true,
                ..request(&daemon, name).await
            };
            create(&daemon, request).await
        };
        assert_eq!(ask("web").await.unwrap(), 0);
        assert_eq!(runner(&daemon, "web").await, None);
        assert_eq!(error(&ask("app").await.unwrap_err()).field, "name");
        daemon.remove_user("ci").await;
        let refused = ask("web").await.unwrap_err();
        assert_eq!(error(&refused).reason(), Reason::NoSuchUser);
    }

    #[test]
    fn acc_4_no_account_is_guessed() {
        let daemon = SimulatedDaemon::start();
        assert_snapshot!("no_account", daemon.run(&["add", APP]));
        daemon.adopt_ci();
        // Somebody made this one, and there is no other that could be meant.
        let only = daemon.run(&["add", APP, "--dry-run"]);
        assert_eq!(only.code, 0, "{only}");
        let added = daemon.run(&["add", APP, "--stopped"]);
        assert_eq!(added.code, 0, "{added}");
        let account = json(&daemon, &["status", "app"])["runners"][0]["account"].take();
        assert_eq!(account, "ci");
        assert_eq!(daemon.run(&["rm", "app", "--yes"]).code, 0);
        let desktop = daemon.run(&["account", "adopt", "desktop", "--user", "desktop"]);
        assert_eq!(desktop.code, 0, "{desktop}");
        assert_snapshot!("which_account", daemon.run(&["add", APP]));
        let unknown = daemon.run(&["add", APP, "--account", "dekstop"]);
        assert_eq!(unknown.code, 6, "{unknown}");
        assert!(unknown.stderr.contains("`desktop`"), "{unknown}");
        assert_eq!(listed(&daemon), []);
    }

    #[test]
    fn gh_11_gh_23_gh_35_nothing_is_started_for_a_target_that_cannot_be_used() {
        let daemon = SimulatedDaemon::start_with_account();
        for (target, code) in [
            ("pretend-person/absent", 6),
            ("someone-else/library", 4),
            ("other-org", 4),
            ("a/b/c", 2),
        ] {
            let shown = daemon.run(&["add", target]);
            assert_eq!(shown.code, code, "{shown}");
            assert!(!shown.stderr.contains("Operation"), "{shown}");
        }
        for wrong in [
            &["--name", "A B"][..],
            &["--labels", "a b"],
            &["--labels", "fartlek-mini"],
            &["--env", "GITHUB_TOKEN=hush"],
            &["--env", "hush"],
        ] {
            let shown = daemon.run(&[&["add", APP], wrong].concat());
            assert_eq!(shown.code, 2, "{shown}");
            assert!(!shown.stderr.contains("hush"), "{shown}");
        }
        let token = daemon.run(&["add", "ghp_not_a_real_token"]);
        assert_eq!(token.code, 2);
        assert!(!token.stderr.contains("ghp_"), "{}", token.stderr);
        assert_eq!(listed(&daemon), []);
        // It did not get as far as an operation.
        assert_eq!(daemon.run(&["follow", "1"]).code, 6);
    }

    #[tokio::test]
    async fn gh_4_auth_status_says_where_runners_can_be_managed() {
        let daemon = SimulatedDaemon::start_with_runners();
        let shown = daemon.run(&["add", APP, "--account", "ci"]);
        assert_eq!(shown.code, 0, "{shown}");
        assert_snapshot!(daemon.run(&["auth", "status"]));
        let targets = json(&daemon, &["auth", "status"])["targets"].take();
        let can: Vec<_> = targets.as_array().unwrap().iter().collect();
        let of = |name: &str| {
            let target = can.iter().find(|target| target["target"] == name);
            target.expect("the target")["can_manage_runners"].clone()
        };
        assert_eq!(of(APP), true);
        assert_eq!(of("acme/api"), false);
        // The pretend GitHub has no such organisation.
        assert_eq!(of("example-org"), false);

        // It gives up on GitHub after the first one that is not answered.
        daemon
            .break_github("GET /repos/{owner}/{repo}", GithubFault::RateLimit)
            .await;
        let shown = json(&daemon, &["auth", "status"]);
        for target in shown["targets"].as_array().unwrap() {
            assert_eq!(target["can_manage_runners"], Value::Null, "{target}");
        }
    }
}
