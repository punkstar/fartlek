//! `fartlek label` (RUN-3), on a simulated daemon in a process of its own. A runner's labels are on
//! GitHub and in the daemon's record, and its mark (RUN-26) is on GitHub whatever happens to them.

use fartlek_api::daemon::v1::Reason;
use fartlek_api::runners::v1::RunnerState;
use fartlek_api::runners::v1::runners_service_client::RunnersServiceClient;
use fartlek_api::runners::v1::{SetRunnerLabelsRequest, SetRunnerLabelsResponse};
use fartlek_api::simulation::v1::tell_pretend_runner_request::Order;
use fartlek_api::simulation::v1::{GithubFault, LoseRegistration};
use fartlek_core::Target;
use insta::assert_snapshot;
use serde_json::Value;
use tonic::Status;

use crate::adding::{error, runner};
use crate::harness::{Shown, SimulatedDaemon};
use crate::running::wait_for_state;

const APP: &str = "pretend-person/app";
const ORG: &str = "pretend-org";
const SET_LABELS: &str = "PUT /repos/{owner}/{repo}/actions/runners/{id}/labels";

fn succeeds(daemon: &SimulatedDaemon, args: &[&str]) -> Shown {
    let shown = daemon.run(args);
    assert_eq!(shown.code, 0, "{shown}");
    shown
}

/// The number of each runner that GitHub has for a target, and the labels that were chosen for it.
async fn on_github(daemon: &SimulatedDaemon, target: &str) -> Vec<(u64, String, Vec<String>)> {
    let target = Target::parse(target).expect("a target");
    let known = daemon.github().runners(&target).await.expect("the runners");
    let known = known.into_iter().map(|runner| {
        let labels = runner.labels.into_iter().filter(|label| label.custom);
        let labels = labels.map(|label| label.name).collect();
        (runner.id, runner.name, labels)
    });
    known.collect()
}

/// The labels that the daemon has recorded.
async fn recorded(daemon: &SimulatedDaemon, name: &str) -> Vec<String> {
    let runner = runner(daemon, name).await.expect("a runner");
    runner.settings.expect("settings").labels
}

async fn mark(daemon: &SimulatedDaemon, name: &str) -> String {
    runner(daemon, name).await.expect("a runner").mark
}

/// Both places have these labels, and GitHub has the mark as well.
async fn assert_labels(daemon: &SimulatedDaemon, target: &str, name: &str, labels: &[&str]) {
    assert_eq!(recorded(daemon, name).await, labels, "{name}");
    let known = on_github(daemon, target).await;
    let known = known.into_iter().find(|(_, known, _)| known == name);
    let (_, _, mut on_github) = known.expect("it is on GitHub");
    let mut expected: Vec<_> = labels.iter().map(ToString::to_string).collect();
    expected.push(mark(daemon, name).await);
    expected.sort();
    on_github.sort();
    assert_eq!(on_github, expected, "{name}");
}

#[tokio::test]
async fn run_3_run_26_the_labels_change_and_the_mark_stays() {
    let daemon = SimulatedDaemon::start_with_account();
    for target in [APP, ORG] {
        let name = if target == ORG { "mini" } else { "web" };
        let add = ["add", target, "--name", name, "--labels=xcode", "--stopped"];
        succeeds(&daemon, &add);
        assert_labels(&daemon, target, name, &["xcode"]).await;
        let before = on_github(&daemon, target).await[0].0;
        for (args, labels) in [
            (&["--labels", "gpu,ios"][..], &["gpu", "ios"][..]),
            // Again, and in another order.
            (&["--labels", "ios", "--labels", "gpu,gpu"], &["gpu", "ios"]),
            (&["--labels", "m4"], &["m4"]),
            (&["--clear"], &[]),
            (&["--clear"], &[]),
            (&["--labels", "xcode"], &["xcode"]),
        ] {
            succeeds(&daemon, &[&["label", name], args].concat());
            assert_labels(&daemon, target, name, labels).await;
        }
        // It is the same registration.
        assert_eq!(on_github(&daemon, target).await[0].0, before);
        let registrations = runner(&daemon, name).await.unwrap().registrations;
        assert_eq!(registrations, 1);
        // And Fartlek still knows it for its own.
        let shown = succeeds(&daemon, &["rm", name, "--yes"]);
        assert!(!shown.stderr.contains("left alone"), "{shown}");
        assert_eq!(on_github(&daemon, target).await, []);
    }
}

