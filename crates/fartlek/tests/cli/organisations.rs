//! Runners of an organisation, which are managed as a repository's are (GH-10), on a simulated daemon in a
//! process of its own.

use std::fs;

use fartlek_api::runners::v1::RunnerState;
use fartlek_api::simulation::v1::tell_pretend_runner_request::Order;
use fartlek_api::simulation::v1::{GithubFault, LoseRegistration};
use fartlek_core::Target;
use insta::assert_snapshot;
use serde_json::Value;

use crate::harness::{Shown, SimulatedDaemon};
use crate::running::wait_for_state;

const ORG: &str = "pretend-org";
/// One of its repositories.
const WEBSITE: &str = "pretend-org/website";
const RUNNERS: &str = "GET /orgs/{org}/actions/runners";

fn succeeds(daemon: &SimulatedDaemon, args: &[&str]) -> Shown {
    let shown = daemon.run(args);
    assert_eq!(shown.code, 0, "{shown}");
    shown
}

fn status(daemon: &SimulatedDaemon, name: &str) -> Value {
    let shown = succeeds(daemon, &["status", name, "--json"]);
    let mut status: Value = serde_json::from_str(&shown.stdout).expect("one JSON document");
    status["runners"][0].take()
}

/// The number, the name and the chosen labels of each runner that GitHub has for a target.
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

/// The group that the runner on this machine says it is in.
fn group(daemon: &SimulatedDaemon, name: &str) -> Value {
    let file = daemon.dir().join("state/data/runners").join(name);
    let settings = fs::read_to_string(file.join(".runner")).expect("its settings");
    let mut settings: Value = serde_json::from_str(&settings).expect("JSON");
    settings["poolName"].take()
}

/// Has GitHub forget the runner `web`, and the runner notice.
async fn lose_web(daemon: &SimulatedDaemon) {
    wait_for_state(daemon, RunnerState::Idle).await;
    let org = Target::parse(ORG).expect("a target");
    for (id, name, _) in on_github(daemon, ORG).await {
        if name == "web" {
            let forgotten = daemon.github().forget_runner(&org, id).await;
            forgotten.expect("forgotten");
        }
    }
    let lose = Order::LoseRegistration(LoseRegistration {});
    daemon.tell("web", lose).await;
    wait_for_state(daemon, RunnerState::Failed).await;
}

#[tokio::test]
async fn gh_10_run_2_run_26_cli_50_an_organisation_s_runner_is_added() {
    let daemon = SimulatedDaemon::start_with_account();
    let mut story = vec![daemon.run(&["add", ORG, "--dry-run"]).to_string()];
    let added = daemon.run(&["add", "Pretend-ORG", "--stopped"]);
    story.push(added.without_starts().to_string());
    let grouped = ["add", ORG, "--stopped", "--name=mini", "--group=Mac minis"];
    story.push(
        daemon
            .run(&[&grouped[..], &["--dry-run"]].concat())
            .to_string(),
    );
    succeeds(&daemon, &grouped);
    assert_snapshot!("added", story.join("\n"));

    // In GitHub's spelling, and named after it.
    let org = status(&daemon, ORG);
    assert_eq!(org["target"], ORG);
    assert_eq!(org["target_kind"], "organisation");
    assert_eq!(org["group"], Value::Null);
    assert_eq!(group(&daemon, ORG), "Default");
    assert_eq!(status(&daemon, "mini")["group"], "Mac minis");
    assert_eq!(group(&daemon, "mini"), "Mac minis");
    let known = on_github(&daemon, ORG).await;
    let marks: Vec<_> = known.iter().map(|(_, _, labels)| labels.clone()).collect();
    let mark = |name| vec![status(&daemon, name)["mark"].as_str().unwrap().to_owned()];
    assert_eq!(marks, [mark(ORG), mark("mini")]);
    assert_eq!(on_github(&daemon, WEBSITE).await, []);

    // Each listing says which of them is an organisation.
    succeeds(&daemon, &["account", "create", "own"]);
    succeeds(&daemon, &["add", WEBSITE, "--stopped", "--account=own"]);
    for args in [&["ls"][..], &["status", "mini"], &["auth", "status"]] {
        let shown = succeeds(&daemon, args).stdout;
        assert!(shown.contains("pretend-org (org)"), "{shown}");
    }
    let shown = succeeds(&daemon, &["ls"]).stdout;
    let website = shown.lines().find(|line| line.contains(WEBSITE));
    assert!(!website.unwrap().contains("(org)"), "{shown}");
}

#[test]
fn gh_10_org_and_repo_say_which_it_is() {
    let daemon = SimulatedDaemon::start_with_account();
    for (args, code) in [
        (&["--org", ORG][..], 0),
        (&[ORG, "--org"], 0),
        (&["--repo", WEBSITE], 0),
        (&["--org", WEBSITE], 2),
        (&["--repo", ORG], 2),
        (&["--repo", "--org", ORG], 2),
    ] {
        let shown = daemon.run(&[&["add", "--dry-run"], args].concat());
        assert_eq!(shown.code, code, "{shown}");
    }
}

