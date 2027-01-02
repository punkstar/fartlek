//! The terminal interface in a real terminal. What each screen shows is tested in `fartlek-tui`, without
//! one.

use std::time::Duration;

use fartlek_api::simulation::v1::tell_pretend_runner_request::Order;
use fartlek_api::simulation::v1::{
    GithubFault, LoseRegistration, PrintLines, SetPretendVolumeConditionRequest,
};
use rustix::process::Signal;

use crate::adding::app;
use crate::harness::{SimulatedDaemon, Window, fartlek};
use crate::removing::on_github;
use crate::running::wait_until;

#[test]
fn tui_1_without_arguments_it_opens_and_shows_the_machine() {
    let daemon = SimulatedDaemon::start_with_runners();
    let window = Window::open(daemon.command(&[]));
    window.wait_for("daemon ●");
    window.wait_for("6 runners");
    // The fake GitHub's own person. The one who runs this is not even looked for.
    window.wait_for("daemon ● · storage ● 412 GB free · github ●");
    window.wait_for("a pretend machine");
    window.type_in("q");
    let left = window.finish();
    assert!(left.status.success());
    // Nothing of it stays behind.
    assert_eq!(left.emulator.screen().contents(), "");
}

/// The one that the program itself says it is.
#[test]
fn tui_26_it_shows_the_version_that_the_command_line_prints() {
    let printed = fartlek(&["--version"]).run();
    let version = printed.stdout.trim();
    assert!(version.starts_with("fartlek "), "{printed}");
    let dir = tempfile::tempdir().unwrap();
    let window = Window::open(fartlek(&[]).socket(&dir.path().join("none.sock")));
    window.resize(120, 40);
    window.wait_for(&format!("{version} · "));
    window.type_in("q");
    window.finish();
}

/// The whole way from the pretend machine to the screen.
#[tokio::test]
async fn tui_1_the_dashboard_shows_what_happens_while_it_is_open() {
    let daemon = SimulatedDaemon::start_with_account();
    let window = Window::open(daemon.command(&[]));
    window.wait_for("Press a to add the first runner.");
    let shown = daemon.run(&["add", "pretend-person/app", "--name", "web"]);
    assert_eq!(shown.code, 0, "{shown}");
    window.wait_for("● idle");
    let job = Order::StartJob("build / test".to_owned());
    daemon.tell("web", job).await;
    window.wait_for("build / test");
    window.wait_for("1 runner · 1 busy");
    daemon.plug("away");
    window.wait_for("needs its storage back");
    window.wait_for("storage ▲ not there");
    window.wait_for("1 needs you");
    daemon.plug("back");
    window.wait_for("● idle");
    window.type_in("q");
    window.finish();
}

#[test]
fn tui_25_it_connects_by_itself_once_the_daemon_is_there() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("daemon.sock");
    let window = Window::open(fartlek(&[]).socket(&socket));
    window.wait_for("Could not reach the daemon, because it is not running");
    let daemon = SimulatedDaemon::start_in(dir.path());
    window.wait_for("daemon ●");

    drop(daemon);
    window.wait_for("Could not reach the daemon");
    window.wait_for("The runners go on without the daemon.");
    let _daemon = SimulatedDaemon::start_in(dir.path());
    window.wait_for("daemon ●");
}

/// It says what it waited for, and what was there instead.
#[test]
#[should_panic(expected = "waited for the program to end:\n fartlek")]
fn tui_81_a_test_does_not_wait_for_ever_for_a_program_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let window = Window::open(fartlek(&[]).socket(&dir.path().join("none.sock")));
    window.wait_for("? help");
    window.finish_within(Duration::from_millis(100));
}

/// A way for the program to end, and its name.
type Ending<'a> = (&'a str, &'a dyn Fn(&Window));

#[test]
fn tui_8_the_terminal_is_as_it_was_however_the_program_ends() {
    let dir = tempfile::tempdir().unwrap();
    let endings: [Ending; 5] = [
        ("q", &|window| window.type_in("q")),
        ("Ctrl-C", &|window| window.type_in("\x03")),
        ("SIGTERM", &|window| window.signal(Signal::TERM)),
        ("SIGINT", &|window| window.signal(Signal::INT)),
        ("SIGHUP", &|window| window.signal(Signal::HUP)),
    ];
    for (name, end) in endings {
        let window = Window::open(fartlek(&[]).socket(&dir.path().join("none.sock")));
        window.wait_for("? help");
        end(&window);
        assert!(window.finish().status.success(), "{name}");
    }
}

