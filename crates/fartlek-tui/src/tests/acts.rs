use std::time::Duration;

use fartlek_api::runners::v1::{Runner, RunnerState};
use insta::assert_snapshot;

use crate::testing::{
    Screen, at_step, both, doing, failed, in_state, named, reached, simulated, succeeded,
};
use crate::{Deed, Message, Trouble};
use fartlek_api::daemon::v1::watch_response::Event as Said;

const HOUR: Duration = Duration::from_secs(3600);
const STOP: Deed = Deed::Stop { now: false };
const STOP_NOW: Deed = Deed::Stop { now: true };
const RESTART: Deed = Deed::Restart { now: false };
const RESTART_NOW: Deed = Deed::Restart { now: true };

fn stopped(name: &str) -> Runner {
    in_state(name, RunnerState::Stopped, HOUR)
}

fn with_job(name: &str, state: RunnerState) -> Runner {
    doing(in_state(name, state, HOUR), |status| {
        status.job = "build / test".to_owned();
    })
}

fn busy(name: &str) -> Runner {
    with_job(name, RunnerState::Busy)
}

/// To these runners, this.
fn all(names: &[&str], deed: Deed) -> Vec<(String, Deed)> {
    names
        .iter()
        .map(|name| ((*name).to_owned(), deed))
        .collect()
}

fn trouble(runner: &str) -> Trouble {
    Trouble {
        what: format!("stop the runner {runner}"),
        why: "its service does not stop".to_owned(),
        next: format!("Run `fartlek stop {runner} --now`."),
    }
}

/// A screen of 80 by 24 with these runners.
fn with(runners: Vec<Runner>) -> Screen {
    let mut screen = Screen::new(80, 24);
    screen.connect(runners);
    screen
}

#[test]
fn tui_81_tui_50_s_stops_what_runs_and_starts_what_does_not() {
    for open in ["", "enter", "enter 2", "enter 3"] {
        for (runner, deed) in [
            (named("web"), STOP),
            (in_state("web", RunnerState::Starting, HOUR), STOP),
            (in_state("web", RunnerState::Blocked, HOUR), STOP),
            (stopped("web"), Deed::Start),
            // That is what a person does about one that keeps dying.
            (in_state("web", RunnerState::Failed, HOUR), Deed::Start),
        ] {
            let mut screen = with(vec![runner]);
            screen.press(open);
            screen.press("s");
            assert_eq!(screen.errands(), all(&["web"], deed), "{open}");
        }
    }
}

#[test]
fn tui_81_tui_50_r_restarts() {
    for open in ["", "enter"] {
        for runner in [named("web"), stopped("web")] {
            let mut screen = with(vec![runner]);
            screen.press(open);
            screen.press("r");
            assert_eq!(screen.errands(), all(&["web"], RESTART));
        }
    }
}

#[test]
fn tui_23_tui_50_an_action_is_for_every_selected_runner() {
    let mut screen = with(vec![named("api"), stopped("docs"), named("web")]);
    screen.press("space space space r");
    assert_eq!(screen.errands(), all(&["api", "docs", "web"], RESTART));

    // With some that run, it stops these. With none, it starts all.
    let mut screen = with(vec![named("api"), stopped("docs"), named("web")]);
    screen.press("space space space s");
    assert_eq!(screen.errands(), all(&["api", "web"], STOP));
    let mut screen = with(vec![stopped("api"), stopped("docs"), named("web")]);
    screen.press("space space s");
    assert_eq!(screen.errands(), all(&["api", "docs"], Deed::Start));
}

#[test]
fn tui_50_stopping_a_busy_runner_asks_when() {
    assert_snapshot!(both(|screen| {
        screen.connect(vec![busy("web")]);
        screen.press("s");
    }));
}

#[test]
fn tui_50_tui_23_several_runners_are_asked_about_together() {
    assert_snapshot!(both(|screen| {
        screen.connect(vec![busy("api"), named("docs"), busy("web")]);
        screen.press("space space space r");
    }));
}

