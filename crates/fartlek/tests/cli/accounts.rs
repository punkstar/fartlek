//! Accounts in the API, and `fartlek account`, on a pretend machine.

use fartlek_api::accounts::v1::Account;
use fartlek_api::accounts::v1::accounts_service_client::AccountsServiceClient;
use fartlek_api::accounts::v1::{AdoptAccountRequest, ListAccountsRequest, UserState};
use fartlek_api::daemon::v1::daemon_service_client::DaemonServiceClient;
use fartlek_api::daemon::v1::watch_response::Event;
use fartlek_api::daemon::v1::{Error, Reason, WatchRequest};
use fartlek_api::runners::v1::{
    Run, RunnerIdentity, RunnerSettings, RunnerState, RunnerStatus, Target, target::Kind,
};
use fartlek_api::simulation::v1::AddPretendRunnerRequest;
use insta::assert_snapshot;
use serde_json::{Value, json};
use tonic::Code;

use crate::harness::SimulatedDaemon;
use crate::running::{add_web, wait_until};

fn runner(name: &str, account: &str) -> AddPretendRunnerRequest {
    AddPretendRunnerRequest {
        identity: Some(RunnerIdentity {
            name: name.to_owned(),
            target: Some(Target {
                host: "github.com".to_owned(),
                kind: Some(Kind::Repository("acme/web".to_owned())),
            }),
            account: account.to_owned(),
            ..Default::default()
        }),
        settings: Some(RunnerSettings {
            run: Run::Running.into(),
            ..Default::default()
        }),
        status: Some(RunnerStatus {
            state: RunnerState::Idle.into(),
            ..Default::default()
        }),
        registrations: 1,
    }
}

async fn list(daemon: &SimulatedDaemon) -> Vec<Account> {
    let mut client = AccountsServiceClient::new(daemon.connect().await);
    let answer = client.list_accounts(ListAccountsRequest {}).await;
    answer.expect("an answer").into_inner().accounts
}

fn json(daemon: &SimulatedDaemon, args: &[&str]) -> Value {
    let shown = daemon.run(&[args, &["--json"]].concat());
    assert_eq!(shown.code, 0, "{shown}");
    serde_json::from_str(&shown.stdout).expect("one JSON document")
}

#[test]
fn acc_26_a_user_is_adopted_and_listed() {
    let daemon = SimulatedDaemon::start();
    assert_snapshot!("no_accounts", daemon.run(&["account", "ls"]));
    let adopt = ["account", "adopt", "builds", "--user", "ci"];
    let dry_run = daemon.run(&[&adopt[..], &["--dry-run"]].concat());
    assert_snapshot!("adopt_dry_run", dry_run);
    let empty = json!({ "accounts": [] });
    assert_eq!(json(&daemon, &["account", "ls"]), empty);

    assert_snapshot!("adopt", daemon.run(&adopt));
    assert_snapshot!("ls", daemon.run(&["account", "ls"]));
    assert_snapshot!("ls_json", daemon.run(&["account", "ls", "--json"]));
    let adopted = json(&daemon, &["account", "adopt", "gui", "--user", "desktop"]);
    assert_eq!(adopted["account"]["user"], "desktop");
    assert_eq!(adopted["dry_run"], false);
}

#[test]
fn acc_5_acc_26_an_account_needs_a_free_name_and_a_user_of_its_own() {
    let daemon = SimulatedDaemon::start_with_account();
    let adopt = |name, user| daemon.run(&["account", "adopt", name, "--user", user]);
    assert_snapshot!("name_taken", adopt("ci", "desktop"));
    assert_snapshot!("acc_3_user_taken", adopt("other", "ci"));
    assert_snapshot!("no_such_user", adopt("other", "nobody-here"));
    assert_snapshot!("not_a_user_name", adopt("other", "a b"));
    assert_eq!(
        json(&daemon, &["account", "ls"])["accounts"][1],
        Value::Null
    );
}

