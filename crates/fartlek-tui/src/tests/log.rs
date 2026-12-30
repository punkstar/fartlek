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
    let [_, log, _] = screen.app.wishes();
    assert!(matches!(log, Some(Wish::Log { mark, .. }) if mark == "fartlek-2"));
}

#[test]
fn tui_32_the_log_of_a_runner_that_is_gone_is_not_asked_for() {
    let mut screen = Screen::new(80, 24);
    screen.connect(vec![named("web")]);
    screen.press("enter");
    screen.hear(Said::DeletedRunner("web".to_owned()));
    screen.press("3");
    assert_eq!(screen.app.wishes(), [None, None, None]);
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
    assert_eq!(screen.app.wishes(), [None, None, None]);
    screen.press("3");
    let [_, log, _] = screen.app.wishes();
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
    assert_eq!(screen.app.wishes(), [None, None, None]);
}

#[test]
fn tui_32_the_log_begins_again_after_the_daemon_was_away() {
    let mut screen = Screen::new(80, 24);
    with(&mut screen, numbered(1..=100));
    screen.press("k");
    screen.tell(Message::Lost);
    assert_eq!(screen.app.wishes(), [None, None, None]);
    assert!(screen.text().contains("Connecting to the daemon again"));
    screen.connect(vec![marked("web", "fartlek-1")]);
    screen.answer(Answer::LogBegins);
    screen.answer(numbered(1..=101));
    edges_are(&screen, 84, 101);
}

#[test]
fn tui_70_every_key_of_a_log_is_in_its_help() {
    let mut screen = Screen::new(80, 40);
    with(&mut screen, numbered(1..=3));
    screen.press("?");
    let help = screen.text();
    for key in [
        "/",
        "n",
        "N",
        "f",
        "w",
        "j ↓",
        "k ↑",
        "g Home",
        "G End",
        "Tab",
        "Shift-Tab",
        "1",
        "2",
        "3",
        "?",
        "Esc",
        "q Ctrl-C",
    ] {
        assert!(help.contains(&format!("\n   {key} ")), "{key}");
    }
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
    for keys in ["", "w", "k k k k k k k k k", "g", "w", "/ 本", "enter w"] {
        screen.press(keys);
        for width in 60..130 {
            for height in [15, 16, 24, 40] {
                screen.resize(width, height);
                screen.draw();
            }
        }
    }
}

/// A hundred lines of which every tenth is an error.
fn errors() -> Answer {
    more((1..=100).map(|number| match number % 10 {
        0 => format!("line {number} has an Error"),
        _ => format!("line {number}"),
    }))
}

/// The line that is marked as the one that was found.
fn current(screen: &Screen) -> Option<String> {
    let text = screen.text();
    let line = text.lines().find_map(|line| line.strip_prefix('▸'));
    line.map(str::to_owned)
}

fn found_is(screen: &Screen, number: u32) {
    let expected = format!("line {number} has an Error");
    assert_eq!(current(screen), Some(expected), "{}", screen.text());
}

#[test]
fn tui_32_what_is_looked_for_stands_out_while_it_is_typed_and_after() {
    assert_snapshot!(both(|screen| {
        with(screen, errors());
        screen.press("/");
        screen.type_in("error");
    }));
    let mut screen = Screen::new(80, 24);
    with(&mut screen, errors());
    screen.press("/ e r r o r enter N N");
    assert_snapshot!("kept", screen.frame());
}

#[test]
fn tui_81_n_goes_to_the_next_match_and_capital_n_to_the_one_before() {
    let mut screen = Screen::new(80, 24);
    with(&mut screen, errors());
    screen.press("/");
    screen.type_in("error");
    // The first that is in the window. It is where it was.
    found_is(&screen, 90);
    assert_eq!(edges(&screen).0, "line 83");
    screen.press("enter n");
    found_is(&screen, 100);
    for (key, there) in [
        // Round and round.
        ("n", 10),
        ("n", 20),
        ("N", 10),
        ("N", 100),
        ("N", 90),
        ("N", 80),
        ("n", 90),
    ] {
        screen.press(key);
        found_is(&screen, there);
    }
    // It goes on from the match, and not from the window.
    screen.press("g n");
    found_is(&screen, 100);
}

#[test]
fn tui_32_a_match_ends_following_and_g_begins_it_again() {
    let mut screen = Screen::new(80, 24);
    with(&mut screen, errors());
    screen.press("/ e r r");
    screen.answer(numbered(101..=200));
    found_is(&screen, 90);
    screen.press("enter");
    let shown = screen.text();
    assert!(
        shown.contains("paused · ↓ 100 newer lines · /err"),
        "{shown}"
    );
    screen.press("G");
    edges_are(&screen, 183, 200);
    assert!(screen.text().contains("following · /err"));
}

