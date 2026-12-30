//! What the daemon finds wrong with a pretend machine, on which something has been put wrong
//! (ACC-43 to ACC-46).

use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;

use fartlek_api::daemon::v1::about::Kind;
use fartlek_api::daemon::v1::daemon_service_client::DaemonServiceClient;
use fartlek_api::daemon::v1::{About, Finding, ListFindingsRequest};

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
