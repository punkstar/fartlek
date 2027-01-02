//! What the daemon finds wrong with a pretend machine, on which something has been put wrong
//! (ACC-43 to ACC-46).

use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;

use fartlek_api::daemon::v1::about::Kind;
use fartlek_api::daemon::v1::daemon_service_client::DaemonServiceClient;
use fartlek_api::daemon::v1::{About, Finding, ListFindingsRequest};

use fartlek_api::runners::v1::RunnerState;
use fartlek_api::simulation::v1::GithubFault;
use fartlek_api::simulation::v1::tell_pretend_runner_request::Order;
use insta::assert_snapshot;
use serde_json::{Value, json};

use crate::adding::app;
use crate::harness::SimulatedDaemon;
use crate::running::{add_web, wait_for_state};

/// Everything that the daemon finds.
async fn findings(daemon: &SimulatedDaemon) -> Vec<Finding> {
    let mut client = DaemonServiceClient::new(daemon.connect().await);
    let answer = client.list_findings(ListFindingsRequest {}).await;
    let answer = answer.expect("an answer").into_inner();
    assert_eq!(answer.unchecked, []);
    answer.findings
}

fn about(kinds: impl IntoIterator<Item = Kind>) -> Vec<About> {
    let kinds = kinds.into_iter();
    kinds.map(|kind| About { kind: Some(kind) }).collect()
}

#[tokio::test]
async fn acc_43_acc_44_acc_45_findings_come_and_go_with_what_is_wrong() {
    let daemon = SimulatedDaemon::start_with_account();
    add_web(&daemon).await;
    assert_eq!(findings(&daemon).await, []);

    daemon.set_user("ci", true, false).await;
    daemon.set_user("boss", true, false).await;
    let home = daemon.dir().join("homes/boss");
    fs::create_dir_all(&home).unwrap();
    fs::set_permissions(&home, Permissions::from_mode(0o755)).unwrap();
    let found = findings(&daemon).await;
    let [rights, home_of] = &found[..] else {
        panic!("{found:?}");
    };
    assert_eq!((&*rights.rule, &*home_of.rule), ("ACC-43", "ACC-43"));
    let [ci, web] = [Kind::Account("ci".into()), Kind::Runner("web".into())];
    assert_eq!(rights.about, about([ci.clone(), web.clone()]));
    assert_eq!(rights.command, "", "it takes more than one");
    assert_eq!(home_of.about, about([Kind::User("boss".into())]));
    assert!(home_of.command.starts_with("chmod o-rwx "), "{home_of:?}");
    fs::set_permissions(&home, Permissions::from_mode(0o700)).unwrap();
    daemon.set_user("ci", false, false).await;
    assert_eq!(findings(&daemon).await, []);

    let other = ["add", "pretend-org/website", "--name", "site", "--stopped"];
    assert_eq!(daemon.run(&other).code, 0);
    let found = findings(&daemon).await;
    assert_eq!((found.len(), &*found[0].rule), (1, "ACC-44"));
    let site = Kind::Runner("site".into());
    assert_eq!(found[0].about, about([ci.clone(), site, web.clone()]));
    let removed = daemon.run(&["rm", "site", "--yes"]);
    assert_eq!(removed.code, 0, "{removed}");
    assert_eq!(findings(&daemon).await, []);

    // The user is made again, and gets another id.
    daemon.remove_user("ci").await;
    daemon.set_user("ci", false, false).await;
    let found = findings(&daemon).await;
    assert_eq!((found.len(), &*found[0].rule), (1, "ACC-45"));
    assert_eq!(found[0].about, about([web, ci]));
    assert_eq!(found[0].command, "fartlek repair web");
}