#[test]
fn tui_81_esc_goes_back_to_where_the_search_began_and_then_ends_it() {
    let mut screen = Screen::new(80, 24);
    with(&mut screen, errors());
    let before = screen.frame();
    screen.press("/");
    screen.type_in("line 20");
    assert_ne!(edges(&screen).1, "line 100 has an Error");
    screen.press("esc");
    assert_eq!(screen.frame(), before);
    // Once it was kept, the window stays, and nothing stands out any more.
    screen.press("/");
    screen.type_in("line 20");
    screen.press("enter");
    let at = edges(&screen);
    screen.press("esc");
    assert_eq!((edges(&screen), current(&screen)), (at, None));
    assert!(!screen.text().contains("/line"));
    screen.press("esc");
    assert!(screen.text().contains("1 runner"));
}

#[test]
fn tui_32_a_search_looks_again_from_where_it_began_with_each_letter() {
    let mut screen = Screen::new(80, 24);
    with(&mut screen, numbered(1..=100));
    screen.press("/");
    screen.type_in("line 4");
    // The nearest above, because nothing in the window or below has it.
    assert_eq!(current(&screen).unwrap(), "line 49");
    screen.type_in("2");
    assert_eq!(current(&screen).unwrap(), "line 42");
    screen.type_in("x");
    assert_eq!(current(&screen), None);
    let shown = screen.text();
    assert!(shown.contains("/line 42x   no line has it"), "{shown}");
    edges_are(&screen, 83, 100);
    screen.press("backspace backspace backspace");
    screen.type_in("9");
    assert_eq!(current(&screen).unwrap(), "line 90");
}

/// All keys are letters then, also the ones of tabs.
#[test]
fn tui_81_what_is_looked_for_can_be_anything_and_can_be_pasted() {
    let mut screen = Screen::new(80, 24);
    with(&mut screen, more(["q?1/ nN".to_owned()]));
    screen.press("/ q ? 1 /");
    assert!(!screen.app.is_leaving());
    screen.report(crossterm::event::Event::Paste(" nN\n".to_owned()));
    assert!(screen.text().contains("/q?1/ nN"));
    assert_eq!(current(&screen).unwrap(), "q?1/ nN");
    // Nothing to look for is no search.
    screen.press("esc / enter");
    assert!(screen.text().contains("following"));
    screen.press("n N");
    assert!(screen.text().contains("following"));
    screen.report(crossterm::event::Event::Paste("q".to_owned()));
    assert!(!screen.app.is_leaving());
    screen.press("/ ctrl-c");
    assert!(screen.app.is_leaving());
}

#[test]
fn tui_32_a_search_that_found_nothing_can_find_what_comes_later() {
    let mut screen = Screen::new(80, 24);
    with(&mut screen, numbered(1..=100));
    screen.press("/ e r r enter n");
    let shown = screen.text();
    assert!(
        shown.contains("following · /err: no line has it"),
        "{shown}"
    );
    screen.answer(more(["an error".to_owned()]));
    assert!(screen.text().contains("following · /err\n"));
    screen.press("n");
    assert_eq!(current(&screen).unwrap(), "an error");
}

#[test]
fn tui_32_a_match_at_the_end_of_a_long_line_is_shown() {
    let mut screen = Screen::new(80, 24);
    let long = format!("{}needle{}", "a".repeat(200), "b".repeat(100));
    let lines = (1..=40).map(|number| match number {
        10 => long.clone(),
        _ => format!("{number}: {}", "c".repeat(200)),
    });
    with(&mut screen, more(lines));
    screen.press("/");
    screen.type_in("needle");
    let line = current(&screen).unwrap();
    assert!(line.starts_with("…a") && line.ends_with("b…"), "{line}");
    assert!(line.contains("needle"));
    // The same when lines are wrapped: the row that has it is in the window.
    screen.press("esc w /");
    screen.type_in("needle");
    let shown = shown(&screen);
    assert!(shown.iter().any(|row| row.contains("needle")), "{shown:?}");
}

/// The search goes on in the log that begins after the daemon was away.
#[test]
fn tui_32_a_search_outlives_the_daemon() {
    let mut screen = Screen::new(80, 24);
    with(&mut screen, errors());
    screen.press("/ e r r enter");
    screen.tell(Message::Lost);
    screen.connect(vec![marked("web", "fartlek-1")]);
    screen.answer(Answer::LogBegins);
    screen.answer(errors());
    assert_eq!(current(&screen), None);
    screen.press("n");
    found_is(&screen, 90);
}