#[tokio::test]
async fn run_3_cli_2_cli_22_label_says_what_it_does() {
    let daemon = SimulatedDaemon::start_with_account();
    succeeds(&daemon, &["add", APP, "--name=web", "--stopped"]);
    succeeds(&daemon, &["add", APP, "--name=api", "--stopped"]);
    let set = ["label", "web", "api", "--labels", "gpu,xcode"];
    let mut story = vec![daemon.run(&[&set[..], &["--dry-run"]].concat())];
    assert_labels(&daemon, APP, "web", &[]).await;
    story.push(daemon.run(&set));
    story.push(daemon.run(&["label", "web", "--clear"]));
    story.push(daemon.run(&["label", "web"]));
    let story: Vec<_> = story.iter().map(ToString::to_string).collect();
    assert_snapshot!(story.join("\n"));

    let shown = succeeds(&daemon, &["label", "web", "--labels=m4", "--json"]);
    let json: Value = serde_json::from_str(&shown.stdout).expect("one JSON document");
    assert_eq!(json["runners"][0]["name"], "web");
    assert_eq!(json["runners"][0]["labels"], serde_json::json!(["m4"]));
}

#[tokio::test]
async fn run_4_run_26_dmn_31_a_label_that_cannot_be_is_refused_and_changes_nothing() {
    let daemon = SimulatedDaemon::start_with_account();
    let add = [
        "add",
        APP,
        "--name=web",
        "--labels=xcode",
        "--env=A=1",
        "--stopped",
    ];
    succeeds(&daemon, &add);
    for label in [
        "fartlek-0123456789abcdef",
        "fartlek-",
        "FARTLEK-x",
        "Fartlek-0123456789ABCDEF",
        "a b",
        "",
    ] {
        let shown = daemon.run(&["label", "web", "--labels", &format!("fine,{label}")]);
        assert_eq!(shown.code, 2, "{shown}");
        let wrong = set_labels(&daemon, "web", &["fine", label], 1).await;
        assert_eq!(error(&wrong.unwrap_err()).field, "labels");
    }
    // A mistyped name stops it before the first one is changed.
    let shown = daemon.run(&["label", "web", "wbe", "--labels=fine"]);
    assert_eq!(shown.code, 6, "{shown}");
    // GitHub refuses, so nothing is recorded.
    daemon.break_github(SET_LABELS, GithubFault::Refuse).await;
    let shown = daemon.run(&["label", "web", "--labels=fine"]);
    assert_eq!(shown.code, 4, "{shown}");
    assert_labels(&daemon, APP, "web", &["xcode"]).await;
}

async fn set_labels(
    daemon: &SimulatedDaemon,
    name: &str,
    labels: &[&str],
    registrations: u32,
) -> Result<SetRunnerLabelsResponse, Status> {
    let mut client = RunnersServiceClient::new(daemon.connect().await);
    let request = SetRunnerLabelsRequest {
        name: name.to_owned(),
        labels: labels.iter().map(ToString::to_string).collect(),
        registrations,
        dry_run: false,
    };
    Ok(client.set_runner_labels(request).await?.into_inner())
}

/// It is recorded what one registration has, and by now there is another, which has what was recorded
/// when it was made.
#[tokio::test]
async fn run_3_run_68_labels_of_an_earlier_registration_are_not_recorded() {
    let daemon = SimulatedDaemon::start_with_account();
    succeeds(&daemon, &["add", APP, "--name=web", "--stopped"]);
    let stale = set_labels(&daemon, "web", &["gpu"], 0).await.unwrap_err();
    assert_eq!(error(&stale).reason(), Reason::RunnerChanged);
    assert_eq!(recorded(&daemon, "web").await, <[String; 0]>::default());
    set_labels(&daemon, "web", &["gpu"], 1).await.unwrap();
    assert_eq!(recorded(&daemon, "web").await, ["gpu"]);
    let absent = set_labels(&daemon, "absent", &[], 0).await.unwrap_err();
    assert_eq!(error(&absent).reason(), Reason::NoSuchRunner);
}