#[test]
fn tui_7_the_window_can_change_its_size() {
    let dir = tempfile::tempdir().unwrap();
    let window = Window::open(fartlek(&[]).socket(&dir.path().join("none.sock")));
    window.wait_for("? help");
    window.resize(50, 20);
    window.wait_for("It is 50 by 20, and Fartlek needs 60 by 15.");
    window.resize(100, 30);
    window.wait_for("? help");
    window.wait_without("too small");
    window.type_in("q");
    window.finish();
}

/// The key opens the help and closes it again. Before F-073 about 7 in 200 did nothing until another key
/// was pressed.
#[test]
fn tui_7_a_key_that_is_pressed_as_the_window_changes_its_size_is_acted_on() {
    let dir = tempfile::tempdir().unwrap();
    let window = Window::open(fartlek(&[]).socket(&dir.path().join("none.sock")));
    window.wait_for("? help");
    for _ in 0..100 {
        window.at_once(|| {
            window.resize(100, 30);
            window.type_in("?");
        });
        window.wait_for("show every key, or hide them again");
        window.at_once(|| {
            window.resize(80, 24);
            window.type_in("?");
        });
        window.wait_without("show every key, or hide them again");
    }
    window.type_in("q");
    window.finish();
}

#[test]
fn tui_7_no_color_is_obeyed() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("none.sock");
    let has_color = |command: &[&str], no_color: &str| {
        let command = fartlek(command).socket(&socket).env("NO_COLOR", no_color);
        let window = Window::open(command);
        window.wait_for("▲ Could not reach the daemon");
        let emulator = window.emulator.lock().unwrap();
        let screen = emulator.screen();
        let mut cells = (0..24).flat_map(|y| (0..80).map(move |x| (y, x)));
        cells.any(|(y, x)| screen.cell(y, x).unwrap().fgcolor() != vt100::Color::Default)
    };
    assert!(has_color(&[], ""));
    assert!(!has_color(&[], "1"));
    assert!(!has_color(&["--no-color"], ""));
    assert!(has_color(&["--color", "always"], "1"));
}

#[test]
fn a_terminal_that_can_do_nothing_gets_the_help() {
    let shown = fartlek(&[]).stdin_on_terminal().stdout_on_terminal(80);
    let shown = shown.env("TERM", "dumb").run();
    assert_eq!(shown.code, 0);
    assert!(shown.stdout.contains("Usage: fartlek"), "{shown}");
}

#[test]
fn without_a_keyboard_it_prints_the_help() {
    let shown = fartlek(&[]).stdout_on_terminal(80).run();
    assert!(shown.stdout.contains("Usage:"), "{shown}");
}

/// Everything that `fartlek status <name>` prints is in the overview.
#[test]
fn tui_30_the_overview_shows_what_status_shows() {
    let daemon = SimulatedDaemon::start_with_runners();
    // One that has failed, which is the first in the list, and one that is well.
    for (name, open) in [("api", "\r"), ("ios-app-2", "/ios-app-2\r\r")] {
        let status = daemon.run(&["status", name]);
        assert_eq!(status.code, 0, "{status}");
        let window = Window::open(daemon.command(&[]));
        window.resize(120, 40);
        window.wait_for("6 runners");
        window.type_in(open);
        window.wait_for("Should be");
        let shown = words(&window.text());
        for line in status.stdout.lines() {
            let line = words(line);
            // The name stands alone at the top, and time goes on.
            let line = match line.split_once(' ') {
                Some(("Name", name)) => name,
                Some(("State", state)) => state.split(" for ").next().unwrap_or(state),
                _ => &line,
            };
            assert!(shown.contains(line), "no {line:?}:\n{}", window.text());
        }
        window.type_in("q");
        window.finish();
    }
}

