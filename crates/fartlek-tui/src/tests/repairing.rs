use std::time::Duration;

use fartlek_api::runners::v1::{FailedReason, Runner, RunnerState};
use insta::assert_snapshot;

use crate::testing::{Screen, both, doing, in_state, named, succeeded};
use crate::wishes::{Answer, Wish};
use crate::{Deed, Trouble};

fn failed(name: &str) -> Runner {
    let runner = in_state(name, RunnerState::Failed, Duration::from_secs(60));
    doing(runner, |status| {
        status.failed_reason = FailedReason::RegistrationLost.into();
    })
}

fn steps(name: &str) -> Vec<String> {
    vec![
        "delete its directory with all that its jobs left there, and install GitHub's runner anew"
            .to_owned(),
        format!("register it with acme/{name} again"),
        "start it".to_owned(),
    ]
}

fn ask(screen: &mut Screen) {
    screen.press(":");
    screen.type_in("repair");
    screen.press("enter");
}

#[test]
fn tui_71_the_palette_repairs_after_a_yes() {
    let mut screen = Screen::new(80, 24);
    screen.connect(vec![failed("web")]);
    ask(&mut screen);
    let runners = vec!["web".to_owned()];
    assert_eq!(screen.app.wishes()[2], Some(Wish::Repair { runners }));
    // Nothing can be agreed to before it is known.
    screen.press("y");
    assert_eq!(screen.errands(), []);
    screen.answer(Answer::Repair(vec![steps("web")]));
    screen.press("enter space N");
    assert_eq!(screen.errands(), []);
    screen.press("y");
    assert_eq!(screen.errands(), [("web".to_owned(), Deed::Repair)]);
    assert!(screen.text().contains("Repairing web…"));
    screen.begin(1, 7);
    screen.hear(succeeded(7));
    assert!(screen.text().contains("● Repaired web."));
}

#[test]
fn tui_71_repairing_says_what_it_does_and_asks() {
    assert_snapshot!(both(|screen| {
        screen.connect(vec![failed("web")]);
        ask(screen);
        screen.answer(Answer::Repair(vec![steps("web")]));
    }));
}

/// The others are left alone, and that is said.
#[test]
fn tui_71_tui_23_only_what_needs_it_is_repaired() {
    let mut screen = Screen::new(80, 24);
    screen.connect(vec![failed("api"), named("web")]);
    screen.press("space space");
    ask(&mut screen);
    screen.answer(Answer::Repair(vec![steps("api"), vec![]]));
    assert_snapshot!(screen.frame());
    screen.press("y");
    assert_eq!(screen.errands(), [("api".to_owned(), Deed::Repair)]);
}

#[test]
fn tui_81_tui_71_whoever_says_no_repairs_nothing() {
    for no in ["n", "esc"] {
        let mut screen = Screen::new(80, 24);
        screen.connect(vec![failed("web")]);
        let before = screen.frame();
        ask(&mut screen);
        screen.answer(Answer::Repair(vec![steps("web")]));
        screen.press(no);
        assert_eq!(screen.errands(), []);
        assert_eq!(screen.frame(), before, "{no}");
    }
}

#[test]
fn tui_71_a_runner_that_needs_no_repair_is_said_to_need_none() {
    let mut screen = Screen::new(80, 24);
    screen.connect(vec![named("web")]);
    ask(&mut screen);
    screen.answer(Answer::Trouble(Trouble {
        what: "repair the runner `web`".to_owned(),
        why: "it has not failed".to_owned(),
        next: "`fartlek status web` shows how it is.".to_owned(),
    }));
    assert!(
        screen
            .text()
            .contains("Could not repair the runner `web`, because it has not failed.")
    );
    screen.press("y");
    assert_eq!(screen.errands(), []);
}

/// There is nothing to be done to a runner where there is none.
#[test]
fn tui_71_without_runners_nothing_can_be_repaired() {
    let mut screen = Screen::new(80, 24);
    screen.connect(vec![]);
    screen.press(":");
    screen.type_in("repair");
    assert!(
        screen
            .text()
            .contains("No action and no runner is called that.")
    );
}
