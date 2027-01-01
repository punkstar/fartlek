//! What every screen does. What one screen does is in a module of its own.

mod acts;
mod adding;
mod dashboard;
mod doctor;
mod fallback;
mod header;
mod jobs;
mod log;
mod palette;
mod repairing;
mod runner;

use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use fartlek_api::daemon::v1::GetInfoResponse;
use fartlek_api::daemon::v1::watch_response::Event as Said;
use insta::assert_snapshot;
use ratatui::style::Modifier;

use crate::testing::{Screen, both, has, has_color, named, reached, simulated};
use crate::{Message, Trouble};

fn not_installed() -> Trouble {
    Trouble {
        what: "reach the daemon".to_owned(),
        why: "it is not installed".to_owned(),
        next: "Install it with `sudo fartlek daemon install`.".to_owned(),
    }
}

#[test]
fn tui_2_the_first_frame_needs_no_daemon() {
    assert_snapshot!(both(|_| {}));
}

#[test]
fn tui_2_a_list_that_is_not_complete_is_not_shown() {
    let mut screen = Screen::new(80, 24);
    screen.tell(reached(GetInfoResponse::default()));
    screen.hear(Said::Runner(named("web")));
    assert!(screen.text().contains("Connecting to the daemon"));
    screen.list(vec![named("api")]);
    assert!(screen.text().contains("2 runners"));
}

#[test]
fn tui_1_what_the_daemon_says_is_on_the_next_frame() {
    let mut screen = Screen::new(80, 24);
    screen.connect(vec![named("web")]);
    assert!(screen.text().contains("1 runner"));
    screen.hear(Said::Runner(named("api")));
    assert!(screen.text().contains("2 runners"));
    screen.hear(Said::DeletedRunner("web".to_owned()));
    assert!(screen.text().contains("1 runner"));
}

#[test]
fn tui_25_without_a_daemon_it_says_what_to_run() {
    assert_snapshot!(both(|screen| {
        screen.tell(Message::Unreachable(not_installed()));
    }));
}

/// The words are the CLI's for a Mac, where nobody is told to join a group (CLI-14).
#[test]
fn tui_25_cli_14_whoever_may_not_use_the_daemon_is_told_who_may() {
    assert_snapshot!(both(|screen| {
        screen.tell(Message::Unreachable(Trouble {
            why: "it refused this user: only administrators of this Mac can use Fartlek".to_owned(),
            next: "Sign in as an administrator, or ask one to do this.".to_owned(),
            ..not_installed()
        }));
    }));
}

#[test]
fn tui_25_it_connects_by_itself_once_the_daemon_is_there() {
    let mut screen = Screen::new(80, 24);
    screen.tell(Message::Unreachable(not_installed()));
    screen.connect(vec![named("web")]);
    assert!(screen.text().contains("daemon ● running"));
    assert!(screen.text().contains("1 runner"));
}

#[test]
fn tui_25_a_daemon_that_went_away_leaves_nothing_old_on_the_screen() {
    let mut screen = Screen::new(80, 24);
    screen.connect(vec![named("web")]);
    screen.tell(Message::Lost);
    assert!(screen.text().contains("Connecting to the daemon again"));
    screen.tell(Message::Unreachable(Trouble {
        why: "it is not running".to_owned(),
        next: "Start it with `sudo fartlek daemon restart`.".to_owned(),
        ..not_installed()
    }));
    assert_snapshot!(screen.frame());
}

#[test]
fn tui_1_a_screen_that_fell_behind_says_so_and_catches_up() {
    let mut screen = Screen::new(80, 24);
    screen.connect(vec![named("web"), named("api")]);
    screen.tell(Message::FellBehind);
    // What was known stays there until all of it is known anew.
    screen.hear(Said::Runner(named("web")));
    assert!(screen.text().contains("catching up"));
    assert!(screen.text().contains("2 runners"));
    screen.list(vec![]);
    assert!(screen.text().contains("daemon ● running"));
    assert!(screen.text().contains("1 runner"));
}

#[test]
fn tui_70_the_help_lists_every_key() {
    assert_snapshot!(both(|screen| screen.press("?")));
}

#[test]
fn tui_3_the_help_opens_and_closes_with_the_same_key() {
    let mut screen = Screen::new(80, 24);
    let before = screen.frame();
    for close in ["?", "esc"] {
        screen.press("?");
        assert!(screen.text().contains("Everywhere"));
        screen.press(close);
        assert_eq!(screen.frame(), before, "{close}");
    }
}