#[tokio::test]
async fn acc_10_acc_11_acc_12_a_user_with_too_many_rights_is_refused() {
    let daemon = SimulatedDaemon::start();
    daemon.set_user("boss", true, false).await;
    daemon.set_user("operator", false, true).await;
    let adopt = |user, more: &[&str]| {
        let args = ["account", "adopt", "ci", "--user", user];
        daemon.run(&[&args[..], more].concat())
    };
    assert_snapshot!("acc_10_root", adopt("root", &[]));
    assert_snapshot!("acc_11_administrator", adopt("boss", &[]));
    assert_snapshot!("acc_12_control_group", adopt("operator", &[]));
    // Neither of these can be overridden.
    for user in ["root", "operator"] {
        assert_eq!(adopt(user, &["--allow-admin"]).code, 1, "{user}");
    }
    assert_eq!(list(&daemon).await, []);

    assert_snapshot!("acc_11_allowed", adopt("boss", &["--allow-admin"]));
}

#[tokio::test]
async fn acc_11_every_list_of_an_administrator_s_runners_has_a_warning() {
    let daemon = SimulatedDaemon::start_with_account();
    daemon.set_user("boss", true, false).await;
    let adopt = [
        "account",
        "adopt",
        "boss",
        "--user",
        "boss",
        "--allow-admin",
    ];
    assert_eq!(daemon.run(&adopt).code, 0);
    daemon.add_runner(runner("safe", "ci")).await.unwrap();
    assert_eq!(daemon.run(&["ls"]).stderr, "");
    daemon.add_runner(runner("web", "boss")).await.unwrap();

    let warning = daemon.run(&["ls"]).stderr;
    assert_snapshot!("acc_11_warning", warning);
    for args in [
        &["ls"][..],
        &["ls", "--json"],
        &["status"],
        &["status", "web"],
        &["status", "safe", "web"],
    ] {
        let shown = daemon.run(args);
        assert_eq!((shown.code, &shown.stderr), (0, &warning), "{shown}");
    }
    assert_eq!(daemon.run(&["status", "safe"]).stderr, "");
    assert_snapshot!("acc_11_account_ls", daemon.run(&["account", "ls"]));

    // It is about what the user may do now, and not about what it could when it was adopted.
    daemon.set_user("ci", false, true).await;
    daemon.set_user("boss", false, false).await;
    assert_snapshot!("acc_12_warning", daemon.run(&["ls"]).stderr);
}

#[tokio::test]
async fn acc_13_runners_whose_user_has_gone_are_blocked() {
    let daemon = SimulatedDaemon::start_with_runners();
    daemon.remove_user("ci").await;
    assert_snapshot!("acc_13_ls", daemon.run(&["ls"]));
    assert_snapshot!("acc_13_account_ls", daemon.run(&["account", "ls"]));
    let web = &json(&daemon, &["status", "web"])["runners"][0];
    assert_eq!(
        (&web["state"], &web["reason"]),
        (&json!("blocked"), &json!("account-missing"))
    );

    // One that has its files starts by itself once the user is back (RUN-6).
    let daemon = SimulatedDaemon::start_with_account();
    add_web(&daemon).await;
    let state = || json(&daemon, &["status", "web"])["runners"][0]["state"].take();
    daemon.remove_user("ci").await;
    assert_eq!(state(), "blocked");
    daemon.set_user("ci", false, false).await;
    wait_until("idle", async || state() == "idle").await;
}

/// A user that went while no daemon was running is missed at the next start.
#[tokio::test]
async fn acc_13_a_daemon_that_starts_looks_first() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = SimulatedDaemon::start_in(dir.path());
    daemon.set_user("temporary", false, false).await;
    let adopt = ["account", "adopt", "a", "--user", "temporary"];
    assert_eq!(daemon.run(&adopt).code, 0);
    daemon.add_runner(runner("web", "a")).await.unwrap();
    daemon.kill();

    let daemon = SimulatedDaemon::start_in(dir.path());
    assert_eq!(list(&daemon).await[0].user_state(), UserState::Missing);
    let web = &json(&daemon, &["status", "web"])["runners"][0];
    assert_eq!(web["reason"], "account-missing");
}

#[test]
fn acc_14_an_account_that_runners_use_is_not_removed() {
    let daemon = SimulatedDaemon::start_with_runners();
    let shown = daemon.run(&["account", "rm", "ci", "--yes"]);
    assert_snapshot!("acc_14_in_use", shown);
    let accounts = &json(&daemon, &["account", "ls"])["accounts"];
    assert_eq!(accounts.as_array().unwrap().len(), 2);
}