/// From what a runner prints to the list, while it is on the screen.
#[tokio::test]
async fn tui_31_the_jobs_come_from_the_daemon_and_follow_what_happens() {
    let daemon = SimulatedDaemon::start_with_account();
    let shown = daemon.run(&["add", "pretend-person/app", "--name", "web"]);
    assert_eq!(shown.code, 0, "{shown}");
    let window = Window::open(daemon.command(&[]));
    window.wait_for("● idle");
    window.type_in("\r2");
    window.wait_for("web has run no job in the last 90 days.");
    let job = |name: &str| Order::StartJob(name.to_owned());
    let finish = |result: &str| Order::FinishJob(result.to_owned());
    daemon.tell("web", job("build / test")).await;
    window.wait_for("◆ running    build / test");
    daemon.tell("web", finish("Succeeded")).await;
    window.wait_for("✓ succeeded  build / test");
    daemon.tell("web", job("deploy")).await;
    daemon.tell("web", finish("Failed")).await;
    window.wait_for("✗ failed     deploy");
    window.wait_for("2 jobs · 1 failed");
    window.wait_for("How long the last 2 jobs took");
    window.type_in("q");
    window.finish();
}

#[tokio::test]
async fn tui_32_the_log_comes_from_the_daemon_and_is_followed() {
    let daemon = SimulatedDaemon::start_with_account();
    let shown = daemon.run(&["add", "pretend-person/app", "--name", "web"]);
    assert_eq!(shown.code, 0, "{shown}");
    let window = Window::open(daemon.command(&[]));
    window.wait_for("● idle");
    window.type_in("l");
    window.wait_for("Listening for Jobs");
    window.wait_for("following");
    let print = |text: &str| Order::Print(text.as_bytes().to_vec());
    daemon.tell("web", print("\x1b[2Jfirst\nsecond\n")).await;
    window.wait_for("\\u{1b}[2Jfirst");
    window.wait_for("second");
    window.type_in("f");
    window.wait_for("paused");
    daemon.tell("web", print("third\n")).await;
    window.wait_for("third");
    window.type_in("f");
    window.wait_for("following");
    let shown = daemon.run(&["rm", "web", "--yes"]);
    assert_eq!(shown.code, 0, "{shown}");
    window.wait_for("the runner was removed");
    window.wait_for("third");
    window.type_in("q");
    window.finish();
}

/// From a process that prints as fast as it can to the screen.
#[tokio::test]
async fn tui_33_a_runner_that_prints_100000_lines_is_kept_up_with() {
    let daemon = SimulatedDaemon::start_with_account();
    let shown = daemon.run(&["add", "pretend-person/app", "--name", "web"]);
    assert_eq!(shown.code, 0, "{shown}");
    let window = Window::open(daemon.command(&[]));
    window.wait_for("● idle");
    window.type_in("l");
    window.wait_for("Listening for Jobs");
    let lines = PrintLines {
        count: 100_000,
        length: 100,
    };
    daemon.tell("web", Order::PrintLines(lines)).await;
    window.wait_for("line 100000.");
    window.type_in("g");
    window.wait_for("older ones: `fartlek logs web`");
    window.type_in("q");
    window.finish();
}

fn with_web() -> SimulatedDaemon {
    let daemon = SimulatedDaemon::start_with_account();
    let shown = daemon.run(&["add", "pretend-person/app", "--name", "web"]);
    assert_eq!(shown.code, 0, "{shown}");
    daemon
}

#[tokio::test]
async fn tui_50_a_runner_is_stopped_started_and_restarted() {
    let daemon = with_web();
    let window = Window::open(daemon.command(&[]));
    window.wait_for("● idle");
    window.type_in("s");
    window.wait_for("● Stopped web.");
    window.wait_for("○ stopped");
    window.type_in("s");
    window.wait_for("● Started web.");
    window.wait_for("● idle");
    window.type_in("r");
    window.wait_for("● Restarted web.");
    window.wait_for("● idle");

    let job = Order::StartJob("build / test".to_owned());
    daemon.tell("web", job).await;
    window.wait_for("◆ busy");
    window.type_in("s");
    window.wait_for("web runs the job build / test.");
    window.type_in("N");
    window.wait_for("○ stopped");
    window.type_in("q");
    window.finish();
}