/// From the fault to a runner that runs again, with the command that the finding names and no other.
#[tokio::test]
async fn acc_45_run_49_the_command_of_the_finding_brings_the_runner_back() {
    for job in [None, Some("build")] {
        let daemon = SimulatedDaemon::start_with_account();
        add_web(&daemon).await;
        let github = daemon.github();
        let before = github.runners(&app()).await.unwrap();
        // A pretend runner works in a directory that is not its own, as a real one goes on that had
        // entered it before. So nothing has failed.
        daemon.remove_user("ci").await;
        daemon.set_user("ci", false, false).await;
        wait_for_state(&daemon, RunnerState::Idle).await;
        if let Some(job) = job {
            daemon.tell("web", Order::StartJob(job.to_owned())).await;
            wait_for_state(&daemon, RunnerState::Busy).await;
        }
        let found = findings(&daemon).await;
        assert_eq!((found.len(), &*found[0].rule), (1, "ACC-45"));
        let command = &found[0].command;
        assert!(found[0].next.contains(&format!("`{command}`")));

        let args: Vec<_> = command.split(' ').skip(1).collect();
        let expected = match job {
            None => &["repair", "web"][..],
            Some(_) => &["repair", "web", "--now"],
        };
        assert_eq!(args, expected);
        if job.is_some() {
            let refused = daemon.run(&["repair", "web", "--yes"]);
            assert_snapshot!("run_49_busy", refused);
            assert_eq!(github.runners(&app()).await.unwrap(), before);
            let dry_run = daemon.run(&["repair", "web", "--now", "--dry-run"]);
            assert_snapshot!("run_49_busy_dry_run", dry_run);
            wait_for_state(&daemon, RunnerState::Busy).await;
        }
        let repaired = daemon.command(&args).typed("y\n").run();
        assert_eq!(repaired.code, 0, "{repaired}");
        wait_for_state(&daemon, RunnerState::Idle).await;
        assert_eq!(findings(&daemon).await, []);
        let after = github.runners(&app()).await.unwrap();
        assert!(after.len() == 1 && after[0].id != before[0].id);
        // It does what it is told.
        daemon.tell("web", Order::StartJob("last".into())).await;
        wait_for_state(&daemon, RunnerState::Busy).await;
        let again = daemon.run(&["repair", "web", "--now", "--yes"]);
        assert_eq!(again.code, 1, "nothing is wrong with it: {again}");
    }
}

/// It was stopped to be repaired, and then GitHub did not answer. Whoever goes on from there has
/// everything that is needed.
#[tokio::test]
async fn run_49_a_repair_that_stops_halfway_says_how_to_go_on() {
    let daemon = SimulatedDaemon::start_with_account();
    add_web(&daemon).await;
    daemon.remove_user("ci").await;
    daemon.set_user("ci", false, false).await;
    wait_for_state(&daemon, RunnerState::Idle).await;
    daemon.tell("web", Order::StartJob("build".into())).await;
    wait_for_state(&daemon, RunnerState::Busy).await;
    let token = "POST /repos/{owner}/{repo}/actions/runners/registration-token";
    daemon.break_github(token, GithubFault::Fail).await;
    let repair = ["repair", "web", "--now", "--yes"];
    let failed = daemon.run(&repair);
    assert_eq!(failed.code, 1, "{failed}");
    for command in ["`fartlek repair web`", "`fartlek start web`"] {
        assert!(failed.stderr.contains(command), "{failed}");
    }
    daemon.break_github(token, GithubFault::Unspecified).await;
    assert_eq!(daemon.run(&["repair", "web", "--yes"]).code, 0);
    wait_for_state(&daemon, RunnerState::Stopped).await;
    assert_eq!(daemon.run(&["start", "web"]).code, 0);
    wait_for_state(&daemon, RunnerState::Idle).await;
}

