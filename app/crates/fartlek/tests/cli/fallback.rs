//! `fartlek fallback token` (GH-50 to GH-56).

use fartlek_github::fake::{Call, check_token_for};
use insta::assert_snapshot;

use fartlek_api::simulation::v1::GithubFault;

use crate::harness::{Shown, SimulatedDaemon, fartlek};

const TOKEN: [&str; 3] = ["fallback", "token", "pretend-person/app"];

fn with_token(daemon: &SimulatedDaemon, more: &[&str], token: &str) -> Shown {
    let args = [&TOKEN[..], &["--with-token"], more].concat();
    daemon.command(&args).stdin(token).run()
}

fn theirs() -> String {
    check_token_for("pretend-person")
}

#[test]
fn gh_50_gh_51_gh_52_the_token_is_pasted_where_nobody_sees_it() {
    let daemon = SimulatedDaemon::start();
    let started = daemon.command(&TOKEN).stdin_on_terminal().start();
    started.wait_for_note("not shown: ");
    assert!(!started.shows_typing());
    // With a slip that is put right.
    started.type_in(&format!("{}x\u{7f}\n", theirs()));
    started.wait_for("is saved for");
    assert!(started.shows_typing());
    let shown = started.finish();
    assert!(!shown.stdout.contains(&theirs()), "{shown}");
    assert_snapshot!(shown);
}

#[test]
fn gh_51_an_organisation_s_runners_take_another_permission() {
    let daemon = SimulatedDaemon::start();
    let args = ["fallback", "token", "pretend-org/website", "--org"];
    let started = daemon.command(&args).stdin_on_terminal().start();
    started.wait_for_note("not shown: ");
    started.type_in(&format!("{}\n", check_token_for("pretend-org")));
    assert_snapshot!(started.finish());
}

#[test]
fn gh_52_ctrl_c_ends_it_and_the_terminal_shows_what_is_typed_again() {
    let daemon = SimulatedDaemon::start();
    let started = daemon.command(&TOKEN).stdin_on_terminal().start();
    started.wait_for_note("not shown: ");
    started.type_in("\u{3}");
    started.wait_for_note("interrupted");
    assert!(started.shows_typing());
    assert_eq!(started.finish().code, 130);
}

#[test]
fn gh_52_without_a_terminal_the_token_has_to_be_piped_in() {
    let daemon = SimulatedDaemon::start();
    assert_snapshot!("no_terminal", daemon.run(&TOKEN));
    let shown = with_token(&daemon, &["--json"], &theirs());
    assert_eq!(shown.code, 0, "{shown}");
    let said: serde_json::Value = serde_json::from_str(&shown.stdout).expect("one document");
    assert_eq!(said["secret"], "RUNNER_CHECK_TOKEN");
    let saved = serde_json::json!([{ "repository": "pretend-person/app", "replaced": false }]);
    assert_eq!(said["repositories"], saved);
}

#[test]
fn gh_53_a_token_that_would_not_work_is_not_saved() {
    let daemon = SimulatedDaemon::start();
    for (name, token) in [
        ("classic", "ghp_not_a_real_token".to_owned()),
        ("unknown", "github_pat_nobody_knows".to_owned()),
        ("somebody_else_s", check_token_for("pretend-org")),
    ] {
        let shown = with_token(&daemon, &[], &token);
        assert!(!shown.stderr.contains(&token), "{shown}");
        assert_snapshot!(name, shown);
    }
    // Otherwise it would ask before it replaces one.
    assert_eq!(with_token(&daemon, &[], &theirs()).code, 0);
}

#[test]
fn gh_55_one_that_is_there_is_replaced_only_after_a_yes() {
    let daemon = SimulatedDaemon::start();
    let dry = || daemon.run(&[&TOKEN[..], &["--dry-run"]].concat());
    assert_snapshot!("dry_run", dry());
    assert_eq!(with_token(&daemon, &[], &theirs()).code, 0);
    assert_snapshot!("dry_run_again", dry());
    let shown = with_token(&daemon, &[], &theirs());
    assert_eq!(shown.code, 7, "{shown}");
    let shown = with_token(&daemon, &["--yes", "--json"], &theirs());
    assert_eq!(shown.code, 0, "{shown}");
    assert!(shown.stdout.contains("\"replaced\": true"), "{shown}");
}

/// None of these gets as far as asking for a token.
#[tokio::test]
async fn gh_55_what_cannot_work_is_said_before_a_token_is_made() {
    let daemon = SimulatedDaemon::start();
    let run = |args: &[&str]| {
        let args = [&["fallback", "token"], args].concat();
        daemon.command(&args).stdin_on_terminal().run()
    };
    assert_snapshot!(
        "two_owners",
        run(&["pretend-person/app", "pretend-org/website"])
    );
    assert_eq!(run(&["someone-else/library"]).code, 4);
    assert_eq!(run(&["pretend-person/nothing"]).code, 6);
    assert_eq!(run(&["pretend-org"]).code, 2);
    let call = Call::SecretsKey.name();
    daemon.break_github(call, GithubFault::Refuse).await;
    assert_snapshot!("no_secrets_permission", run(&["pretend-person/app"]));
}

#[test]
fn gh_6_without_signing_in_it_says_how_to() {
    let home = tempfile::tempdir().unwrap();
    let args = [&TOKEN[..], &["--dry-run"]].concat();
    let shown = fartlek(&args).home(home.path()).run();
    assert_eq!(shown.code, 4, "{shown}");
    assert!(
        shown.stderr.contains("no GitHub token was found"),
        "{shown}"
    );
}

/// It is the person's own token that is used for GitHub, and the other one that is saved.
#[cfg(target_os = "linux")]
#[test]
fn gh_50_gh_53_at_github_com_it_needs_no_daemon() {
    use fartlek_github::fake::PRETEND_TOKEN;

    let dot_com = crate::harness::DotCom::start();
    let args = [&TOKEN[..], &["--with-token", "--verbose"]].concat();
    let run = |given: &str| {
        let command = dot_com.command(&args).stdin(given);
        command.env("GH_TOKEN", PRETEND_TOKEN).run()
    };
    let shown = run(&theirs());
    assert_eq!(shown.code, 0, "{shown}");
    for token in [&*theirs(), PRETEND_TOKEN] {
        assert!(!shown.stderr.contains(token), "{shown}");
        assert!(!shown.stdout.contains(token), "{shown}");
    }
    assert!(!dot_com.github.log().contains(&theirs()));
}