/// The daemon goes on with it, and so does the screen.
#[tokio::test]
async fn tui_50_tui_52_a_stop_that_waits_for_a_job_outlives_the_daemon() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = SimulatedDaemon::start_with(dir.path(), &["--empty"]);
    daemon.adopt_ci();
    let shown = daemon.run(&["add", "pretend-person/app", "--name", "web"]);
    assert_eq!(shown.code, 0, "{shown}");
    let window = Window::open(daemon.command(&[]));
    window.wait_for("● idle");
    let job = Order::StartJob("build / test".to_owned());
    daemon.tell("web", job).await;
    window.wait_for("◆ busy");
    window.type_in("s");
    window.wait_for("After this job");
    window.type_in("a");
    window.wait_for("Stopping web: Wait for its job to end");
    drop(daemon);
    window.wait_for("Stopping web goes on when the daemon is back.");
    let daemon = SimulatedDaemon::start_in(dir.path());
    window.wait_for("Stopping web: Wait for its job to end");
    daemon
        .tell("web", Order::FinishJob("Succeeded".to_owned()))
        .await;
    window.wait_for("● Stopped web.");
    window.wait_for("○ stopped");
    window.type_in("q");
    window.finish();
}

/// Here, and on GitHub.
#[tokio::test]
async fn tui_51_a_runner_is_removed_after_a_yes() {
    let daemon = with_web();
    let window = Window::open(daemon.command(&[]));
    window.wait_for("● idle");
    window.type_in("d");
    window.wait_for("- remove its registration with pretend-person/app from GitHub");
    window.type_in("n");
    window.wait_without("Remove web?");
    assert_eq!(on_github(&daemon).await, ["web"]);
    window.type_in("d");
    window.wait_for("y  Remove");
    window.type_in("y");
    window.wait_for("● Removed web.");
    window.wait_for("Press a to add the first runner.");
    assert!(on_github(&daemon).await.is_empty());
    window.type_in("q");
    window.finish();
}

#[tokio::test]
async fn tui_51_tui_50_a_busy_runner_is_removed_when_its_job_has_ended_or_now() {
    for answer in ["a", "N"] {
        let daemon = with_web();
        let window = Window::open(daemon.command(&[]));
        window.wait_for("● idle");
        let job = Order::StartJob("build / test".to_owned());
        daemon.tell("web", job).await;
        window.wait_for("◆ busy");
        window.type_in("d");
        window.wait_for("After this job");
        window.type_in(answer);
        if answer == "a" {
            window.wait_for("Removing web: Wait for its job to end");
            assert_eq!(on_github(&daemon).await, ["web"]);
            let ended = Order::FinishJob("Succeeded".to_owned());
            daemon.tell("web", ended).await;
        }
        window.wait_for("● Removed web.");
        assert!(on_github(&daemon).await.is_empty());
        window.type_in("q");
        window.finish();
    }
}

/// Here, and on GitHub.
#[tokio::test]
async fn tui_50_the_labels_of_a_runner_are_set() {
    let daemon = with_web();
    let window = Window::open(daemon.command(&[]));
    window.wait_for("● idle");
    window.type_in("L");
    window.wait_for("Labels of web");
    window.type_in("gpu, big\r");
    window.wait_for("● Labelled web.");
    window.type_in("\r");
    window.wait_for("big, gpu");
    let known = daemon.github().runners(&app()).await.expect("the runners");
    let labels: Vec<_> = known[0].labels.iter().map(|label| &*label.name).collect();
    assert!(
        labels.contains(&"gpu") && labels.contains(&"big"),
        "{labels:?}"
    );
    window.type_in("q");
    window.finish();
}

/// GitHub has nobody to give them to.
#[tokio::test]
async fn tui_50_tui_52_labels_that_github_does_not_get_are_said_to_be_missing_there() {
    let daemon = with_web();
    let github = daemon.github();
    let known = github.runners(&app()).await.expect("the runners");
    github
        .forget_runner(&app(), known[0].id)
        .await
        .expect("gone");
    let window = Window::open(daemon.command(&[]));
    window.wait_for("web");
    window.type_in("L");
    window.wait_for("Labels of web");
    window.type_in("gpu\r");
    window.wait_for("Could not give the runner `web` its labels on GitHub");
    window.wait_for("`fartlek repair web`");
    window.type_in("q");
    window.finish();
}