/// It is a warning: the runner is added, and also shown when it only would be.
#[tokio::test]
async fn acc_44_add_warns_when_the_account_has_a_runner_for_another_target() {
    let daemon = SimulatedDaemon::start_with_account();
    let add = |target: &str, more: &[&str]| {
        let args = [&["add", target, "--stopped", "--account", "ci"], more].concat();
        let shown = daemon.run(&args);
        assert_eq!(shown.code, 0, "{shown}");
        shown.stderr
    };
    let warns = |stderr: &str| stderr.contains("warning: The account `ci` already has");
    for _ in 0..2 {
        assert!(!warns(&add("pretend-person/app", &[])));
    }
    let only_shown = add("pretend-org/website", &["--dry-run"]);
    assert_snapshot!("acc_44_add_warning", only_shown);
    let added = add("pretend-org/website", &["--name", "website"]);
    assert!(added.starts_with(&only_shown), "{added}");
    // One account for each keeps them apart.
    let adopt = ["account", "adopt", "own", "--user", "desktop"];
    assert_eq!(daemon.run(&adopt).code, 0);
    let apart = [
        "add",
        "pretend-org/website",
        "--stopped",
        "--account",
        "own",
    ];
    let apart = daemon.run(&apart);
    assert_eq!(apart.code, 0, "{apart}");
    assert!(!apart.stderr.contains("warning:"), "{apart}");
}

#[tokio::test]
async fn acc_43_acc_44_cli_10_doctor_shows_what_was_found_and_status_that_there_is_something() {
    let daemon = SimulatedDaemon::start_with_account();
    let status = || -> Value {
        let shown = daemon.run(&["status", "--json"]);
        serde_json::from_str(&shown.stdout).expect("one JSON document")
    };
    for target in ["pretend-person/app", "pretend-org/website"] {
        assert_eq!(status()["findings"], json!([]));
        assert_eq!(daemon.run(&["add", target, "--stopped"]).code, 0);
    }
    assert_snapshot!("acc_44_status", daemon.run(&["status"]));
    assert_snapshot!("acc_44_doctor", daemon.run(&["doctor"]));
    let shown = status();
    let finding = &shown["findings"][0];
    assert_eq!(finding["rule"], "ACC-44");
    assert_eq!(finding["command"], Value::Null);
    let ci = json!({ "kind": "account", "name": "ci" });
    assert_eq!(finding["about"][0], ci);
    assert_eq!(shown["unchecked"], json!([]));

    // An administrator's home that is a link could lead anywhere.
    daemon.set_user("boss", true, false).await;
    fs::create_dir_all(daemon.dir().join("homes")).unwrap();
    std::os::unix::fs::symlink("/", daemon.dir().join("homes/boss")).unwrap();
    assert_eq!(status()["unchecked"][0]["rules"], json!(["ACC-43"]));
    let page = daemon.run(&["doctor"]).stdout;
    let says = "ACC-43: This could not be checked. Nobody knows who can read the home of `boss`";
    assert!(page.contains(says), "{page}");
}

/// What the findings about a shared account say is done as it is written, for a runner that needs its desktop
/// and for one that does not.
#[tokio::test]
async fn acc_47_what_a_finding_says_of_a_runner_with_a_desktop_can_be_done() {
    let daemon = SimulatedDaemon::start_with_account();
    let succeeds = |args: &[&str]| {
        let shown = daemon.run(args);
        assert_eq!(shown.code, 0, "{shown}");
        shown
    };
    for (target, name) in [
        ("pretend-person/app", "app"),
        ("pretend-org/website", "site"),
    ] {
        let add = ["add", target, "--name", name, "--gui", "--stopped"];
        if name == "site" {
            let would = succeeds(&[&add[..], &["--dry-run"]].concat());
            assert_snapshot!("acc_47_add_warning", would.stderr);
        }
        succeeds(&add);
    }
    let found = findings(&daemon).await;
    let shared = found.iter().find(|finding| finding.rule == "ACC-44");
    assert_snapshot!("acc_47_next", shared.expect("a finding").next);
    let is_shared = async || {
        let found = findings(&daemon).await;
        found.iter().any(|finding| finding.rule == "ACC-44")
    };

    // It needs no desktop.
    succeeds(&["rm", "site", "--yes"]);
    succeeds(&["account", "create", "own"]);
    let add = ["add", "pretend-org/website", "--name", "site", "--stopped"];
    let moved = succeeds(&[&add[..], &["--account", "own"]].concat());
    assert!(!moved.stderr.contains("warning:"), "{moved}");
    assert!(!is_shared().await);

    // It needs one.
    succeeds(&["rm", "site", "--yes"]);
    succeeds(&["account", "adopt", "second", "--user", "desktop"]);
    succeeds(&[&add[..], &["--account", "second", "--gui"]].concat());
    assert!(!is_shared().await);
}

