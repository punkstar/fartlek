use std::time::Duration;

use fartlek_api::runners::v1::{Runner, RunnerState};
use insta::assert_snapshot;

use crate::testing::{
    Screen, at_step, both, doing, failed, in_state, named, reached, simulated, succeeded, unsure,
};
use crate::wishes::{Answer, Wish};
use crate::{Deed, Message, Trouble};
use fartlek_api::daemon::v1::watch_response::Event as Said;

const HOUR: Duration = Duration::from_secs(3600);
const STOP: Deed = Deed::Stop { now: false };
const STOP_NOW: Deed = Deed::Stop { now: true };
const REMOVE: Deed = Deed::Remove { now: false };
const REMOVE_NOW: Deed = Deed::Remove { now: true };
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
        .map(|name| ((*name).to_owned(), deed.clone()))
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

/// A question about a runner of whose output a part was missed names no job, and the answers do the same as
/// for one that is known to run a job.
#[test]
fn tui_30_tui_50_run_99_stopping_a_runner_that_may_be_busy_names_no_job() {
    let web = || unsure("web", RunnerState::Busy, HOUR);
    assert_snapshot!(both(|screen| {
        screen.connect(vec![web()]);
        screen.press("s");
    }));
    for (keys, deed) in [("s a", STOP), ("s N", STOP_NOW)] {
        let mut screen = with(vec![web()]);
        screen.press(keys);
        assert_eq!(screen.errands(), all(&["web"], deed), "{keys}");
    }
}

#[test]
fn tui_30_tui_50_run_99_restarting_a_runner_that_may_be_busy_names_no_job() {
    // Together with one whose job is known.
    assert_snapshot!(both(|screen| {
        screen.connect(vec![busy("api"), unsure("web", RunnerState::Busy, HOUR)]);
        screen.press("space space r");
    }));
    for (keys, deed) in [("r a", RESTART), ("r N", RESTART_NOW)] {
        let mut screen = with(vec![unsure("web", RunnerState::Busy, HOUR)]);
        screen.press(keys);
        assert_eq!(screen.errands(), all(&["web"], deed), "{keys}");
    }
}

#[test]
fn tui_30_tui_50_run_99_removing_a_runner_that_may_be_busy_names_no_job() {
    let ask = |screen: &mut Screen| {
        screen.connect(vec![unsure("web", RunnerState::Busy, HOUR)]);
        screen.press("enter d");
        screen.answer(seen(&["web"]));
    };
    assert_snapshot!(both(ask));
    for (key, deed) in [("a", STOP), ("N", REMOVE_NOW)] {
        let mut screen = Screen::new(80, 24);
        ask(&mut screen);
        screen.press(key);
        assert_eq!(screen.errands(), all(&["web"], deed), "{key}");
    }
}