/// Something else begins to change `web` right after GitHub was asked, so GitHub has the new labels
/// and the record does not. The same command puts that right.
#[tokio::test]
async fn run_3_run_26_cli_15_what_was_done_by_half_is_finished_by_doing_it_again() {
    let daemon = SimulatedDaemon::start_with_account();
    succeeds(&daemon, &["add", APP, "--name=web", "--labels=xcode"]);
    succeeds(&daemon, &["add", APP, "--name=api", "--stopped"]);
    wait_for_state(&daemon, RunnerState::Idle).await;
    daemon.tell("web", Order::StartJob("build".into())).await;
    wait_for_state(&daemon, RunnerState::Busy).await;

    daemon.break_github(SET_LABELS, GithubFault::Hold).await;
    let label = ["label", "web", "api", "--labels", "gpu"];
    let verbose = [&label[..], &["--verbose"]].concat();
    let halfway = daemon.command(&verbose).start();
    halfway.wait_for_note("Giving `web` its labels on GitHub.");
    // It waits for the job, and nothing else can change the runner meanwhile.
    succeeds(&daemon, &["stop", "web", "--no-wait"]);
    daemon
        .break_github(SET_LABELS, GithubFault::Unspecified)
        .await;
    let halfway = halfway.finish();
    assert_eq!(halfway.code, 5, "{halfway}");
    let advice = "GitHub has the new labels already, and Fartlek has not recorded them. Running \
                  the command again puts that right.";
    assert!(halfway.stderr.contains(advice), "{halfway}");
    assert_labels(&daemon, APP, "api", &["gpu"]).await;
    assert_eq!(recorded(&daemon, "web").await, ["xcode"]);
    let on_github = on_github(&daemon, APP).await;
    let web = on_github.iter().find(|(_, name, _)| name == "web").unwrap();
    let mark = mark(&daemon, "web").await;
    assert!(web.2.contains(&"gpu".to_owned()) && web.2.contains(&mark));

    // As long as that goes on, it is refused before GitHub is asked for anything.
    let other = daemon.run(&["label", "api", "web", "--labels=ios"]);
    assert_eq!(other.code, 1, "{other}");
    assert_labels(&daemon, APP, "api", &["gpu"]).await;

    succeeds(&daemon, &["stop", "web", "--now"]);
    succeeds(&daemon, &label);
    assert_labels(&daemon, APP, "web", &["gpu"]).await;
}

#[tokio::test]
async fn run_3_run_96_labels_of_a_runner_that_github_does_not_list_wait_for_its_repair() {
    let daemon = SimulatedDaemon::start_with_account();
    succeeds(&daemon, &["add", APP, "--name=web"]);
    wait_for_state(&daemon, RunnerState::Idle).await;
    let app = Target::parse(APP).unwrap();
    let id = on_github(&daemon, APP).await[0].0;
    daemon.github().forget_runner(&app, id).await.unwrap();
    let lose = Order::LoseRegistration(LoseRegistration {});
    daemon.tell("web", lose).await;
    wait_for_state(&daemon, RunnerState::Failed).await;

    let mut story = vec![daemon.run(&["label", "web", "--labels=gpu", "--dry-run"])];
    story.push(daemon.run(&["label", "web", "--labels=gpu"]));
    assert_eq!(recorded(&daemon, "web").await, ["gpu"]);
    daemon.add_github_runner(APP, "web").await;
    let theirs = on_github(&daemon, APP).await;
    story.push(daemon.run(&["label", "web", "--labels=ios"]));
    assert_eq!(on_github(&daemon, APP).await, theirs);
    let story: Vec<_> = story.iter().map(ToString::to_string).collect();
    assert_snapshot!(story.join("\n"));

    succeeds(&daemon, &["repair", "web", "--replace", "--yes"]);
    assert_labels(&daemon, APP, "web", &["ios"]).await;
}