/// From the warning to a machine that is healthy, and back.
#[tokio::test]
async fn acc_48_acc_49_acc_50_acc_51_cli_58_a_shared_account_can_be_accepted() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = SimulatedDaemon::start_in(dir.path());
    daemon.set_user("ci", false, false).await;
    let add = |daemon: &SimulatedDaemon, target: &str, name: &str| {
        let added = daemon.run(&[
            "add",
            target,
            "--name",
            name,
            "--account",
            "ci",
            "--stopped",
        ]);
        assert_eq!(added.code, 0, "{added}");
    };
    let adopted = daemon.run(&["account", "adopt", "ci", "--user", "ci"]);
    assert_eq!(adopted.code, 0, "{adopted}");
    add(&daemon, "pretend-person/app", "app");
    add(&daemon, "pretend-org/website", "site");

    // The warning names the command.
    let found = findings(&daemon).await;
    let accept = ["doctor", "accept", "ACC-44", "ci"];
    let command = format!("`fartlek {}`", accept.join(" "));
    assert!(found[0].next.contains(&command), "{found:?}");
    let would = daemon.run(&[&accept[..], &["--dry-run"]].concat());
    assert_snapshot!("cli_58_dry_run", would);
    assert_eq!(daemon.run(&["doctor"]).code, 5);
    assert_snapshot!("cli_58_accept", daemon.run(&accept));
    assert_snapshot!("cli_58_again", daemon.run(&accept));

    // It is healthy, also for the next daemon, and nothing is hidden.
    daemon.kill();
    let daemon = SimulatedDaemon::start_in(dir.path());
    let shown = daemon.run(&["doctor"]);
    assert_eq!(shown.code, 0, "{shown}");
    assert!(shown.stdout.starts_with("All is well with "), "{shown}");
    let accepted = "\nACC-44, accepted: The account `ci` is shared by runners for 2 targets";
    assert!(shown.stdout.contains(accepted), "{shown}");
    let undo = [&accept[..], &["--undo"]].concat();
    let undo_shown = format!(
        " ago. To take that back, run `fartlek {}`.\n",
        undo.join(" ")
    );
    assert!(shown.stdout.ends_with(&undo_shown), "{shown}");
    let status = daemon.run(&["status", "--json"]);
    let status: Value = serde_json::from_str(&status.stdout).expect("one JSON document");
    assert_eq!(status["findings"], json!([]));
    assert_eq!(status["accepted"][0]["rule"], "ACC-44");
    assert!(status["accepted"][0]["accepted_by"].is_string());
    assert!(!daemon.run(&["status"]).stdout.contains("needs attention"));

    // Another target is more than was accepted. Without it, all is as it was.
    add(&daemon, "pretend-org", "all");
    assert_eq!(findings(&daemon).await[0].rule, "ACC-44");
    assert_eq!(daemon.run(&["rm", "all", "--yes"]).code, 0);
    assert_eq!(findings(&daemon).await, []);

    let taken_back = daemon.run(&undo);
    assert_snapshot!("cli_58_undo", taken_back);
    assert_eq!(daemon.run(&["doctor"]).code, 5);
    assert_snapshot!("cli_58_undo_again", daemon.run(&undo));
}

#[tokio::test]
async fn acc_48_cli_58_what_cannot_be_accepted_says_why() {
    let daemon = SimulatedDaemon::start_with_account();
    assert_snapshot!(
        "cli_58_other_rule",
        daemon.run(&["doctor", "accept", "GUI-8", "ci"])
    );
    assert_snapshot!(
        "cli_58_nothing_found",
        daemon.run(&["doctor", "accept", "acc-44", "ci"])
    );
    assert_snapshot!(
        "cli_58_no_account",
        daemon.run(&["doctor", "accept", "ACC-44", "cj"])
    );
}