#[test]
fn tui_50_a_runner_that_waits_for_its_job_already_can_only_be_stopped_now() {
    assert_snapshot!(both(|screen| {
        screen.connect(vec![with_job("web", RunnerState::Draining)]);
        screen.press("enter s");
    }));
    let mut screen = with(vec![with_job("web", RunnerState::Draining)]);
    screen.press("s a");
    assert_eq!(screen.errands(), []);
    screen.press("N");
    assert_eq!(screen.errands(), all(&["web"], STOP_NOW));
}

#[test]
fn tui_81_tui_50_each_answer_does_what_it_says() {
    for (keys, deed) in [
        ("s a", STOP),
        ("s N", STOP_NOW),
        ("r a", RESTART),
        ("r N", RESTART_NOW),
    ] {
        let mut screen = with(vec![busy("web")]);
        let before = screen.frame();
        screen.press(keys);
        assert_eq!(screen.errands(), all(&["web"], deed), "{keys}");
        assert!(screen.text().contains("NAME ↓"), "{keys}");
        assert_ne!(screen.frame(), before);
    }
    // A small n is a no.
    for keys in ["s esc", "s n"] {
        let mut screen = with(vec![busy("web")]);
        let before = screen.frame();
        screen.press(keys);
        assert_eq!(screen.errands(), []);
        assert_eq!(screen.frame(), before);
    }
}

#[test]
fn tui_4_tui_50_the_answers_can_be_clicked() {
    let mut screen = with(vec![busy("web")]);
    screen.press("s");
    screen.click("N now");
    assert_eq!(screen.errands(), all(&["web"], STOP_NOW));
}

/// What is agreed to is what is on the screen.
#[test]
fn tui_50_the_question_follows_what_happens() {
    let mut screen = with(vec![named("api"), busy("web")]);
    screen.press("space space s");
    assert!(screen.text().contains("api runs no job."));
    screen.hear(Said::Runner(busy("api")));
    screen.hear(Said::Runner(named("web")));
    assert!(screen.text().contains("api runs the job build / test."));
    assert!(screen.text().contains("web runs no job."));
    screen.press("N");
    let expected = [all(&["api"], STOP_NOW), all(&["web"], STOP)].concat();
    assert_eq!(screen.errands(), expected);

    let mut screen = with(vec![busy("web")]);
    screen.press("s");
    screen.hear(Said::DeletedRunner("web".to_owned()));
    assert!(screen.text().contains("There is nothing to stop any more."));
    screen.press("N");
    assert_eq!(screen.errands(), []);
}

#[test]
fn tui_25_tui_50_nothing_can_be_asked_for_without_a_daemon() {
    let mut screen = with(vec![busy("web")]);
    screen.press("s");
    screen.tell(Message::Lost);
    screen.press("N a esc s r");
    assert_eq!(screen.errands(), []);
}

#[test]
fn tui_52_an_action_in_progress_says_what_it_does() {
    assert_snapshot!(both(|screen| {
        screen.connect(vec![with_job("web", RunnerState::Draining)]);
        screen.press("s N");
        screen.begin(1, 7);
        screen.hear(at_step(7, "Stop its service"));
    }));
}

#[test]
fn tui_52_that_it_worked_is_said_for_a_while() {
    let mut screen = with(vec![named("web")]);
    screen.press("s");
    assert!(screen.text().contains("Stopping web…"));
    screen.begin(1, 7);
    screen.hear(succeeded(7));
    assert!(screen.text().contains("● Stopped web."));
    screen.wait(Duration::from_millis(4900));
    assert!(screen.text().contains("● Stopped web."));
    assert_eq!(screen.app.moves_in(), Some(Duration::from_millis(100)));
    screen.wait(Duration::from_millis(100));
    assert!(!screen.text().contains("Stopped web."));
    assert_eq!(screen.app.moves_in(), Some(Duration::from_secs(1)));
}

/// The daemon can have said how it ended before it answers who asked for it.
#[test]
fn tui_52_an_operation_can_end_before_its_number_is_known() {
    let mut screen = with(vec![named("web")]);
    screen.press("s");
    screen.hear(succeeded(7));
    screen.begin(1, 7);
    assert!(screen.text().contains("● Stopped web."));
}