#[tokio::test]
async fn run_2_run_23_a_group_that_cannot_be_is_refused() {
    let daemon = SimulatedDaemon::start_with_account();
    let add = |target, group| {
        let args = ["add", target, "--name=web", "--group", group];
        daemon.run(&args)
    };
    let repository = add(WEBSITE, "Mac minis");
    assert_eq!(repository.code, 2, "{repository}");
    assert_eq!(add(ORG, " ").code, 2);
    assert_eq!(daemon.run(&["follow", "1"]).code, 6, "nothing was started");
    // Only GitHub's runner can find out that there is none, when it registers.
    let absent = add(ORG, "Mac maxis");
    let story = [repository, absent].map(|shown| shown.without_starts().to_string());
    assert_snapshot!(story.join("\n"));
    assert_eq!(on_github(&daemon, ORG).await, []);
    assert_eq!(status(&daemon, "web")["reason"], "registration-refused");
    succeeds(&daemon, &["rm", "web", "--yes"]);
}

/// Every message says what the organisation needs, and nothing is started.
#[tokio::test]
async fn gh_11_gh_31_gh_34_gh_35_an_organisation_that_cannot_be_managed_is_refused_first() {
    let daemon = SimulatedDaemon::start_with_account();
    let mut story = vec![];
    let mut refused = |target: &str, code: i32| {
        let shown = daemon.run(&["add", target]);
        assert_eq!(shown.code, code, "{shown}");
        assert!(
            shown.stderr.contains("an owner of the organisation"),
            "{shown}"
        );
        story.push(shown.to_string());
    };
    refused("other-org", 4);
    refused("absent-org", 6);
    for fault in [
        GithubFault::LackScope,
        GithubFault::Refuse,
        GithubFault::Hide,
    ] {
        daemon.break_github(RUNNERS, fault).await;
        refused(ORG, 4);
    }
    assert_snapshot!(story.join("\n"));
    assert_eq!(daemon.run(&["follow", "1"]).code, 6);
}

#[tokio::test]
async fn run_94_run_95_run_96_rm_removes_an_organisation_s_runner_and_nobody_else_s() {
    let daemon = SimulatedDaemon::start_with_account();
    // The organisation's repository has another by the same name.
    daemon.add_github_runner(WEBSITE, "web").await;
    let add = ["add", ORG, "--name", "web"];
    succeeds(&daemon, &add);
    wait_for_state(&daemon, RunnerState::Idle).await;
    daemon.tell("web", Order::StartJob("build".into())).await;
    wait_for_state(&daemon, RunnerState::Busy).await;
    assert_eq!(daemon.run(&["rm", "web", "--yes"]).code, 7);
    assert_eq!(on_github(&daemon, ORG).await.len(), 1);
    succeeds(&daemon, &["rm", "web", "--now", "--yes"]);
    assert_eq!(on_github(&daemon, ORG).await, []);
    assert_eq!(on_github(&daemon, WEBSITE).await.len(), 1);

    // Something else has the name in the organisation by now.
    succeeds(&daemon, &add);
    lose_web(&daemon).await;
    daemon.add_github_runner(ORG, "web").await;
    let theirs = on_github(&daemon, ORG).await;
    let removed = succeeds(&daemon, &["rm", "web", "--yes"]);
    let page = "https://github.com/organizations/pretend-org/settings/actions/runners";
    let left = "GitHub still lists a runner called `web` for pretend-org.";
    for text in [page, left] {
        assert!(removed.stderr.contains(text), "{removed}");
    }
    assert_eq!(on_github(&daemon, ORG).await, theirs);

    succeeds(&daemon, &["add", ORG, "--name", "mini", "--stopped"]);
    let local = succeeds(&daemon, &["rm", "mini", "--local", "--yes"]);
    assert!(local.stderr.contains(page), "{local}");
    assert_eq!(on_github(&daemon, ORG).await.len(), 2);
}

#[tokio::test]
async fn run_2_run_28_repair_registers_an_organisation_s_runner_again_in_its_group() {
    let daemon = SimulatedDaemon::start_with_account();
    succeeds(&daemon, &["add", ORG, "--name=web", "--group=Mac minis"]);
    let mark = status(&daemon, "web")["mark"].take();
    lose_web(&daemon).await;
    succeeds(&daemon, &["repair", "web", "--yes"]);
    assert_eq!(group(&daemon, "web"), "Mac minis");
    let known = on_github(&daemon, ORG).await;
    assert_eq!(known.len(), 1);
    assert_eq!(known[0].2, [mark.as_str().unwrap()]);

    lose_web(&daemon).await;
    daemon.add_github_runner(ORG, "web").await;
    let theirs = on_github(&daemon, ORG).await;
    let refused = daemon.run(&["repair", "web", "--yes"]);
    assert_eq!(refused.code, 7, "{refused}");
    assert_eq!(on_github(&daemon, ORG).await, theirs);
    succeeds(&daemon, &["repair", "web", "--replace", "--yes"]);
    assert_eq!(on_github(&daemon, ORG).await[0].2, [mark.as_str().unwrap()]);
    assert_eq!(group(&daemon, "web"), "Mac minis");
}

#[test]
fn acc_44_an_organisation_and_its_repository_are_two_targets() {
    let daemon = SimulatedDaemon::start_with_account();
    succeeds(&daemon, &["add", ORG, "--stopped"]);
    let shown = succeeds(&daemon, &["add", WEBSITE, "--stopped"]);
    let warning = "has a runner that is not for pretend-org/website: `pretend-org`";
    assert!(shown.stderr.contains(warning), "{shown}");
    let shown = succeeds(&daemon, &["status"]).stdout;
    assert!(shown.contains("ACC-44: The account `ci`"), "{shown}");
}