/// Nothing was removed, and the message is the one of `fartlek rm`.
#[tokio::test]
async fn run_63_tui_52_a_removal_that_github_refuses_leaves_the_runner() {
    let daemon = with_web();
    let window = Window::open(daemon.command(&[]));
    window.wait_for("● idle");
    window.type_in("d");
    window.wait_for("y  Remove");
    let forget = "DELETE /repos/{owner}/{repo}/actions/runners/{id}";
    daemon.break_github(forget, GithubFault::Refuse).await;
    window.type_in("y");
    window.wait_for("Could not remove the runner `web`");
    window.wait_for("`fartlek rm web");
    window.wait_for("Esc dismisses this.");
    window.wait_for("● idle");
    assert_eq!(on_github(&daemon).await, ["web"]);
    window.type_in("q");
    window.finish();
}

/// All that `fartlek doctor` lists is on the page, and nothing that it does not.
#[tokio::test]
async fn tui_60_d_shows_what_doctor_finds() {
    let daemon = SimulatedDaemon::start_with_runners();
    let found = daemon.run(&["doctor", "--json"]);
    let found: serde_json::Value = serde_json::from_str(&found.stdout).unwrap();
    let findings = found["findings"].as_array().unwrap();
    assert!(!findings.is_empty(), "{found}");
    let window = Window::open(daemon.command(&[]));
    window.resize(200, 80);
    // The dashboard says so by itself.
    window.wait_for("D shows them");
    window.type_in("D");
    // The dashboard has the same count. These keys are drawn last.
    window.wait_for("j down · k up · ? help");
    window.wait_for(&format!("{} need you", findings.len()));
    let shown = words(&window.text());
    for finding in findings {
        for part in ["rule", "what", "why", "next"] {
            let text = words(finding[part].as_str().unwrap());
            assert!(shown.contains(&text), "no {text:?}:\n{}", window.text());
        }
    }
    window.type_in("q");
    window.finish();
}

/// What GitHub says the person can add runners for, and what it says about one that they cannot.
#[tokio::test]
async fn tui_40_tui_43_a_target_is_chosen_from_what_github_says() {
    let daemon = SimulatedDaemon::start_with_account();
    let window = Window::open(daemon.command(&[]));
    window.wait_for("Press a to add the first runner.");
    window.type_in("a");
    window.wait_for("pretend-person/app");
    window.wait_for("pretend-org (org)");
    assert!(!window.text().contains("someone-else/library"));
    window.type_in("someone-else/library\r");
    window.wait_for("Could not add a runner for someone-else/library");
    // Written in another way, and shown in GitHub's.
    window.type_in(&"\x7f".repeat(20));
    window.wait_for("4 of 4");
    window.type_in("PERSON\r");
    window.wait_for("Add a runner for pretend-person/app");
    window.type_in("\x03");
    window.finish();
}

/// The whole way, and what is on GitHub in the end.
#[tokio::test]
async fn tui_41_tui_42_runners_are_added() {
    let daemon = SimulatedDaemon::start_with_account();
    let window = Window::open(daemon.command(&[]));
    window.wait_for("Press a to add the first runner.");
    // One, with everything as it is filled in.
    window.type_in("a");
    window.wait_for("4 of 4");
    window.type_in("person\r");
    window.wait_for("Add a runner for pretend-person/app");
    window.type_in("\r\r\r\r\r\r");
    window.wait_for("● Added app.");
    window.wait_for("● idle");
    // Several, of which some have to wait.
    window.type_in("a");
    window.wait_for("4 of 4");
    window.type_in("person\r");
    window.wait_for("fartlek add pretend-person/app --name app-2 --account ci");
    window.type_in("\t\t\t\tbig\t\x7f6\r");
    window.wait_for("● Added 6 runners.");
    window.wait_for("7 runners");
    let shown = daemon.run(&["ls", "--json"]);
    let shown: serde_json::Value = serde_json::from_str(&shown.stdout).unwrap();
    let runners = shown["runners"].as_array().unwrap();
    let pool = runners.iter().filter(|runner| runner["pool"] == "app-2");
    let pool: Vec<_> = pool.collect();
    assert_eq!(pool.len(), 6);
    assert!(
        pool.iter()
            .all(|runner| runner["labels"] == serde_json::json!(["big"]))
    );
    assert_eq!(on_github(&daemon).await.len(), 7);
    window.type_in("q");
    window.finish();
}