#[test]
fn tui_52_a_failure_stays_until_it_is_dismissed_and_says_what_to_do_next() {
    assert_snapshot!(both(|screen| {
        screen.connect(vec![named("web")]);
        screen.press("s");
        screen.begin(1, 7);
        screen.hear(failed(7, trouble("web")));
        screen.wait(HOUR);
    }));
    // Whether the daemon refused it, or it went wrong later.
    for refused in [true, false] {
        for open in ["", "enter"] {
            let mut screen = with(vec![named("web")]);
            screen.press(open);
            let title = |screen: &Screen| screen.text().lines().nth(2).unwrap_or("").to_owned();
            let before = title(&screen);
            screen.press("s");
            match refused {
                true => screen.refuse(1, trouble("web")),
                false => {
                    screen.begin(1, 7);
                    screen.hear(failed(7, trouble("web")));
                }
            }
            screen.wait(HOUR);
            screen.press("j k ?");
            assert!(!screen.text().contains("Could not"));
            screen.press("?");
            assert!(screen.text().contains("Could not stop the runner web"));
            screen.press("esc");
            assert!(!screen.text().contains("Could not"));
            // It went nowhere else.
            assert_eq!(title(&screen), before);
        }
    }
}

#[test]
fn tui_52_tui_23_the_result_for_several_is_one() {
    let mut screen = with(vec![named("api"), named("docs"), named("web")]);
    screen.press("space space space s");
    for (errand, operation) in [(1, 7), (2, 8), (3, 9)] {
        screen.begin(errand, operation);
    }
    screen.hear(succeeded(7));
    assert!(screen.text().contains("Stopping 3 runners: 1 of 3 done"));
    screen.hear(failed(8, trouble("docs")));
    let text = "Stopping 3 runners: 1 of 3 done, 1 failed";
    assert!(screen.text().contains(text));
    screen.hear(failed(9, trouble("web")));
    assert_snapshot!(screen.frame());

    // Each runner's own view has its own.
    screen.press("end enter");
    assert!(screen.text().contains("Could not stop the runner web"));
    assert!(!screen.text().contains("runner docs"));
    screen.press("esc esc");
    assert!(screen.text().contains("Could not stop the runner docs"));
    assert!(!screen.text().contains("runner web"));
    screen.press("esc");
    assert!(!screen.text().contains("Could not"));
}

#[test]
fn tui_52_failures_are_dismissed_one_after_the_other() {
    let mut screen = with(vec![named("api"), named("web")]);
    screen.press("s j s");
    screen.refuse(1, trouble("api"));
    screen.refuse(2, trouble("web"));
    assert!(screen.text().contains("stop the runner api"));
    assert!(
        screen
            .text()
            .contains("Esc dismisses this, and shows the next.")
    );
    screen.press("esc");
    assert!(screen.text().contains("stop the runner web"));
    assert!(screen.text().contains("Esc dismisses this."));
}

/// The daemon would refuse a second one (DMN-41), and that would look like a failure of the first.
#[test]
fn dmn_41_tui_52_a_key_that_is_pressed_twice_does_it_once() {
    let mut screen = with(vec![named("api"), named("web")]);
    screen.press("s s");
    assert_eq!(screen.errands(), all(&["api"], STOP));
    let still = "Not yet: Fartlek is still stopping api.";
    assert!(screen.text().contains(still));
    screen.begin(1, 7);
    screen.press("r");
    assert_eq!(screen.errands(), []);
    // Another runner has nothing to do with it.
    screen.press("j s");
    assert_eq!(screen.errands(), all(&["web"], STOP));
    assert!(!screen.text().contains(still));
    screen.hear(succeeded(7));
    screen.press("k r");
    assert_eq!(screen.errands(), all(&["api"], RESTART));
}

