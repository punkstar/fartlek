//! `fartlek setup` (CLI-54), on pretend machines, from one with nothing to a runner that listens.

use std::fs;
use std::time::{Duration, Instant};

use fartlek_api::simulation::v1::GithubFault;
use insta::assert_snapshot;
use serde_json::{Value, json};

use crate::harness::{Fartlek, Shown, SimulatedDaemon, fartlek};
use crate::service::Machine;

const APP: &str = "pretend-person/app";

/// Prepares `fartlek setup …` for a machine whose daemon may not run.
fn setup(machine: &Machine, more: &[&str]) -> Fartlek {
    let dir = machine.dir.path().to_str().expect("text");
    fartlek(&[&["setup", "--simulate", "--dir", dir], more].concat())
}

fn json(shown: &Shown) -> Value {
    serde_json::from_str(&shown.stdout).expect("one JSON document")
}

fn results(shown: &Shown) -> Vec<String> {
    let steps = json(shown)["steps"].take();
    let steps = steps.as_array().expect("steps").iter();
    let result = |step: &Value| step["result"].as_str().expect("a result").to_owned();
    steps.map(result).collect()
}

/// What there is on a machine, apart from how long it has been so.
fn everything(machine: &Machine) -> Value {
    let mut all = json!({ "daemon": machine.daemon().as_raw_nonzero() });
    for command in [&["ls"][..], &["account", "ls"], &["storage", "status"]] {
        all[command[0]] = json(&machine.run(&[command, &["--json"]].concat()));
    }
    for check in all["storage"]["checks"].as_array_mut().expect("checks") {
        // How much space is free changes by itself.
        check["answer"].take();
    }
    all
}

fn named(daemon: &SimulatedDaemon, shown: &Shown) -> String {
    let dir = daemon.dir().to_string_lossy();
    shown.to_string().replace(&*dir, "[DIR]")
}