#[test]
fn tui_5_esc_goes_back_and_never_leaves() {
    let mut screen = Screen::new(80, 24);
    screen.press("? esc esc esc");
    assert!(!screen.app.is_leaving());
}

#[test]
fn tui_5_q_and_ctrl_c_leave_from_any_screen() {
    for (keys, width) in [
        ("q", 80),
        ("ctrl-c", 80),
        ("? q", 80),
        ("? ctrl-c", 80),
        ("q", 20),
        ("ctrl-c", 20),
    ] {
        let mut screen = Screen::new(width, 24);
        screen.press(keys);
        assert!(screen.app.is_leaving(), "{keys} at {width}");
    }
}

#[test]
fn tui_81_a_key_that_is_let_go_or_held_with_alt_does_nothing() {
    let mut screen = Screen::new(80, 24);
    let q = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE);
    screen.report(Event::Key(KeyEvent {
        kind: KeyEventKind::Release,
        ..q
    }));
    screen.report(Event::Key(KeyEvent {
        modifiers: KeyModifiers::ALT,
        ..q
    }));
    assert!(!screen.app.is_leaving());
}

#[test]
fn tui_4_the_keys_at_the_bottom_can_be_clicked() {
    for (width, height) in [(80, 24), (120, 40)] {
        let mut screen = Screen::new(width, height);
        screen.click("? help");
        assert!(screen.text().contains("Everywhere"));
        screen.click("q quit");
        assert!(screen.app.is_leaving());
    }
}

/// Sixty columns by fifteen rows is the smallest that shows anything.
#[test]
fn tui_7_a_small_window_says_so_and_recovers() {
    let mut screen = Screen::new(80, 24);
    let before = screen.frame();
    let mut page = String::new();
    for (width, height) in [(59, 15), (60, 14), (12, 3)] {
        screen.resize(width, height);
        page += &screen.frame();
    }
    assert_snapshot!(page);
    screen.resize(80, 24);
    assert_eq!(screen.frame(), before);
    screen.resize(60, 15);
    assert!(!screen.text().contains("too small"));
}

#[test]
fn tui_7_every_size_can_be_drawn() {
    let mut screen = Screen::new(80, 24);
    screen.tell(Message::Unreachable(not_installed()));
    for keys in ["", "?"] {
        screen.press(keys);
        for width in (0..130).step_by(3) {
            for height in 0..30 {
                screen.resize(width, height);
                screen.draw();
            }
        }
    }
}

#[test]
fn tui_7_without_colour_everything_is_still_said() {
    let frames = [true, false].map(|color| {
        let mut screen = Screen::with_color(80, 24, color);
        screen.tell(Message::Unreachable(not_installed()));
        (screen.text(), screen.draw())
    });
    assert_eq!(frames[0].0, frames[1].0);
    assert!(has_color(&frames[0].1));
    assert!(!has_color(&frames[1].1));
    // What is not a colour stays.
    assert!(has(&frames[1].1, Modifier::BOLD));
}

#[test]
fn tui_12_only_work_in_progress_moves() {
    let mut screen = Screen::new(80, 24);
    let moves = |screen: &mut Screen| {
        let before = screen.frame();
        screen.wait(Duration::from_millis(100));
        (screen.app.moves_in().is_some(), screen.frame() != before)
    };
    assert_eq!(moves(&mut screen), (true, true));
    screen.tell(Message::Unreachable(not_installed()));
    assert_eq!(moves(&mut screen), (false, false));
    // GitHub is still asked.
    screen.tell(reached(GetInfoResponse::default()));
    assert_eq!(moves(&mut screen), (true, true));
    screen.connect(vec![]);
    assert_eq!(moves(&mut screen), (false, false));
}

#[test]
fn dmn_4_a_pretend_machine_is_called_one() {
    let mut screen = Screen::new(120, 40);
    screen.tell(reached(simulated()));
    assert!(screen.text().contains("a pretend machine"));
    assert!(!screen.text().contains("mini.local"));
}

/// Whatever comes from outside is text, and never an instruction to the terminal.
#[test]
fn tui_8_nothing_that_is_shown_can_control_the_terminal() {
    let mut screen = Screen::new(80, 24);
    screen.tell(Message::Unreachable(Trouble {
        why: "\x1b[2J\u{7}it broke".to_owned(),
        ..not_installed()
    }));
    let frame = screen.draw();
    let mut symbols = frame.content().iter().map(|cell| cell.symbol());
    assert!(symbols.all(|symbol| !symbol.contains(char::is_control)));
}
