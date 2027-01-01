use fartlek_api::daemon::v1::watch_response::Event as Said;
use insta::assert_snapshot;

use crate::Deed;
use crate::testing::{Screen, both, named};

fn with_runners(width: u16, height: u16) -> Screen {
    let mut screen = Screen::new(width, height);
    screen.connect(["api", "docs", "web"].map(named).to_vec());
    screen
}

/// What the list has, from the first letter of the name to the end of the line.
fn list(screen: &Screen) -> Vec<String> {
    let text = screen.text();
    let lines = text
        .lines()
        .skip(6)
        .take_while(|line| !line.starts_with('─'));
    let lines = lines.map(|line| line.trim_start_matches([' ', '●']).to_owned());
    lines.filter(|line| !line.is_empty()).collect()
}

fn name(line: &str) -> &str {
    line.split("  ").next().unwrap_or_default()
}

#[test]
fn tui_71_it_lists_every_action_and_every_runner() {
    assert_snapshot!(both(|screen| {
        screen.connect(["api", "docs", "web"].map(named).to_vec());
        screen.press(":");
    }));
}

#[test]
fn tui_71_a_few_letters_find_it() {
    let mut screen = with_runners(120, 40);
    screen.press(":");
    let all = list(&screen).len();
    // What is called that comes before what only has to do with it.
    screen.type_in("lo");
    let found = list(&screen);
    let names: Vec<_> = found.iter().map(|line| name(line)).collect();
    assert_eq!(names[0], "logs");
    assert!(names.len() < all);
    // Runners by their names, their targets and their states, in small letters or capital ones.
    for typed in ["DOC", "acme/docs", "idle docs"] {
        screen.press("ctrl-u");
        screen.type_in(typed);
        assert!(
            list(&screen).iter().any(|line| name(line) == "docs"),
            "{typed}"
        );
    }
    screen.press("ctrl-u");
    screen.type_in("nothing is called this");
    assert!(
        screen
            .text()
            .contains("No action and no runner is called that.")
    );
    // And there is nothing to run.
    screen.press("enter");
    assert!(screen.text().contains("No action and no runner"));
}

/// Every action that has a key does what the key does.
#[test]
fn tui_71_an_action_does_what_its_key_does() {
    for (typed, key) in [
        ("open", "enter"),
        ("logs", "l"),
        ("add", "a"),
        ("start/stop", "s"),
        ("remove", "d"),
        ("labels", "L"),
        ("select", "space"),
        ("filter", "/"),
        ("order", "o"),
        ("doctor", "D"),
        ("help", "?"),
    ] {
        let [mut palette, mut pressed] = [with_runners(120, 40), with_runners(120, 40)];
        for screen in [&mut palette, &mut pressed] {
            screen.press("j");
        }
        palette.press(":");
        palette.type_in(typed);
        palette.press("enter");
        pressed.press(key);
        assert_eq!(palette.frame(), pressed.frame(), "{typed}");
        assert_eq!(palette.errands(), pressed.errands(), "{typed}");
    }
    let mut screen = with_runners(120, 40);
    screen.press(":");
    screen.type_in("quit");
    screen.press("enter");
    assert!(screen.app.is_leaving());
}

#[test]
fn tui_71_a_runner_is_shown() {
    let mut screen = with_runners(120, 40);
    screen.press("ctrl-p");
    screen.type_in("web");
    screen.press("enter");
    assert!(screen.text().contains("1 Overview"));
    assert!(screen.text().contains("acme/web"));
    // From one to another, and back to the dashboard and not to the one before.
    screen.press(":");
    screen.type_in("api");
    screen.press("enter");
    assert!(screen.text().contains("acme/api"));
    screen.press("esc");
    assert!(screen.text().contains("3 runners"));
}

/// In a runner's view the actions are for that runner, and there are the ones that need none.
#[test]
fn tui_71_it_works_in_a_runners_view_too() {
    let mut screen = with_runners(120, 40);
    screen.press("j enter :");
    assert!(screen.text().contains("done to docs."));
    screen.type_in("restart");
    screen.press("enter");
    let restart = Deed::Restart { now: false };
    assert_eq!(screen.errands(), [("docs".to_owned(), restart)]);
    assert!(screen.text().contains("1 Overview"));
    screen.press(":");
    screen.type_in("doctor");
    screen.press("enter");
    assert!(screen.text().contains("Looking for what is wrong"));
    screen.press("esc");
    assert!(screen.text().contains("3 runners"));
}

#[test]
fn tui_71_it_says_which_runners_an_action_is_for() {
    let mut screen = with_runners(120, 40);
    screen.press("space space :");
    assert!(screen.text().contains("is done to 2 runners."));
    screen.type_in("restart");
    screen.press("enter");
    assert_eq!(screen.errands().len(), 2);
}

#[test]
fn tui_81_every_key_of_the_palette_does_what_it_says() {
    let mut screen = with_runners(80, 24);
    let dashboard = screen.text();
    let run = |screen: &mut Screen, moves: &str| {
        screen.press(":");
        screen.type_in("acme/");
        screen.press(moves);
        screen.press("enter");
        let text = screen.text();
        let line = text.lines().nth(2).expect("a line").to_owned();
        screen.press("esc");
        line.split_whitespace()
            .next()
            .unwrap_or_default()
            .to_owned()
    };
    for (moves, name) in [
        ("", "api"),
        ("up", "api"),
        ("down", "docs"),
        ("tab tab", "web"),
        ("down down down", "web"),
        ("down down up", "docs"),
        ("tab tab shift-tab", "docs"),
    ] {
        assert_eq!(run(&mut screen, moves), name, "{moves}");
    }
    // Letters are text here, those of other keys too.
    screen.press(": q ? : backspace");
    assert!(screen.text().contains(": q?"));
    screen.press("esc");
    assert_eq!(screen.text(), dashboard);
}

#[test]
fn tui_4_a_line_of_the_palette_can_be_clicked() {
    let mut screen = with_runners(80, 24);
    screen.press(":");
    screen.type_in("acme/");
    screen.click("docs");
    screen.press("enter");
    assert!(screen.text().contains("acme/docs"));
}

/// Its window follows the current line, and the list changes under it.
#[test]
fn tui_71_a_list_that_does_not_fit_scrolls() {
    let mut screen = Screen::new(60, 15);
    let many = (10..40).map(|number| named(&format!("web-{number}")));
    screen.connect(many.collect());
    screen.press(":");
    screen.type_in("web-");
    screen.press(&"down ".repeat(29));
    assert!(screen.text().contains("web-39"));
    assert!(!screen.text().contains("acme/web-10"));
    for number in 20..40 {
        screen.hear(Said::DeletedRunner(format!("web-{number}")));
    }
    screen.press("enter");
    assert!(screen.text().contains("web-19"));
}

/// A question is answered with its own keys.
#[test]
fn tui_51_tui_71_the_palette_does_not_answer_a_question() {
    let mut screen = with_runners(80, 24);
    screen.press("d");
    let question = screen.text();
    screen.press(": ctrl-p");
    assert_eq!(screen.text(), question);
}
