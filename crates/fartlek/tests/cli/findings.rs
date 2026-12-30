//! What the daemon finds wrong with a pretend machine, on which something has been put wrong
//! (ACC-43 to ACC-46).

use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;

use fartlek_api::daemon::v1::about::Kind;
use fartlek_api::daemon::v1::daemon_service_client::DaemonServiceClient;
use fartlek_api::daemon::v1::{About, Finding, ListFindingsRequest};

use insta::assert_snapshot;
use serde_json::{Value, json};

use crate::harness::SimulatedDaemon;
use crate::running::add_web;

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
async fn acc_44_acc_45_cli_10_status_of_the_machine_shows_what_was_found() {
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
    let page = daemon.run(&["status"]).stdout;
    let says = "ACC-43: This could not be checked. Nobody knows who can read the home of `boss`";
    assert!(page.contains(says), "{page}");
}