#[test]
fn tui_30_run_99_a_runner_that_may_be_busy_and_is_draining_can_only_be_stopped_now() {
    let mut screen = with(vec![
        unsure("api", RunnerState::Draining, HOUR),
        unsure("web", RunnerState::Draining, HOUR),
    ]);
    screen.press("space space s");
    assert_snapshot!(screen.frame());
    screen.press("a");
    assert_eq!(screen.errands(), []);
    screen.press("N");
    assert_eq!(screen.errands(), all(&["api", "web"], STOP_NOW));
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

/// What the daemon and GitHub say about these runners.
fn seen(runners: &[&str]) -> Answer {
    let steps = |name: &&str| {
        vec![
            format!("remove its registration with acme/{name} from GitHub"),
            "delete its service, its log, and its directory with all that its jobs left there"
                .to_owned(),
        ]
    };
    Answer::Removal(runners.iter().map(steps).collect())
}

#[test]
fn tui_51_removing_names_what_goes_and_asks() {
    assert_snapshot!(both(|screen| {
        screen.connect(vec![named("web")]);
        screen.press("d");
        screen.answer(seen(&["web"]));
    }));
}

#[test]
fn tui_51_tui_50_removing_a_busy_runner_asks_when() {
    assert_snapshot!(both(|screen| {
        screen.connect(vec![busy("web")]);
        screen.press("enter d");
        screen.answer(seen(&["web"]));
    }));
}

#[test]
fn tui_51_tui_23_all_that_goes_is_named_for_several_runners() {
    assert_snapshot!(both(|screen| {
        screen.connect(vec![named("api"), busy("web")]);
        screen.press("space space d");
        screen.answer(seen(&["api", "web"]));
    }));
}

#[test]
fn tui_51_nothing_can_be_agreed_to_before_it_is_known() {
    let mut screen = with(vec![named("web")]);
    screen.press("d");
    assert!(screen.text().contains("Looking what there is to remove"));
    screen.press("y a N");
    assert_eq!(screen.errands(), []);
    // One that cannot be looked at cannot be removed.
    screen.answer(Answer::Trouble(Trouble {
        what: "remove the runner `web`".to_owned(),
        why: "no GitHub token was found".to_owned(),
        next: "Sign in with `gh auth login`.".to_owned(),
    }));
    assert_snapshot!(screen.frame());
    screen.press("y a N");
    assert_eq!(screen.errands(), []);
}

#[test]
fn tui_81_tui_51_d_removes_after_a_yes_and_nothing_else_is_one() {
    for open in ["", "enter", "enter 2", "enter 3"] {
        let mut screen = with(vec![named("web")]);
        screen.press(open);
        screen.press("d");
        screen.answer(seen(&["web"]));
        // They are for a runner that runs a job.
        screen.press("a N d enter space");
        assert_eq!(screen.errands(), [], "{open}");
        screen.press("y");
        assert_eq!(screen.errands(), all(&["web"], REMOVE), "{open}");
        assert!(screen.text().contains("Removing web…"), "{open}");
    }
    for no in ["n", "esc"] {
        let mut screen = with(vec![named("web")]);
        let before = screen.frame();
        screen.press("d");
        screen.answer(seen(&["web"]));
        screen.press(no);
        assert_eq!(screen.errands(), []);
        assert_eq!(screen.frame(), before);
    }
}

#[test]
fn tui_81_tui_50_a_busy_runner_is_removed_after_its_job_or_now() {
    let ask = || {
        let mut screen = with(vec![named("api"), busy("web")]);
        screen.press("space space d");
        screen.answer(seen(&["api", "web"]));
        screen
    };
    let mut screen = ask();
    screen.press("y");
    assert_eq!(screen.errands(), []);
    screen.press("N");
    let expected = [all(&["api"], REMOVE), all(&["web"], REMOVE_NOW)].concat();
    assert_eq!(screen.errands(), expected);

    let mut screen = ask();
    screen.press("a");
    let expected = [all(&["api"], REMOVE), all(&["web"], STOP)].concat();
    assert_eq!(screen.errands(), expected);
    screen.begin(1, 7);
    screen.begin(2, 8);
    screen.hear(succeeded(7));
    assert!(screen.text().contains("Removing 2 runners: 1 of 2 done"));
    // Only once it has stopped.
    screen.hear(at_step(8, "Wait for its job to end"));
    assert_eq!(screen.errands(), []);
    screen.hear(succeeded(8));
    assert_eq!(screen.errands(), all(&["web"], REMOVE));
    screen.begin(3, 9);
    screen.hear(succeeded(9));
    assert!(screen.text().contains("● Removed 2 runners."));
}

/// Then it was not stopped, and its registration stays with it.
#[test]
fn tui_52_a_runner_whose_job_takes_too_long_is_not_removed() {
    let mut screen = with(vec![busy("web")]);
    screen.press("d");
    screen.answer(seen(&["web"]));
    screen.press("a");
    assert_eq!(screen.errands(), all(&["web"], STOP));
    screen.begin(1, 7);
    screen.hear(failed(7, trouble("web")));
    assert_eq!(screen.errands(), []);
    assert!(screen.text().contains("Could not stop the runner web"));
}

/// It was registered again, or is gone. A job alone changes nothing of what goes.
#[test]
fn run_68_tui_51_what_goes_is_looked_at_again_when_the_runner_changed() {
    let turn = |screen: &Screen| match &screen.app.wishes()[2] {
        Some(Wish::Removal { runners, turn }) => Some((runners.clone(), *turn)),
        _ => None,
    };
    let mut screen = with(vec![named("api"), named("web")]);
    screen.press("space space d");
    let both = vec!["api".to_owned(), "web".to_owned()];
    assert_eq!(turn(&screen), Some((both.clone(), 1)));
    screen.answer(seen(&["api", "web"]));
    assert_eq!(turn(&screen), None);
    screen.hear(Said::Runner(busy("web")));
    assert_eq!(turn(&screen), None);
    assert!(screen.text().contains("web runs the job build / test."));

    let again = Runner {
        registrations: 1,
        ..named("web")
    };
    screen.hear(Said::Runner(again));
    assert_eq!(turn(&screen), Some((both, 2)));
    screen.answer(seen(&["api", "web"]));
    screen.hear(Said::DeletedRunner("api".to_owned()));
    assert_eq!(turn(&screen), Some((vec!["web".to_owned()], 3)));
    screen.hear(Said::DeletedRunner("web".to_owned()));
    assert_eq!(turn(&screen), None);
    assert!(
        screen
            .text()
            .contains("There is nothing to remove any more.")
    );
    screen.press("y");
    assert_eq!(screen.errands(), []);
}

fn labelled(name: &str, labels: &[&str]) -> Runner {
    let mut runner = named(name);
    let settings = runner.settings.get_or_insert_default();
    settings.labels = labels.iter().map(|label| (*label).to_owned()).collect();
    runner
}

fn label(labels: &[&str]) -> Deed {
    Deed::Label(labels.iter().map(|label| (*label).to_owned()).collect())
}

#[test]
fn tui_50_labels_are_edited_as_text() {
    assert_snapshot!(both(|screen| {
        screen.connect(vec![labelled("web", &["big", "gpu"])]);
        screen.press("L");
        screen.type_in(", new");
    }));
}

#[test]
fn tui_50_tui_23_the_labels_of_several_runners_are_set_together() {
    let mut screen = with(vec![labelled("api", &["big"]), labelled("web", &["gpu"])]);
    screen.press("space space L");
    assert_snapshot!(screen.frame());
    screen.type_in("one two,,");
    screen.press("enter");
    let expected = all(&["api", "web"], label(&["one", "two"]));
    assert_eq!(screen.errands(), expected);
    // If they have the same, it begins with these.
    let mut screen = with(vec![labelled("api", &["big"]), labelled("web", &["big"])]);
    screen.press("space space L enter");
    assert_eq!(screen.errands(), all(&["api", "web"], label(&["big"])));
}

#[test]
fn tui_81_tui_50_every_key_of_the_labels_does_what_it_says() {
    for open in ["", "enter", "enter 3"] {
        let mut screen = with(vec![labelled("web", &["big"])]);
        screen.press(open);
        let before = screen.frame();
        // All of these are text, also the ones that do something elsewhere.
        screen.press("L");
        screen.type_in("sdq?/");
        screen.press("esc");
        assert_eq!(screen.errands(), []);
        assert_eq!(screen.frame(), before, "{open}");

        screen.press("L backspace backspace backspace");
        screen.report(crossterm::event::Event::Paste("gpu\n".to_owned()));
        screen.press("enter");
        assert_eq!(screen.errands(), all(&["web"], label(&["gpu"])));
        assert!(screen.text().contains("Labelling web…"));
        // There is no operation to wait for.
        screen.finish(1);
        assert!(screen.text().contains("● Labelled web."));
    }
    let mut screen = with(vec![labelled("web", &["big"])]);
    screen.press("L ctrl-u enter");
    assert_eq!(screen.errands(), all(&["web"], label(&[])));
}

#[test]
fn tui_50_a_label_that_cannot_be_one_is_said_to_be_wrong_at_once() {
    let mut screen = with(vec![named("web")]);
    screen.press("L");
    screen.type_in("fartlek-0123456789abcdef");
    screen.press("enter");
    assert_eq!(screen.errands(), []);
    assert_snapshot!(screen.frame());
    screen.press("backspace");
    assert!(!screen.text().contains("cannot be used"));
}

/// The log of the runner below is still listened to.
#[test]
fn tui_32_a_question_does_not_end_the_log_below_it() {
    let mut screen = with(vec![named("web")]);
    screen.press("l");
    let log = screen.app.wishes()[1].clone();
    assert!(log.is_some());
    screen.press("d");
    assert_eq!(screen.app.wishes()[1], log);
    assert!(screen.app.wishes()[2].is_some());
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
