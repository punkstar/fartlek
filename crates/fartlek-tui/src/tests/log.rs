//! The log in the view of a runner.

use std::time::Duration;

use crossterm::event::MouseEventKind;
use fartlek_api::daemon::v1::watch_response::Event as Said;
use fartlek_api::runners::v1::{LogPiece, ReadLogResponse, Runner};
use insta::assert_snapshot;

use crate::testing::{Screen, both, named};
use crate::wishes::{Answer, Wish};
use crate::{Message, Trouble};

/// These lines, one after the other.
fn more(lines: impl IntoIterator<Item = String>) -> Answer {
    let pieces = lines.into_iter().map(|line| LogPiece {
        text: line.into_bytes(),
        ..Default::default()
    });
    Answer::Log(ReadLogResponse {
        missed: false,
        pieces: pieces.collect(),
    })
}

/// `line 1`, `line 2` and so on.
fn numbered(numbers: std::ops::RangeInclusive<u32>) -> Answer {
    more(numbers.map(|number| format!("line {number}")))
}

fn marked(name: &str, mark: &str) -> Runner {
    Runner {
        mark: mark.to_owned(),
        ..named(name)
    }
}

/// Opens the log of `web` from the dashboard. The daemon has not answered yet.
fn open(screen: &mut Screen) {
    screen.connect(vec![marked("web", "fartlek-1")]);
    screen.press("l");
}

/// The same with this in it.
fn with(screen: &mut Screen, log: Answer) {
    open(screen);
    screen.answer(Answer::LogBegins);
    screen.answer(log);
}

/// The lines of the log that are in the window.
fn shown(screen: &Screen) -> Vec<String> {
    let text = screen.text();
    let lines = text.lines().skip(3);
    let lines = lines.take_while(|line| !line.starts_with('─'));
    lines.map(|line| line.trim().to_owned()).collect()
}

/// The first and the last of them.
fn edges(screen: &Screen) -> (String, String) {
    let shown = shown(screen);
    (shown[0].clone(), shown[shown.len() - 1].clone())
}

fn edges_are(screen: &Screen, first: u32, last: u32) {
    let expected = (format!("line {first}"), format!("line {last}"));
    assert_eq!(edges(screen), expected);
}

/// What a runner prints, with a line that is too long for any window here.
fn printed() -> Answer {
    let long = "2026-12-29 17:18:03Z: Job build-and-test / ios completed with result: Succeeded, and \
                this goes on for longer than anybody has a window for, so that the end is not shown";
    more(
        [
            "",
            "√ Connected to GitHub",
            "",
            "Current runner version: '2.334.0'",
            "2026-12-29 17:18:00Z: Listening for Jobs",
            "2026-12-29 17:18:02Z: Running job: build-and-test / ios",
            "\x1b[31mred\x1b[0m\tand a tab",
            long,
        ]
        .map(str::to_owned),
    )
}

#[test]
fn tui_32_the_log_shows_what_the_runner_printed() {
    assert_snapshot!(both(|screen| with(screen, printed())));
}

#[test]
fn tui_32_w_shows_all_of_a_long_line_and_cuts_it_again() {
    let mut screen = Screen::new(80, 24);
    with(&mut screen, printed());
    let cut = screen.frame();
    screen.press("w");
    assert_snapshot!(screen.frame());
    screen.press("w");
    assert_eq!(screen.frame(), cut);
}

#[test]
fn tui_32_it_follows_what_is_printed() {
    let mut screen = Screen::new(80, 24);
    with(&mut screen, numbered(1..=5));
    assert_eq!(
        shown(&screen)[..6],
        ["line 1", "line 2", "line 3", "line 4", "line 5", ""]
    );
    screen.answer(numbered(6..=100));
    edges_are(&screen, 83, 100);
    assert!(screen.text().contains("following"));
    // A line that is printed in parts.
    let part = |text: &str, continues| {
        Answer::Log(ReadLogResponse {
            missed: false,
            pieces: vec![LogPiece {
                text: text.into(),
                continues,
                ..Default::default()
            }],
        })
    };
    screen.answer(part("line ", true));
    assert_eq!(edges(&screen).1, "line");
    screen.answer(part("101", false));
    edges_are(&screen, 84, 101);
}

#[test]
fn tui_32_scrolling_up_pauses_and_says_that_newer_lines_wait() {
    let paused = |screen: &mut Screen| {
        with(screen, numbered(1..=100));
        screen.press("k k");
        screen.answer(numbered(101..=112));
    };
    assert_snapshot!(both(paused));
    let mut screen = Screen::new(80, 24);
    paused(&mut screen);
    edges_are(&screen, 81, 98);
    assert!(screen.text().contains("paused · ↓ 12 newer lines"));
    // They are not newer once they were seen.
    screen.press("j j j");
    edges_are(&screen, 84, 101);
    assert!(screen.text().contains("paused · ↓ 11 newer lines"));
    screen.press("k");
    assert!(screen.text().contains("paused · ↓ 11 newer lines"));
}