#[test]
fn dmn_45_tui_50_now_takes_the_place_of_what_waits_for_a_job() {
    let mut screen = with(vec![busy("web")]);
    screen.press("s a");
    screen.begin(1, 7);
    screen.hear(at_step(7, "Wait for its job to end"));
    screen.hear(Said::Runner(with_job("web", RunnerState::Draining)));
    assert_eq!(screen.errands(), all(&["web"], STOP));
    screen.press("s N");
    assert_eq!(screen.errands(), all(&["web"], STOP_NOW));
    screen.begin(2, 8);
    // That is what was asked for, and no failure.
    screen.hear(failed(7, trouble("web")));
    assert!(!screen.text().contains("Could not"));
    screen.hear(succeeded(8));
    assert!(screen.text().contains("● Stopped web."));
}

#[test]
fn tui_52_an_action_goes_on_when_its_view_is_closed() {
    let mut screen = with(vec![named("web")]);
    screen.press("enter s esc");
    assert_eq!(screen.errands(), all(&["web"], STOP));
    screen.begin(1, 7);
    screen.hear(succeeded(7));
    assert!(screen.text().contains("● Stopped web."));
}

#[test]
fn tui_52_tui_25_an_action_outlives_a_daemon_that_goes_away() {
    let mut screen = with(vec![named("web")]);
    screen.press("s");
    screen.begin(1, 7);
    screen.tell(Message::Lost);
    screen.tell(Message::Unreachable(trouble("web")));
    let waits = "Stopping web goes on when the daemon is back.";
    assert!(screen.text().contains(waits));
    // Nothing happens, so nothing moves (TUI-12).
    assert_eq!(screen.app.moves_in(), None);
    screen.tell(reached(simulated()));
    screen.hear(at_step(7, "Stop its service"));
    screen.list(vec![named("web")]);
    assert!(screen.text().contains("Stopping web: Stop its service"));
    screen.hear(succeeded(7));
    assert!(screen.text().contains("● Stopped web."));

    // One that does not know of it.
    screen.press("s");
    screen.begin(2, 8);
    screen.tell(Message::Lost);
    screen.connect(vec![named("web")]);
    let gone = "does not know operation 8 any more";
    assert!(screen.text().replace('\n', " ").contains(gone));
}

/// In a list that was begun before the operation was, it is missing. It comes later.
#[test]
fn tui_52_an_operation_that_the_daemon_has_not_spoken_of_is_waited_for() {
    let mut screen = with(vec![named("web")]);
    screen.tell(Message::FellBehind);
    screen.press("s");
    screen.begin(1, 7);
    screen.list(vec![named("web")]);
    assert!(screen.text().contains("Stopping web…"));
    screen.hear(succeeded(7));
    assert!(screen.text().contains("● Stopped web."));
}

#[test]
fn tui_7_every_size_of_a_question_and_of_a_result_can_be_drawn() {
    let long = "n".repeat(63);
    for keys in ["s", "s N"] {
        let mut screen = with(vec![busy(&long)]);
        screen.press(keys);
        screen.refuse(1, trouble(&long));
        for width in (60..130).step_by(7) {
            for height in [15, 16, 24] {
                screen.resize(width, height);
                let shown = screen.text();
                let expected = if keys == "s" {
                    "Stop nnn"
                } else {
                    "Esc dismisses"
                };
                assert!(shown.contains(expected), "{shown}");
            }
        }
    }
}

#[test]
fn tui_81_a_question_that_does_not_fit_scrolls() {
    let names: Vec<_> = (10..40).map(|number| format!("web-{number}")).collect();
    let mut screen = with(names.iter().map(|name| busy(name)).collect());
    let select = "space ".repeat(30);
    screen.press(&format!("{select} s"));
    assert!(screen.text().contains("more below"));
    assert!(!screen.text().contains("Now"));
    screen.press("G");
    assert!(screen.text().contains("Now"));
    assert!(!screen.text().contains("more below"));
    screen.press("g j");
    assert!(!screen.text().contains("Stop 30 runners?"));
    screen.press("k");
    assert!(screen.text().contains("Stop 30 runners?"));
}
