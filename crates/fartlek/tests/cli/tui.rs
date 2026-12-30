//! The terminal interface in a real terminal. What each screen shows is tested in `fartlek-tui`, without
//! one.

use fartlek_api::simulation::v1::tell_pretend_runner_request::Order;
use rustix::process::Signal;

use crate::harness::{SimulatedDaemon, Window, fartlek};

#[test]
fn tui_1_without_arguments_it_opens_and_shows_the_machine() {
    let daemon = SimulatedDaemon::start_with_runners();
    let window = Window::open(daemon.command(&[]));
    window.wait_for("daemon ●");
    window.wait_for("6 runners");
    // The fake GitHub's own person. The one who runs this is not even looked for.
    window.wait_for("daemon ● · storage ● · github ●");
    window.wait_for("a pretend machine");
    window.type_in("q");
    let left = window.finish();
    assert!(left.status.success());
    // Nothing of it stays behind.
    assert_eq!(left.emulator.screen().contents(), "");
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
