use std::fs::{self, Permissions};
use std::os::unix::fs::symlink;

use fartlek_core::account::{Account, AccountKind, AccountName, UserName};
use fartlek_core::runner::Run;
use fartlek_platform::User;
use fartlek_platform::fake::Call;

use super::*;
use crate::adding::tests::{Daemon, Machine};
use crate::hub::KnownAccount;
use crate::removing::tests::machine_with_runner;

impl Machine {
    pub async fn look(&self, daemon: &Daemon) -> Report {
        let checks = self.checks(daemon);
        let (users, hub) = (checks.platform.accounts.clone(), checks.hub.clone());
        Findings::new(users, hub, checks).look().await
    }

    /// The rules of what is found, when all could be looked at.
    pub async fn rules(&self, daemon: &Daemon) -> Vec<&'static str> {
        let report = self.look(daemon).await;
        assert_eq!(report.unchecked, []);
        report.findings.iter().map(|finding| finding.rule).collect()
    }

    fn user(&self, name: &str) -> User {
        let mut users = self.fake.users().into_iter();
        users.find(|user| user.name == name).unwrap()
    }
}

#[tokio::test]
async fn acc_43_rights_that_a_user_got_since_it_was_adopted_are_found() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    assert_eq!(machine.rules(&daemon).await, [""; 0]);
    let ci = machine.user("ci");
    machine.fake.put_user(User {
        administrator: true,
        ..ci.clone()
    });
    assert_eq!(machine.rules(&daemon).await, ["ACC-43"]);
    machine.fake.put_user(ci);
    assert_eq!(machine.rules(&daemon).await, [""; 0]);
}

/// Only what the home itself allows counts, and nothing in it is looked at.
#[tokio::test]
async fn acc_43_run_47_an_administrator_s_home_is_judged_from_outside() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    let boss = machine.fake.add_user("boss");
    machine.fake.put_user(User {
        administrator: true,
        ..boss.clone()
    });
    assert_eq!(machine.rules(&daemon).await, [""; 0], "there is no home");
    let set_mode = |mode| fs::set_permissions(&boss.home, Permissions::from_mode(mode)).unwrap();
    fs::create_dir_all(&boss.home).unwrap();
    set_mode(0o755);
    let found = machine.look(&daemon).await.findings;
    assert_eq!(found[0].about, [About::User("boss".to_owned())]);
    assert_eq!(found.len(), 1);
    set_mode(0o700);
    assert_eq!(machine.rules(&daemon).await, [""; 0]);
    // Whoever is no administrator decides alone who reads its home.
    set_mode(0o755);
    machine.fake.put_user(boss.clone());
    assert_eq!(machine.rules(&daemon).await, [""; 0]);

    machine.fake.put_user(User {
        administrator: true,
        ..boss.clone()
    });
    fs::remove_dir(&boss.home).unwrap();
    symlink("/", &boss.home).unwrap();
    let report = machine.look(&daemon).await;
    assert_eq!(report.findings, []);
    assert_eq!(report.unchecked[0].rules, ["ACC-43"]);
}

/// The runner's record says whom its directory was given to. The directory is not even there.
#[tokio::test]
async fn acc_45_run_47_a_user_that_was_made_again_is_found_from_the_record() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    machine.fake.add_user("other");
    machine.fake.remove_user("ci");
    assert_eq!(machine.rules(&daemon).await, [""; 0], "the user is gone");
    machine.fake.add_user("ci");
    fs::remove_dir_all(machine.runner_dir()).unwrap();
    let calls = machine.fake.ran().len();
    let found = machine.look(&daemon).await.findings;
    assert_eq!((found.len(), found[0].rule), (1, "ACC-45"));
    assert_eq!(found[0].command.as_deref(), Some("fartlek repair web"));
    assert_eq!(machine.fake.ran().len(), calls, "nothing was run");
}

#[tokio::test]
async fn acc_46_two_users_that_have_come_to_have_one_id_are_found() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    let other = machine.fake.add_user("other");
    let known = KnownAccount {
        account: Account {
            name: AccountName::parse("other").unwrap(),
            kind: AccountKind::Existing,
            user: UserName::parse("other").unwrap(),
            path: None,
        },
        status: fartlek_core::account::UserStatus::Unknown,
    };
    daemon.operations.hub().put_account(known);
    assert_eq!(machine.rules(&daemon).await, [""; 0]);
    machine.fake.put_user(User {
        uid: machine.user("ci").uid,
        ..other
    });
    assert_eq!(machine.rules(&daemon).await, ["ACC-46"]);
}

#[tokio::test]
async fn acc_43_acc_45_acc_46_a_system_that_does_not_answer_is_no_clean_bill() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    for (call, rules) in [
        (Call::Administrators, &["ACC-43"][..]),
        (Call::User, &["ACC-43", "ACC-45", "ACC-46"]),
    ] {
        machine.fake.fail_next(call);
        let report = machine.look(&daemon).await;
        assert_eq!(report.findings, []);
        assert_eq!(report.unchecked.len(), 1);
        assert_eq!(report.unchecked[0].rules, rules);
    }
    assert_eq!(machine.look(&daemon).await, Report::default());
}