#[test]
fn tui_81_f_stops_following_and_starts_again() {
    let mut screen = Screen::new(80, 24);
    with(&mut screen, numbered(1..=100));
    screen.press("f");
    screen.answer(numbered(101..=101));
    edges_are(&screen, 83, 100);
    assert!(screen.text().contains("paused · ↓ 1 newer line"));
    screen.press("f");
    edges_are(&screen, 84, 101);
    screen.answer(numbered(102..=102));
    edges_are(&screen, 85, 102);
    assert!(!screen.text().contains("newer"));
}

#[test]
fn tui_81_tui_4_every_way_to_move_in_a_log_moves() {
    let mut screen = Screen::new(80, 24);
    with(&mut screen, numbered(1..=100));
    for (keys, first, follows) in [
        ("j", 83, true),
        ("k", 82, false),
        ("up", 81, false),
        ("j", 82, false),
        ("down", 83, false),
        // The end is not a reason to follow.
        ("j", 83, false),
        ("g", 1, false),
        ("k", 1, false),
        ("G", 83, true),
        ("home", 1, false),
        ("end", 83, true),
    ] {
        screen.press(keys);
        edges_are(&screen, first, first + 17);
        assert_eq!(screen.text().contains("following"), follows, "{keys}");
    }
    screen.mouse(MouseEventKind::ScrollUp, 5, 5);
    edges_are(&screen, 80, 97);
    assert!(screen.text().contains("paused"));
    screen.mouse(MouseEventKind::ScrollDown, 5, 5);
    edges_are(&screen, 83, 100);
}

/// Where nothing is above, nobody scrolls up.
#[test]
fn tui_32_a_log_that_fits_goes_on_being_followed() {
    let mut screen = Screen::new(80, 24);
    with(&mut screen, numbered(1..=3));
    screen.press("k g");
    assert!(screen.text().contains("following"));
}

#[test]
fn tui_32_wrapped_lines_scroll_row_by_row() {
    let mut screen = Screen::new(80, 24);
    // 78 columns are free, so each has three rows.
    let long = |number: u32| format!("{number:03}{}{}", "b".repeat(75), "c".repeat(100));
    with(&mut screen, more((1..=20).map(long)));
    screen.press("w");
    assert!(edges(&screen).0.starts_with("015"));
    assert_eq!(edges(&screen).1, "c".repeat(22));
    screen.press("k");
    assert_eq!(edges(&screen).0, "c".repeat(22));
    assert_eq!(edges(&screen).1, "c".repeat(78));
    screen.press("k k");
    assert!(edges(&screen).0.starts_with("014"));
    assert_eq!(edges(&screen).1, "c".repeat(22));
    screen.press("j j j j");
    assert!(edges(&screen).0.starts_with("015"));
    // In another width the same line is at the top.
    screen.press("g j j j j j");
    assert_eq!(edges(&screen).0, "c".repeat(22));
    screen.resize(120, 24);
    assert_eq!(edges(&screen).0, "c".repeat(60));
    screen.press("k");
    assert!(edges(&screen).0.starts_with("002"));
}

#[test]
fn tui_32_a_log_says_why_there_is_nothing() {
    let mut screen = Screen::new(80, 24);
    open(&mut screen);
    assert!(screen.text().contains("Reading the log…"));
    assert_eq!(screen.app.moves_in(), Some(Duration::from_millis(100)));
    screen.answer(Answer::Trouble(Trouble {
        what: "read the log of `web`".to_owned(),
        why: "the disk does not answer".to_owned(),
        next: "Look at the disk.".to_owned(),
    }));
    let text = "✗ Could not read the log of `web`, because the disk does not answer.";
    assert!(screen.text().contains(text));
    // It was tried again.
    screen.answer(Answer::LogBegins);
    assert_snapshot!(screen.frame());
    assert_eq!(screen.app.moves_in(), None);
}

/// The runner prints faster than anybody reads.
#[test]
fn tui_32_run_77_lines_that_are_missing_are_said_to_be() {
    let mut screen = Screen::new(80, 24);
    with(&mut screen, numbered(1..=2));
    screen.answer(Answer::Log(ReadLogResponse {
        missed: true,
        pieces: vec![],
    }));
    screen.answer(numbered(9..=9));
    let shown = shown(&screen);
    assert_eq!(shown[1], "line 2");
    assert!(
        shown[2].starts_with("Some lines are missing here."),
        "{shown:?}"
    );
    assert_eq!(shown[3], "line 9");
}