/// Waits until the runner listens. `run` runs a command on its machine.
fn listens(run: impl Fn(&[&str]) -> Shown, name: &str) {
    let given_up = Instant::now() + Duration::from_secs(20);
    loop {
        let shown = json(&run(&["status", name, "--json"]));
        if shown["runners"][0]["state"] == "idle" {
            return;
        }
        assert!(Instant::now() < given_up, "{shown}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn cli_54_cli_21_from_nothing_to_a_runner_that_listens_and_then_it_changes_nothing() {
    let machine = Machine::with_nothing();
    let answers = ["--yes", "--runner", APP];
    let first = setup(&machine, &answers).run();
    assert_eq!(first.code, 0, "{first}");
    listens(|args| machine.run(args), "app");
    let accounts = json(&machine.run(&["account", "ls", "--json"]));
    assert_eq!(accounts["accounts"][0]["name"], "ci");
    assert_eq!(accounts["accounts"][0]["kind"], "managed");

    let before = everything(&machine);
    for more in [&answers[..], &["--yes"], &[]] {
        let again = setup(&machine, &[more, &["--json"]].concat()).run();
        assert_eq!(again.code, 0, "{again}");
        assert_eq!(json(&again)["changed"], false);
        assert_eq!(results(&again), ["was-done"; 5]);
    }
    assert_eq!(everything(&machine), before);
    assert_snapshot!("cli_54_again", machine.named(&setup(&machine, &[]).run()));
}

/// A person at a terminal, who takes what is proposed and chooses from the list.
#[test]
fn cli_54_cli_20_each_step_is_asked_about_and_says_which_command_it_is() {
    let machine = Machine::with_nothing();
    let shown = setup(&machine, &[])
        .typed("y\n\ny\n9\nno/such/thing\n1\n")
        .run();
    assert_eq!(shown.code, 0, "{shown}");
    assert_snapshot!("cli_54_asked", machine.named(&shown.without_starts()));
    let runners = json(&machine.run(&["ls", "--json"]));
    assert_eq!(runners["runners"][0]["target_kind"], "organisation");
}

#[test]
fn cli_54_sto_10_another_storage_root_is_chosen_at_the_terminal_or_with_a_flag() {
    for typed in [true, false] {
        let machine = Machine::with_nothing();
        let path = machine.dir.path().join("Volumes/Data/fartlek");
        fs::create_dir_all(&path).unwrap();
        let path = path.to_str().unwrap();
        let shown = match typed {
            true => setup(&machine, &["--no-runner"])
                .typed(&format!("y\n{path}\ny\ny\n"))
                .run(),
            false => setup(&machine, &["--no-runner", "--yes", "--storage", path]).run(),
        };
        assert_eq!(shown.code, 0, "{shown}");
        let storage = json(&machine.run(&["storage", "status", "--json"]));
        assert_eq!(storage["path"], path);
        // It has a managed account now, and the same answer is no change.
        let again = setup(&machine, &["--no-runner", "--storage", path, "--json"]).run();
        assert_eq!(json(&again)["changed"], false, "{again}");
        assert_eq!(results(&again)[4], "left-out");
        // Another one is not possible any more, and `storage init` says why (STO-14).
        let other = machine.dir.path().join("other");
        fs::create_dir(&other).unwrap();
        let other = other.to_str().unwrap();
        let refused = setup(&machine, &["--no-runner", "--yes", "--storage", other]).run();
        assert_eq!(refused.code, 1, "{refused}");
    }
}

/// Wherever somebody stops, the next run goes on from there.
#[test]
fn cli_54_it_goes_on_from_wherever_it_was_stopped() {
    let machine = Machine::with_nothing();
    let no = |answers: &str| {
        let shown = setup(&machine, &[]).typed(answers).run();
        assert_eq!(shown.code, 7, "{shown}");
        assert!(shown.stderr.contains("goes on from here"), "{shown}");
    };
    no("n\n");
    assert!(!machine.copy().exists());
    no("y\n\nn\n");
    let daemon = machine.daemon();
    let accounts = json(&machine.run(&["account", "ls", "--json"]));
    assert_eq!(accounts["accounts"], json!([]));
    // The daemon is there, so it is not asked about again. This person wants no runner yet.
    let shown = setup(&machine, &[]).typed("\ny\n\n").run();
    assert_eq!(shown.code, 0, "{shown}");
    assert_eq!(machine.daemon(), daemon);
    let runners = json(&machine.run(&["ls", "--json"]));
    assert_eq!(runners["runners"], json!([]));
    let shown = setup(&machine, &["--runner", APP]).typed("y\n").run();
    assert_eq!(shown.code, 0, "{shown}");
    listens(|args| machine.run(args), "app");
}

/// A run that ended while it added the runner leaves one that has failed. The next one repairs it, and
/// does not add another.
#[tokio::test]
async fn cli_54_run_42_a_runner_that_was_not_finished_is_repaired() {
    let daemon = SimulatedDaemon::start();
    let register = "POST /actions/runner-registration";
    daemon.break_github(register, GithubFault::Refuse).await;
    let args = ["setup", "--yes", "--runner", APP];
    let failed = daemon.run(&args);
    assert_ne!(failed.code, 0, "{failed}");
    assert!(
        failed.stderr.contains("Then run `fartlek setup` again"),
        "{failed}"
    );
    daemon
        .break_github(register, GithubFault::Unspecified)
        .await;
    // Also if nobody says again what it was for.
    let shown = daemon.command(&["setup"]).typed("y\n").run();
    assert_eq!(shown.code, 0, "{shown}");
    let repairs = "This runs `fartlek repair app`.";
    assert!(shown.stderr.contains(repairs), "{shown}");
    listens(|args| daemon.run(args), "app");
    let github = daemon.github();
    let target = fartlek_core::Target::parse(APP).unwrap();
    assert_eq!(github.runners(&target).await.unwrap().len(), 1);
}

#[tokio::test]
async fn cli_54_gh_6_without_a_good_token_it_stops_there_and_asks_for_none() {
    let daemon = SimulatedDaemon::start_with_account();
    daemon
        .break_github("GET /user", GithubFault::BadToken)
        .await;
    let shown = daemon
        .command(&["setup", "--yes"])
        .stdin_on_terminal()
        .run();
    assert_eq!(shown.code, 4, "{shown}");
    assert_snapshot!("gh_6_stops", named(&daemon, &shown));
    let runners = daemon.run(&["ls", "--json"]);
    assert_eq!(json(&runners)["runners"], json!([]));
}

/// A simulated daemon always comes with a GitHub that knows who the person is, so nobody is ever
/// without a token there. Here the pretend machine passes for a real one, and its GitHub for github.com.
#[cfg(target_os = "linux")]
#[test]
fn cli_54_cli_12_gh_6_without_any_token_it_stops_there_and_goes_on_after_signing_in() {
    use fartlek_github::fake::PRETEND_TOKEN;

    use crate::harness::{DotCom, UnsimulatedDaemon};

    let dot_com = DotCom::start();
    let daemon = &dot_com.github;
    let passes_for_real = UnsimulatedDaemon::in_front_of(daemon);
    let setup = |more: &[&str]| {
        let args = [&["setup", "--yes", "--runner", APP], more].concat();
        let command = dot_com.command(&args);
        command.socket(&passes_for_real.socket()).run()
    };
    let shown = |shown: Shown| named(daemon, &shown.without_starts());

    let stopped = setup(&[]);
    assert_eq!(stopped.code, 4, "{stopped}");
    assert_snapshot!("cli_54_without_a_token", shown(stopped));
    // What comes before it is done, and nothing after it is begun.
    let accounts = json(&daemon.run(&["account", "ls", "--json"]));
    assert_eq!(accounts["accounts"][0]["name"], "ci");
    assert_eq!(accounts["accounts"][0]["state"], "ready");
    let runners = || json(&daemon.run(&["ls", "--json"]))["runners"].take();
    assert_eq!(runners(), json!([]));
    // Nothing was signed in by that, so it stops at the same place, and has nothing to do before it.
    let again = setup(&["--json"]);
    assert_eq!((again.code, &*again.stdout), (4, ""), "{again}");

    let login = dot_com.command(&["auth", "login", "--with-token"]);
    let login = login.stdin(PRETEND_TOKEN).run();
    assert_eq!(login.code, 0, "{login}");
    let went_on = setup(&[]);
    assert_eq!(went_on.code, 0, "{went_on}");
    assert_snapshot!("cli_54_after_signing_in", shown(went_on));
    listens(|args| daemon.run(args), "app");
    assert_eq!(runners().as_array().unwrap().len(), 1);
}

/// Nothing is begun that would then stop for want of an answer.
#[test]
fn cli_21_without_a_terminal_every_answer_has_to_be_there_first() {
    let machine = Machine::with_nothing();
    let files = || fs::read_dir(machine.dir.path()).unwrap().count();
    let before = files();
    for (more, flag) in [
        (&[][..], "--runner"),
        (&["--yes"], "--no-runner"),
        (&["--no-runner"], "--yes"),
        (&["--runner", APP], "--yes"),
    ] {
        let shown = setup(&machine, more).run();
        assert_eq!(shown.code, 7, "{shown}");
        assert!(shown.stderr.contains(flag), "{shown}");
        assert_eq!(files(), before);
    }
    let shown = setup(&machine, &["--yes", "--runner", "ghp_not_a_real_token"]).run();
    assert_eq!(shown.code, 2, "{shown}");
    assert!(!shown.stderr.contains("ghp_"), "{shown}");
    assert_eq!(files(), before);
}

#[test]
fn cli_22_a_dry_run_shows_every_step_and_changes_nothing() {
    let empty = Machine::new();
    let shown = setup(&empty, &["--dry-run", "--runner", APP]).run();
    assert_eq!(shown.code, 0, "{shown}");
    assert_snapshot!("cli_22_nothing_there", empty.named(&shown));
    assert_eq!(fs::read_dir(empty.dir.path()).unwrap().count(), 0);

    let daemon = SimulatedDaemon::start();
    let shown = daemon.run(&["setup", "--dry-run", "--runner", APP]);
    assert_eq!(shown.code, 0, "{shown}");
    assert_snapshot!("cli_22_with_a_daemon", named(&daemon, &shown));
    let shown = daemon.run(&["setup", "--dry-run", "--json"]);
    assert_eq!(json(&shown)["dry_run"], true);
    assert_eq!(
        json(&shown)["steps"][2]["command"],
        "fartlek account create ci"
    );
    let accounts = daemon.run(&["account", "ls", "--json"]);
    assert_eq!(json(&accounts)["accounts"], json!([]));
    daemon.adopt_ci();
    let shown = daemon.run(&["setup", "--dry-run", "--runner", APP, "--json"]);
    assert_eq!(results(&shown)[4], "would-do", "{shown}");
    assert_eq!(json(&daemon.run(&["ls", "--json"]))["runners"], json!([]));
}

/// An account that somebody has already is used, whatever it is called, and with several nobody is
/// guessed (ACC-4).
#[test]
fn acc_4_acc_20_an_account_is_created_only_if_there_is_none() {
    let daemon = SimulatedDaemon::start();
    let adopt = ["account", "adopt", "gui", "--user", "desktop"];
    assert_eq!(daemon.run(&adopt).code, 0);
    let args = ["setup", "--yes", "--runner", APP];
    assert_eq!(daemon.run(&args).code, 0);
    listens(|args| daemon.run(args), "app");
    let status = json(&daemon.run(&["status", "app", "--json"]));
    assert_eq!(status["runners"][0]["account"], "gui");

    let site = ["setup", "--yes", "--runner", "pretend-org/website"];
    let named = daemon.run(&[&site[..], &["--account", "site"]].concat());
    assert_eq!(named.code, 0, "{named}");
    let status = json(&daemon.run(&["status", "website", "--json"]));
    assert_eq!(status["runners"][0]["account"], "site");
    let org = ["setup", "--yes", "--runner", "pretend-org"];
    let several = daemon.run(&org);
    assert_eq!(several.code, 7, "{several}");
    assert!(several.stderr.contains("gui, site"), "{several}");
    let chosen = daemon.command(&org).typed("nobody\nsite\n").run();
    assert_eq!(chosen.code, 0, "{chosen}");
}

/// Everything for real, on a machine to be thrown away: it installs the daemon as root, and creates a
/// user. It stops before GitHub, which no test ever asks for anything.
/// It is compiled everywhere, so that it cannot rot unseen.
#[test]
#[ignore = "changes the machine"]
fn destructive_cli_54_a_real_mac_is_set_up_as_far_as_github() {
    let allowed = std::env::var("FARTLEK_TEST_DESTRUCTIVE").is_ok_and(|value| value == "1");
    assert!(allowed, "this changes the machine it runs on");
    assert_eq!(std::env::consts::OS, "macos");
    assert!(rustix::process::geteuid().is_root(), "run it as root");
    // Without a token, it ends where somebody has to sign in.
    let home = tempfile::tempdir().unwrap();
    let setup = || {
        let command = fartlek(&["setup", "--yes", "--no-runner"]);
        command.home(home.path()).run()
    };
    let first = setup();
    assert_eq!(first.code, 4, "{first}");
    let accounts = fartlek(&["account", "ls", "--json"]).run();
    assert_eq!(json(&accounts)["accounts"][0]["user"], "_fartlek-ci");
    let knows_user = || {
        let id = std::process::Command::new("/usr/bin/id")
            .arg("_fartlek-ci")
            .output();
        id.unwrap().status.success()
    };
    assert!(knows_user());
    let again = setup();
    assert_eq!(again.code, 4, "{again}");
    assert!(!again.stdout.contains("This runs"), "{again}");
    for args in [
        &["account", "rm", "ci", "--yes"][..],
        &["daemon", "uninstall", "--yes"],
    ] {
        let shown = fartlek(args).run();
        assert_eq!(shown.code, 0, "{shown}");
    }
    assert!(!knows_user());
}
