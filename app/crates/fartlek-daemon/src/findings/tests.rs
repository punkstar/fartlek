use std::fs::{self, Permissions};
use std::os::unix::fs::symlink;

use fartlek_core::account::{Account, AccountKind, AccountName, UserName};
use fartlek_core::finding::runners::SETTLES_WITHIN;
use fartlek_core::runner::{Blocked, Run, State};
use fartlek_platform::User;
use fartlek_platform::fake::Call;

use super::*;
use crate::adding::tests::{Daemon, Machine};
use crate::hub::KnownAccount;
use crate::removing::tests::machine_with_runner;

impl Machine {
    async fn findings(&self, daemon: &Daemon) -> Findings {
        let checks = self.checks(daemon);
        let (users, hub) = (checks.platform.accounts.clone(), checks.hub.clone());
        let metrics = self.metrics(daemon).await;
        Findings::new(
            users,
            hub,
            checks,
            daemon.linux_adder.linux.clone(),
            metrics,
            daemon.services.listener().runners().store().clone(),
        )
    }

    pub async fn look(&self, daemon: &Daemon) -> Report {
        self.findings(daemon).await.look().await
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

#[tokio::test]
async fn run_46_every_directory_that_belongs_to_no_runner_is_found() {
    let (machine, daemon) = machine_with_runner(Run::Stopped).await;
    assert_eq!(machine.rules(&daemon).await, [""; 0]);
    let runners = machine.runner_dir().parent().unwrap().to_owned();
    for name in ["ghost", "Not a runner"] {
        fs::create_dir(runners.join(name)).unwrap();
    }
    // Neither of these is a directory.
    symlink(runners.join("ghost"), runners.join("link")).unwrap();
    fs::write(runners.join("file"), "").unwrap();
    let found = machine.look(&daemon).await.findings;
    let about: Vec<_> = found.iter().map(|found| found.about[0].clone()).collect();
    let expected = ["Not a runner", "ghost"].map(|name| About::Directory(runners.join(name)));
    assert_eq!(about, expected);
    assert!(found.iter().all(|found| found.rule == "RUN-46"));
    assert!(runners.join("ghost").exists());

    for name in ["ghost", "Not a runner"] {
        fs::remove_dir(runners.join(name)).unwrap();
    }
    assert_eq!(machine.rules(&daemon).await, [""; 0]);
    // What cannot be listed is not known to be empty.
    fs::rename(&runners, runners.with_file_name("elsewhere")).unwrap();
    let not_checked = async || {
        let unchecked = machine.look(&daemon).await.unchecked;
        let mut rules = unchecked.iter().flat_map(|unchecked| &unchecked.rules);
        rules.any(|rule| *rule == "RUN-46")
    };
    assert!(!not_checked().await, "a new machine has none yet");
    fs::write(&runners, "").unwrap();
    assert!(not_checked().await);
}

#[tokio::test]
async fn run_5_run_82_what_is_wrong_with_a_runner_is_found() {
    let (machine, daemon) = machine_with_runner(Run::Stopped).await;
    let mut runner = daemon.runner();
    let long_ago = SystemTime::now() - 2 * SETTLES_WITHIN;
    runner.enter(State::Starting, long_ago);
    daemon.put(runner.clone()).await;
    assert_eq!(machine.rules(&daemon).await, [""; 0]);
    runner.has_printed();
    daemon.put(runner.clone()).await;
    assert_eq!(machine.rules(&daemon).await, ["RUN-82"]);
    runner.does(None, long_ago, false);
    daemon.put(runner.clone()).await;
    assert_eq!(machine.rules(&daemon).await, [""; 0]);
    runner.enter(State::Blocked(Blocked::AccountMissing), long_ago);
    daemon.put(runner).await;
    assert_eq!(machine.rules(&daemon).await, ["RUN-5"]);
}

#[tokio::test]
async fn gui_7_gui_8_the_machine_is_asked_only_for_a_runner_with_a_desktop() {
    let calls = [Call::AsksBeforeUiTests, Call::AfterARestart];
    let (machine, daemon) = machine_with_runner(Run::Stopped).await;
    for call in calls {
        machine.fake.fail_always(call);
    }
    assert_eq!(machine.look(&daemon).await, Report::default());

    let mut web = daemon.runner();
    let identity = web.identity().clone().with_gui(true);
    let now = std::time::SystemTime::now();
    web = fartlek_core::runner::Runner::new(
        identity,
        web.mark().clone(),
        web.settings,
        State::Stopped,
        now,
        0,
    );
    daemon.put(web).await;
    let report = machine.look(&daemon).await;
    let unknown: Vec<_> = report.unchecked.iter().flat_map(|u| &u.rules).collect();
    assert_eq!(unknown, [&"GUI-8", &"GUI-7"]);
    for call in calls {
        machine.fake.recover(call);
    }
    let report = machine.look(&daemon).await;
    assert_eq!((report.findings, report.unchecked), (vec![], vec![]));
    assert!(
        report.notes[0].text.contains("sign in as `ci`"),
        "{:?}",
        report.notes
    );
}

/// Who accepts is told that there is more, and nothing is kept.
#[tokio::test]
async fn acc_48_acc_50_only_what_is_found_now_and_was_seen_is_accepted() {
    let (machine, daemon) = machine_with_runner(Run::Stopped).await;
    let findings = machine.findings(&daemon).await;
    let by = RequestedBy {
        uid: 501,
        name: "nick".to_owned(),
    };
    let seen = |rule, account, covers: &[&str]| {
        let covers = covers.iter().map(|covers| (*covers).to_owned());
        Acceptable::parse(rule, account, covers).unwrap()
    };
    let accept =
        async |seen: &Acceptable, dry_run| findings.accept(seen, by.clone(), dry_run).await;
    let nobody = accept(&seen("ACC-44", "nobody", &[]), false).await;
    assert!(matches!(nobody, Err(Problem::NoSuchAccount)), "{nobody:?}");
    let nothing = accept(&seen("ACC-44", "ci", &["acme/web"]), false).await;
    assert!(
        matches!(nothing, Err(Problem::NoSuchFinding)),
        "{nothing:?}"
    );

    let home = machine.user("ci").home;
    fs::create_dir_all(&home).unwrap();
    machine.fake.put_volume(fartlek_core::storage::Volume {
        id: "2".to_owned(),
        mounted_at: home.clone(),
        filesystem: "apfs".to_owned(),
        is_network: false,
        ignores_ownership: false,
    });
    let home = home.to_str().unwrap();
    let other = accept(&seen("ACC-28", "ci", &["/elsewhere"]), false).await;
    assert!(matches!(other, Err(Problem::FindingChanged)), "{other:?}");
    assert_eq!(machine.rules(&daemon).await, ["ACC-28"]);
    for (dry_run, changed, left) in [
        (true, true, &["ACC-28"][..]),
        (false, true, &[]),
        (false, false, &[]),
    ] {
        let accepted = accept(&seen("ACC-28", "ci", &[home]), dry_run).await;
        assert_eq!(accepted.unwrap(), changed);
        assert_eq!(machine.rules(&daemon).await, left);
    }
    assert_eq!(machine.look(&daemon).await.accepted[0].by, by);
}