/// It waits for its account's user, as one from `fartlek add --gui` does.
#[test]
fn tui_44_gui_1_gui_4_a_runner_is_added_with_a_desktop() {
    let daemon = SimulatedDaemon::start_with_account();
    let window = Window::open(daemon.command(&[]));
    window.wait_for("Press a to add the first runner.");
    window.type_in("a");
    window.wait_for("4 of 4");
    window.type_in("person\r");
    window.wait_for("Add a runner for pretend-person/app");
    window.type_in("\t\t\t\x1b[C");
    window.wait_for("--name app --account ci --gui");
    window.type_in("\t\t\r");
    window.wait_for("● Added app.");
    window.wait_for("needs a desktop session");
    let list = daemon.run(&["ls"]);
    assert!(list.stdout.contains("ci (gui)"), "{list}");
    let shown = daemon.run(&["pretend-session", "in", "ci"]);
    assert_eq!(shown.code, 0, "{shown}");
    window.wait_for("● idle");
    window.type_in("q");
    window.finish();
}

/// On a machine without an account, with the keys alone.
#[test]
fn tui_45_lnx_1_lnx_3_lnx_60_a_linux_runner_is_added() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = SimulatedDaemon::start_with(dir.path(), &["--empty"]);
    let window = Window::open(daemon.command(&[]));
    window.wait_for("Press a to add the first runner.");
    window.type_in("a");
    window.wait_for("4 of 4");
    window.type_in("person\r");
    window.wait_for("a new Linux machine for each job");
    // The other processor.
    window.type_in("\t\x1b[C");
    window.wait_for("x64, for Intel");
    window.type_in("\t\t\t8GB");
    window.wait_for("--linux --arch x64 --name app --memory 8GB");
    window.type_in("\t\t\t\t\r");
    window.wait_for("● Added app.");
    window.wait_for("● idle");
    let shown = daemon.run(&["status", "app", "--json"]);
    let shown: serde_json::Value = serde_json::from_str(&shown.stdout).unwrap();
    let shown = &shown["runners"][0];
    assert_eq!(shown["linux"], true, "{shown}");
    assert_eq!(shown["arch"], "x64", "{shown}");
    assert_eq!(shown["machine"]["memory"], 8_u64 << 30, "{shown}");
    window.type_in("q");
    window.finish();
}

#[test]
fn tui_43_tui_45_a_missing_account_is_said_and_the_form_goes_on_by_itself() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = SimulatedDaemon::start_with(dir.path(), &["--empty"]);
    let window = Window::open(daemon.command(&[]));
    window.wait_for("Press a to add the first runner.");
    window.type_in("a");
    window.wait_for("4 of 4");
    window.type_in("person\r");
    window.wait_for("a new Linux machine for each job");
    window.type_in("\x1b[C");
    window.wait_for("this machine has no account");
    daemon.adopt_ci();
    window.wait_for("--name app --account ci");
    window.type_in("\x03");
    window.finish();
}

/// What `fartlek setup` does in another window is seen here, as the page says.
#[test]
fn tui_24_a_machine_is_set_up_while_the_dashboard_is_open() {
    let daemon = SimulatedDaemon::start();
    let window = Window::open(daemon.command(&[]));
    window.wait_for("`fartlek setup`");
    let shown = daemon.run(&["setup", "--yes", "--no-runner"]);
    assert_eq!(shown.code, 0, "{shown}");
    window.wait_without("`fartlek setup`");
    window.wait_for("Press a to add the first runner.");
    let shown = daemon.run(&["setup", "--yes", "--runner", "pretend-person/app"]);
    assert_eq!(shown.code, 0, "{shown}");
    window.wait_for("● idle");
    window.type_in("q");
    window.finish();
}

#[tokio::test]
async fn tui_71_an_action_and_a_runner_are_found_by_a_few_letters() {
    let daemon = with_web();
    let window = Window::open(daemon.command(&[]));
    window.wait_for("● idle");
    window.type_in(":rest");
    window.wait_for("1 of ");
    window.type_in("\r");
    window.wait_for("● Restarted web.");
    window.type_in("\x10we");
    window.wait_for("idle · pretend-person/app");
    window.type_in("\r");
    window.wait_for("Should be");
    window.type_in("q");
    window.finish();
}

