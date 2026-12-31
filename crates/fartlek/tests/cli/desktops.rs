//! Runners with a desktop, on a simulated daemon in a process of its own.

use fartlek_api::daemon::v1::Reason;
use fartlek_api::simulation::v1::SetPretendDesktopRulesRequest;
use insta::assert_snapshot;
use serde_json::Value;

use crate::adding::{create, error, request, runner};
use crate::harness::{Shown, SimulatedDaemon};
use crate::running::wait_until;

const APP: &str = "pretend-person/app";

fn succeeds(daemon: &SimulatedDaemon, args: &[&str]) -> Shown {
    let shown = daemon.run(args);
    assert_eq!(shown.code, 0, "{shown}");
    shown
}

/// What it warned of, without the steps that it shows there too.
fn warnings(shown: &Shown) -> String {
    let lines = shown.stderr.lines();
    let lines = lines.skip_while(|line| !line.starts_with("warning: "));
    let lines = lines.take_while(|line| !line.starts_with("Operation "));
    lines.collect::<Vec<_>>().join("\n")
}

fn status(daemon: &SimulatedDaemon, name: &str) -> Value {
    let shown = succeeds(daemon, &["status", name, "--json"]);
    let shown: Value = serde_json::from_str(&shown.stdout).expect("one JSON document");
    shown["runners"][0].clone()
}

#[test]
fn gui_1_gui_9_a_runner_is_added_with_a_desktop_and_shown_with_it() {
    let daemon = SimulatedDaemon::start_with_account();
    succeeds(&daemon, &["add", APP, "--stopped", "--name=web"]);
    let add = ["add", APP, "--gui", "--stopped", "--name=mac"];
    let planned = succeeds(&daemon, &[&add[..], &["--dry-run"]].concat());
    assert!(
        planned.stdout.contains("the desktop of its account's user"),
        "{planned}"
    );
    let added = succeeds(&daemon, &add);
    // The other runner has none, so nobody shares it.
    assert_eq!(warnings(&added), "", "{added}");
    assert_eq!(status(&daemon, "mac")["gui"], true);
    assert_eq!(status(&daemon, "web")["gui"], false);

    let list = succeeds(&daemon, &["ls"]).stdout;
    let line = |name| list.lines().find(|line| line.contains(name)).unwrap();
    assert!(line(" mac ").contains("ci (gui)"), "{list}");
    assert!(!line(" web ").contains("(gui)"), "{list}");
    let page = |name| succeeds(&daemon, &["status", name]).stdout;
    assert!(page("mac").contains("that of its account's user"));
    assert!(!page("web").contains("Desktop"));
    let exported = succeeds(&daemon, &["export"]).stdout;
    assert_eq!(exported.matches("gui = true").count(), 1, "{exported}");
}

#[tokio::test]
async fn gui_3_a_managed_account_is_refused() {
    let daemon = SimulatedDaemon::start_with_account();
    succeeds(&daemon, &["account", "create", "own"]);
    let add = ["add", APP, "--gui", "--name=mac", "--account=own"];
    let refused = daemon.run(&add);
    assert_eq!(refused.code, 2, "{refused}");
    assert_snapshot!(refused);

    // The daemon does not rely on the client for it.
    let mut asked = request(&daemon, "mac").await;
    let identity = asked.identity.as_mut().unwrap();
    (identity.gui, identity.account) = (true, "own".to_owned());
    let status = create(&daemon, asked).await.unwrap_err();
    assert_eq!(
        (error(&status).reason(), &*error(&status).field),
        (Reason::InvalidField, "gui")
    );
    assert!(runner(&daemon, "mac").await.is_none());
}