#[test]
fn tui_32_the_log_of_a_runner_that_was_removed_stays_until_somebody_leaves() {
    let mut screen = Screen::new(80, 24);
    with(&mut screen, numbered(1..=3));
    screen.answer(Answer::LogEnds);
    screen.hear(Said::DeletedRunner("web".to_owned()));
    assert_eq!(shown(&screen)[2], "line 3");
    assert!(screen.text().contains("the runner was removed"));
    // Another one with its name has a log of its own.
    screen.hear(Said::Runner(marked("web", "fartlek-2")));
    assert!(screen.text().contains("Reading the log…"));
    let [_, log] = screen.app.wishes();
    assert!(matches!(log, Some(Wish::Log { mark, .. }) if mark == "fartlek-2"));
}

#[test]
fn tui_32_the_log_of_a_runner_that_is_gone_is_not_asked_for() {
    let mut screen = Screen::new(80, 24);
    screen.connect(vec![named("web")]);
    screen.press("enter");
    screen.hear(Said::DeletedRunner("web".to_owned()));
    screen.press("3");
    assert_eq!(screen.app.wishes(), [None, None]);
    assert!(
        screen
            .text()
            .contains("web was removed, and its log with it.")
    );
}

/// It is not read before somebody wants to see it, and from then on until the runner is left.
#[test]
fn tui_32_a_look_at_another_tab_or_the_help_leaves_the_log_where_it_was() {
    let mut screen = Screen::new(80, 24);
    screen.connect(vec![named("web")]);
    screen.press("enter");
    assert_eq!(screen.app.wishes(), [None, None]);
    screen.press("3");
    let [_, log] = screen.app.wishes();
    assert!(log.is_some());
    screen.answer(Answer::LogBegins);
    screen.answer(numbered(1..=100));
    screen.press("k");
    for (there, back) in [("1", "3"), ("2", "3"), ("?", "esc")] {
        screen.press(there);
        assert_eq!(screen.app.wishes()[1], log, "{there}");
        screen.answer(numbered(1..=1));
        screen.press(back);
        edges_are(&screen, 82, 99);
    }
    assert!(screen.text().contains("↓ 3 newer lines"));
    screen.press("esc");
    assert_eq!(screen.app.wishes(), [None, None]);
}

#[test]
fn tui_32_the_log_begins_again_after_the_daemon_was_away() {
    let mut screen = Screen::new(80, 24);
    with(&mut screen, numbered(1..=100));
    screen.press("k");
    screen.tell(Message::Lost);
    assert_eq!(screen.app.wishes(), [None, None]);
    assert!(screen.text().contains("Connecting to the daemon again"));
    screen.connect(vec![marked("web", "fartlek-1")]);
    screen.answer(Answer::LogBegins);
    screen.answer(numbered(1..=101));
    edges_are(&screen, 84, 101);
}

/// Far more than anybody reads, as it comes from the daemon: 64 KB at a time. The newest is on every frame,
/// and what is kept is limited (`lines.rs` measures it).
#[test]
fn tui_33_a_flood_of_lines_is_kept_up_with() {
    const ALL: u32 = 100_000;
    const AT_ONCE: u32 = 1000;
    let mut screen = Screen::new(80, 24);
    with(&mut screen, numbered(1..=AT_ONCE));
    for last in (2..=ALL / AT_ONCE).map(|part| part * AT_ONCE) {
        screen.answer(numbered(last - AT_ONCE + 1..=last));
        edges_are(&screen, last - 17, last);
    }
    // The oldest that is left. Where the others are is said.
    screen.press("g");
    edges_are(&screen, 50_001, 50_018);
    let text = "paused · older ones: `fartlek logs web`";
    assert!(screen.text().contains(text));
    // Whoever looks at what is dropped is taken to what is left.
    screen.answer(numbered(1..=100));
    edges_are(&screen, 50_101, 50_118);
    screen.press("j");
    assert!(!screen.text().contains("older ones"));
}

#[test]
fn tui_7_every_size_of_a_log_can_be_drawn() {
    let mut screen = Screen::new(80, 24);
    with(&mut screen, numbered(1..=100));
    screen.answer(printed());
    screen.answer(more(["日本語".repeat(500)]));
    for keys in ["", "w", "k k k k k k k k k", "g", "w"] {
        screen.press(keys);
        for width in 60..130 {
            for height in [15, 16, 24, 40] {
                screen.resize(width, height);
                screen.draw();
            }
        }
    }
}