/// GitHub forgot it, and has it again afterwards.
#[tokio::test]
async fn tui_71_run_42_a_runner_that_lost_its_registration_is_repaired_from_the_palette() {
    let daemon = with_web();
    let window = Window::open(daemon.command(&[]));
    window.wait_for("● idle");
    window.type_in(":repair\r");
    window.wait_for("because nothing is wrong with it");
    window.type_in("\x1b");
    window.wait_for("● idle");
    let known = daemon.github().runners(&app()).await.expect("the runners");
    let forgotten = daemon.github().forget_runner(&app(), known[0].id).await;
    forgotten.expect("gone");
    let lose = Order::LoseRegistration(LoseRegistration {});
    daemon.tell("web", lose).await;
    window.wait_for("✗ failed");
    window.type_in(":repair\r");
    window.wait_for("register it with pretend-person/app again");
    window.type_in("y");
    window.wait_for("● Repaired web.");
    window.wait_for("● idle");
    assert_eq!(on_github(&daemon).await, ["web"]);
    window.type_in("q");
    window.finish();
}

/// From the palette to the fake GitHub, with a slip before it.
#[tokio::test]
async fn tui_72_tui_73_tui_74_the_fallback_action_s_token_is_saved_from_the_palette() {
    let daemon = with_web();
    let window = Window::open(daemon.command(&[]));
    window.wait_for("● idle");
    window.type_in(":fallback\r");
    window.wait_for("This is a simulation");
    window.type_in("ghp_not_a_real_token\r");
    window.wait_for("because it is not a fine-grained");
    let token = fartlek_github::fake::check_token_for("pretend-person");
    window.type_in(&format!("{token}\r"));
    window.wait_for("is saved. In a workflow");
    let again = daemon.run(&["fallback", "token", "pretend-person/app", "--dry-run"]);
    assert!(again.stdout.contains("replace the secret"), "{again}");
    window.type_in("\x1b");
    window.wait_for("● idle");
    window.type_in(":fallback\r");
    window.wait_for("Saving replaces it.");
    window.type_in("\x03");
    window.finish();
}

/// From the pretend machine to the header, when the volume fills up while the screen is open.
#[tokio::test]
async fn tui_20_sto_34_the_header_shows_how_much_room_there_is() {
    let daemon = SimulatedDaemon::start_with_account();
    let window = Window::open(daemon.command(&[]));
    window.wait_for("storage ● 412 GB free");
    let nearly_full = SetPretendVolumeConditionRequest {
        free_bytes: Some(3_000_000_000),
        ..Default::default()
    };
    daemon.set_volume_condition(nearly_full).await;
    window.wait_for("storage ▲ 3.0 GB free");
    window.wait_for("storage: Only 3.0 GB free.");
    window.type_in("q");
    window.finish();
}

/// Whoever leaves at once has still pressed the key before.
#[tokio::test]
async fn tui_5_tui_50_what_was_asked_for_is_done_although_the_person_leaves() {
    let daemon = with_web();
    let window = Window::open(daemon.command(&[]));
    window.wait_for("● idle");
    window.type_in("sq");
    assert!(window.finish().status.success());
    wait_until("a runner that is stopped", async || {
        daemon
            .run(&["status", "web"])
            .stdout
            .contains("stopped for")
    })
    .await;
}

/// The text with one space between two words, however it was laid out.
fn words(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The whole way, and what the command line says of it.
#[test]
fn tui_61_acc_48_a_warning_is_accepted_and_that_is_taken_back() {
    let daemon = SimulatedDaemon::start_with_account();
    for target in ["pretend-person/app", "pretend-org/website"] {
        let added = daemon.run(&["add", target, "--stopped"]);
        assert_eq!(added.code, 0, "{added}");
    }
    let window = Window::open(daemon.command(&[]));
    window.resize(120, 40);
    window.wait_for("1 needs you");
    window.type_in("D");
    window.wait_for("needs you · ACC-44");
    window.type_in("a");
    window.wait_for("Which warning is fine as it is?");
    window.type_in("\r");
    window.wait_for("accepted · ACC-44");
    window.wait_for("All is well.");
    assert_eq!(daemon.run(&["doctor"]).code, 0);
    window.type_in("a");
    window.wait_for("Enter take back");
    window.type_in("\r");
    window.wait_for("needs you · ACC-44");
    assert_eq!(daemon.run(&["doctor"]).code, 5);
}