#[test]
fn gui_6_add_warns_of_a_second_runner_on_one_desktop() {
    let daemon = SimulatedDaemon::start_with_account();
    let add = |name, more: &[&str]| {
        let args = ["add", APP, "--stopped", "--name", name];
        warnings(&succeeds(&daemon, &[&args[..], more].concat()))
    };
    assert_eq!(add("web", &[]), "");
    assert_eq!(add("mac", &["--gui"]), "");
    let warning = add("app", &["--gui"]);
    assert!(warning.contains("2 runners share the desktop"), "{warning}");
    assert!(warning.contains("`mac` and `app`"), "{warning}");
    assert_eq!(add("api", &[]), "");
}

/// Everything that a person does with such a runner, and what they read meanwhile.
#[tokio::test]
async fn gui_4_gui_14_gui_16_what_a_person_reads_while_the_user_signs_in_and_out() {
    let daemon = SimulatedDaemon::start_with_account();
    let state = |name| status(&daemon, name)["state"].clone();
    let added = succeeds(&daemon, &["add", APP, "--gui", "--name=mac"]);
    assert_eq!(state("mac"), "blocked");
    let signed_in = succeeds(&daemon, &["pretend-session", "in", "ci"]);
    wait_until("the runner to start", async || state("mac") != "blocked").await;
    let signed_out = succeeds(&daemon, &["pretend-session", "out", "ci"]);
    wait_until("the runner to be blocked", async || {
        state("mac") == "blocked"
    })
    .await;
    assert_snapshot!(
        [
            warnings(&added),
            signed_in.to_string(),
            signed_out.to_string()
        ]
        .join("\n\n")
    );
    succeeds(&daemon, &["stop", "mac"]);
    assert_eq!(state("mac"), "stopped");
    let started = succeeds(&daemon, &["start", "mac"]);
    assert!(warnings(&started).contains("signed in"), "{started}");
    succeeds(&daemon, &["rm", "mac", "--yes"]);

    let unknown = daemon.run(&["pretend-session", "in", "nobody-here"]);
    assert_ne!(unknown.code, 0);
    assert!(unknown.stderr.contains("has no user"), "{unknown}");
}

#[tokio::test]
async fn gui_7_gui_8_add_and_doctor_say_what_a_mac_needs_only_while_it_does() {
    let daemon = SimulatedDaemon::start_with_account();
    let rules = |asks| SetPretendDesktopRulesRequest {
        asks_before_ui_tests: asks,
        file_vault: true,
        automatic_login: String::new(),
    };
    // Nothing is said while no runner has a desktop.
    daemon.set_desktop_rules(rules(Some(true))).await;
    let web = succeeds(&daemon, &["add", APP, "--stopped", "--name=web"]);
    assert_eq!(warnings(&web), "");
    let doctor = succeeds(&daemon, &["doctor", "--json"]);
    let doctor: Value = serde_json::from_str(&doctor.stdout).unwrap();
    assert_eq!(doctor["notes"], Value::Array(vec![]));

    let mac = succeeds(&daemon, &["add", APP, "--gui", "--stopped", "--name=mac"]);
    let warning = warnings(&mac);
    let command = "`sudo automationmodetool enable-automationmode-without-authentication`";
    assert!(warning.contains(command), "{mac}");
    let doctor = daemon.run(&["doctor"]);
    assert_eq!(doctor.code, 5, "{doctor}");
    assert_snapshot!("gui_8_doctor", doctor);

    for asks in [Some(false), None] {
        daemon.set_desktop_rules(rules(asks)).await;
        let doctor = succeeds(&daemon, &["doctor"]);
        assert!(!doctor.stdout.contains("GUI-8"), "{doctor}");
        // It is a note, so all is well.
        assert!(doctor.stdout.contains("All is well"), "{doctor}");
        assert!(doctor.stdout.contains("GUI-7: After a restart"), "{doctor}");
        let name = format!("--name=app-{}", asks.is_some());
        let app = succeeds(&daemon, &["add", APP, "--gui", "--stopped", &name]);
        assert!(!warnings(&app).contains("automationmodetool"), "{app}");
    }
}