#[test]
fn acc_27_cli_20_cli_21_removing_asks_first_and_leaves_the_user() {
    let daemon = SimulatedDaemon::start_with_account();
    let rm = ["account", "rm", "ci"];
    assert_snapshot!(
        "rm_dry_run",
        daemon.run(&[&rm[..], &["--dry-run"]].concat())
    );
    assert_snapshot!("cli_21_nobody_to_ask", daemon.run(&rm));
    assert_snapshot!("cli_20_no", daemon.command(&rm).typed("n\n").run());
    // Pressing return is not a yes.
    assert_eq!(daemon.command(&rm).typed("\n").run().code, 7);
    let accounts = json(&daemon, &["account", "ls"]);
    assert_eq!(accounts["accounts"][0]["name"], "ci");

    assert_snapshot!("cli_20_yes", daemon.command(&rm).typed("y\n").run());
    assert_eq!(json(&daemon, &["account", "ls"]), json!({ "accounts": [] }));
    // The user is still there.
    daemon.adopt_ci();
    let removed = json(&daemon, &[&rm[..], &["--yes"]].concat());
    assert_eq!(removed["account"]["name"], "ci");
}

#[test]
fn cli_11_a_mistyped_account_gets_a_suggestion() {
    let daemon = SimulatedDaemon::start_with_runners();
    assert_snapshot!(daemon.run(&["account", "rm", "desktp", "--yes"]));
}

/// Neither the API nor the command line has a way to say "no account", and the caller's own
/// user is not put in its place.
#[tokio::test]
async fn acc_3_acc_4_a_runner_names_an_account_that_exists() {
    let daemon = SimulatedDaemon::start();
    let refusal = async |account: &str| {
        let status = daemon.add_runner(runner("web", account)).await.unwrap_err();
        let error = Error::from_status(&status).expect("a reason");
        (status.code(), error.reason(), error.field)
    };
    let invalid = (
        Code::InvalidArgument,
        Reason::InvalidField,
        "account".to_owned(),
    );
    assert_eq!(refusal("").await, invalid);
    // There are users with these names, and no accounts.
    for user in ["ci", "root"] {
        let missing = (Code::NotFound, Reason::NoSuchAccount, String::new());
        assert_eq!(refusal(user).await, missing, "{user}");
    }
    assert_eq!(json(&daemon, &["ls"]), json!({ "runners": [] }));

    let shown = daemon.run(&["account", "adopt", "ci"]);
    assert_eq!(shown.code, 2, "a user has to be named: {shown}");
    assert!(shown.stderr.contains("--user"), "{shown}");
}

#[tokio::test]
async fn dmn_31_a_wrong_field_of_an_adoption_is_named() {
    let daemon = SimulatedDaemon::start();
    let mut client = AccountsServiceClient::new(daemon.connect().await);
    for (name, user, field) in [("", "ci", "name"), ("ci", "", "user"), ("ci", "0", "user")] {
        let request = AdoptAccountRequest {
            name: name.to_owned(),
            user: user.to_owned(),
            ..Default::default()
        };
        let status = client.adopt_account(request).await.unwrap_err();
        assert_eq!(status.code(), Code::InvalidArgument);
        assert_eq!(Error::from_status(&status).unwrap().field, field);
    }
    assert_eq!(list(&daemon).await, []);
}

#[tokio::test]
async fn dmn_23_dmn_50_accounts_are_watched_and_changes_are_logged_with_who_made_them() {
    let daemon = SimulatedDaemon::start_with_account();
    let mut client = DaemonServiceClient::new(daemon.connect().await);
    let stream = client.watch(WatchRequest {}).await.unwrap();
    let mut stream = stream.into_inner();
    let mut next = async || stream.message().await.unwrap().unwrap().event.unwrap();

    let ci = list(&daemon).await.remove(0);
    assert_eq!(next().await, Event::Account(ci.clone()));
    assert!(matches!(next().await, Event::SnapshotComplete(_)));
    daemon.remove_user("ci").await;
    let gone = Account {
        user_state: UserState::Missing.into(),
        ..ci
    };
    assert_eq!(next().await, Event::Account(gone));
    assert_eq!(daemon.run(&["account", "rm", "ci", "--yes"]).code, 0);
    assert_eq!(next().await, Event::DeletedAccount("ci".to_owned()));

    let log = daemon.log();
    for event in ["A user was adopted.", "An account was removed."] {
        let line = log.lines().find(|line| line.contains(event));
        let line = line.unwrap_or_else(|| panic!("{event} is not in {log}"));
        assert!(line.contains("uid="), "{line}");
    }
}
