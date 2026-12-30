//! The jobs in the view of a runner.

use std::time::Duration;

use crossterm::event::MouseEventKind;
use fartlek_api::daemon::v1::watch_response::Event as Said;
use fartlek_api::runners::v1::{Job, JobResult, Runner, RunnerState};
use insta::assert_snapshot;

use crate::testing::{Screen, both, doing, in_state, named, start};
use crate::wishes::{Answer, Wish};
use crate::{Message, Trouble};

const MINUTE: Duration = Duration::from_secs(60);

/// A job that started so long ago and took so long.
fn job(name: &str, ago: Duration, took: Duration, result: JobResult) -> Job {
    Job {
        runner: "web".to_owned(),
        name: name.to_owned(),
        started_at: Some((start() - ago).into()),
        ended_at: Some((start() - ago + took).into()),
        result: result.into(),
    }
}

/// One that is not over.
fn running(name: &str, ago: Duration) -> Job {
    Job {
        ended_at: None,
        ..job(name, ago, Duration::ZERO, JobResult::Unspecified)
    }
}

/// One of each kind, and then many that succeeded and took longer and longer.
fn history(count: u32) -> Vec<Job> {
    let of = |hours: u32, seconds, result: JobResult| {
        let name = format!("{result:?}").to_lowercase();
        let took = Duration::from_secs(seconds);
        job(&name, 60 * MINUTE * hours, took, result)
    };
    let mut jobs = vec![
        running("build-and-test / ios", 3 * MINUTE),
        of(1, 58, JobResult::Succeeded),
        of(2, 300, JobResult::SucceededWithIssues),
        of(3, 192, JobResult::Failed),
        of(4, 20, JobResult::Canceled),
        of(5, 0, JobResult::Skipped),
        of(6, 60, JobResult::Abandoned),
        // Nobody knows how long it took, so it is not in the chart.
        of(7, 50_000, JobResult::Unknown),
    ];
    jobs.extend((0..count).map(|number| {
        let took = 10 * (count - number);
        of(8 + number, took.into(), JobResult::Succeeded)
    }));
    jobs
}

/// The runner whose jobs these are.
fn web(state: RunnerState, ago: Duration) -> Runner {
    let runner = in_state("web", state, ago);
    doing(runner, |status| {
        if state == RunnerState::Busy {
            status.job = "build-and-test / ios".to_owned();
        }
    })
}

/// Opens the tab. The daemon has not answered yet.
fn open(screen: &mut Screen) {
    screen.connect(vec![web(RunnerState::Busy, 3 * MINUTE)]);
    screen.press("enter 2");
}

/// The part of the wish that says from when on, and which wish it is.
fn wished(screen: &Screen) -> Option<(Option<Duration>, u64)> {
    let [jobs, ..] = screen.app.wishes();
    let Some(Wish::Jobs {
        runner,
        since,
        turn,
    }) = jobs
    else {
        return None;
    };
    assert_eq!(runner, "web");
    let ago = since.map(|since| start().duration_since(since).unwrap());
    Some((ago, turn))
}

#[test]
fn tui_31_jobs_are_listed_newest_first_with_result_and_duration_and_a_chart() {
    assert_snapshot!(both(|screen| {
        open(screen);
        screen.answer(Answer::Jobs(history(30)));
    }));
}

#[test]
fn tui_31_a_few_jobs_have_wide_bars() {
    let mut screen = Screen::new(80, 24);
    open(&mut screen);
    screen.answer(Answer::Jobs(history(0)));
    assert_snapshot!(screen.frame());
}

/// One job is nothing to compare, and in the smallest window the list matters more.
#[test]
fn tui_31_the_chart_is_there_only_if_it_says_something_and_has_room() {
    let has_chart = |jobs: Vec<Job>, height| {
        let mut screen = Screen::new(60, height);
        open(&mut screen);
        screen.answer(Answer::Jobs(jobs));
        assert!(screen.text().contains("RESULT"));
        screen.text().contains("How long")
    };
    assert!(has_chart(history(0), 24));
    assert!(!has_chart(history(0), 15));
    assert!(!has_chart(history(0)[..2].to_vec(), 24));
    // All of them took no time at all.
    let nothing = job("lint", MINUTE, Duration::ZERO, JobResult::Succeeded);
    assert!(has_chart(vec![nothing.clone(), nothing], 24));
}

#[test]
fn tui_31_a_runner_without_jobs_says_so() {
    let mut screen = Screen::new(80, 24);
    open(&mut screen);
    let shown = screen.text();
    assert!(shown.contains("Looking up the jobs…"), "{shown}");
    assert_eq!(screen.app.moves_in(), Some(Duration::from_millis(100)));
    screen.answer(Answer::Jobs(vec![]));
    assert_snapshot!(screen.frame());
    assert_eq!(screen.app.moves_in(), Some(Duration::from_secs(1)));
}

#[test]
fn tui_31_tui_52_jobs_that_cannot_be_listed_say_why_until_they_can() {
    let mut screen = Screen::new(80, 24);
    open(&mut screen);
    let before = wished(&screen);
    screen.answer(Answer::Trouble(Trouble {
        what: "list the jobs of `web`".to_owned(),
        why: "the disk is full".to_owned(),
        next: "Make room with `rm`.".to_owned(),
    }));
    let shown = screen.text();
    assert!(
        shown.contains("✗ Could not list the jobs of `web`, because the disk is full."),
        "{shown}"
    );
    // It is still the same wish.
    assert_eq!(wished(&screen), before);
    screen.answer(Answer::Jobs(history(0)));
    assert!(!screen.text().contains("Could not"));
}

/// The daemon is asked when something has happened, and never on a timer (TUI-1).
#[test]
fn tui_31_tui_1_the_jobs_are_asked_for_again_when_the_runner_does_something_else() {
    let mut screen = Screen::new(80, 24);
    screen.connect(vec![web(RunnerState::Busy, 3 * MINUTE)]);
    screen.press("enter");
    assert_eq!(wished(&screen), None);
    screen.press("tab");
    assert_eq!(wished(&screen), Some((None, 1)));
    screen.answer(Answer::Jobs(history(0)));
    assert_eq!(wished(&screen), None);
    screen.wait(60 * MINUTE);
    assert_eq!(wished(&screen), None);

    // Its job ended. Only that one can have changed.
    screen.hear(Said::Runner(web(RunnerState::Idle, Duration::ZERO)));
    assert_eq!(wished(&screen), Some((Some(3 * MINUTE), 2)));
    // Another one began before the daemon has answered. It is asked once more after that.
    let took = 2 * MINUTE;
    let ended = job("build-and-test / ios", 3 * MINUTE, took, JobResult::Failed);
    screen.hear(Said::Runner(web(RunnerState::Busy, Duration::ZERO)));
    assert_eq!(wished(&screen), Some((Some(3 * MINUTE), 2)));
    screen.answer(Answer::Jobs(vec![ended.clone()]));
    assert_eq!(wished(&screen), Some((Some(3 * MINUTE), 3)));
    let next = running("deploy", Duration::ZERO);
    screen.answer(Answer::Jobs(vec![next, ended]));
    assert_eq!(wished(&screen), None);
    let shown = screen.text();
    assert!(shown.contains("9 jobs · 2 failed"), "{shown}");
    let names = ["deploy", "build-and-test / ios", "succeeded "];
    let places = names.map(|name| shown.find(name).unwrap());
    assert!(places.is_sorted(), "{shown}");
    assert_eq!(shown.matches("build-and-test / ios").count(), 1);
}

#[test]
fn tui_31_the_jobs_are_asked_for_anew_after_the_daemon_was_away() {
    let mut screen = Screen::new(80, 24);
    open(&mut screen);
    screen.answer(Answer::Jobs(history(0)));
    screen.press("?");
    screen.tell(Message::Lost);
    assert_eq!(wished(&screen), None);
    screen.connect(vec![web(RunnerState::Busy, 3 * MINUTE)]);
    // Also under the help.
    assert_eq!(wished(&screen), Some((None, 2)));
    screen.answer(Answer::Jobs(history(1)));
    screen.press("esc");
    assert!(screen.text().contains("9 jobs"));
}

/// An answer to a question that nobody asks any more.
#[test]
fn tui_31_an_answer_that_comes_too_late_changes_nothing() {
    let mut screen = Screen::new(80, 24);
    open(&mut screen);
    let [wish, ..] = screen.app.wishes();
    let wish = wish.unwrap();
    screen.press("esc");
    assert_eq!(screen.app.wishes(), [None, None, None]);
    let late = Message::Answered {
        wish,
        answer: Answer::Jobs(history(0)),
    };
    screen.tell(late.clone());
    screen.connect(vec![named("api")]);
    screen.press("g enter 2");
    screen.tell(late);
    assert!(screen.text().contains("Looking up the jobs…"));
}

#[test]
fn tui_31_run_83_the_jobs_of_a_runner_that_was_removed_are_still_there() {
    let mut screen = Screen::new(80, 24);
    open(&mut screen);
    screen.answer(Answer::Jobs(history(0)));
    screen.hear(Said::DeletedRunner("web".to_owned()));
    assert_eq!(wished(&screen), Some((Some(3 * MINUTE), 2)));
    let took = MINUTE;
    let ended = job("build-and-test / ios", 3 * MINUTE, took, JobResult::Unknown);
    screen.answer(Answer::Jobs(vec![ended]));
    let shown = screen.text();
    assert!(shown.contains("8 jobs · 1 failed"), "{shown}");
    assert!(!shown.contains("◆ running"), "{shown}");
}

#[test]
fn tui_81_tui_4_a_long_history_scrolls_and_stays_where_it_is_when_a_job_comes() {
    let mut screen = Screen::new(80, 24);
    open(&mut screen);
    let numbered = |count: u32| -> Vec<Job> {
        let ago = |number| MINUTE * (count - number);
        let numbers = (0..count).rev();
        numbers
            .map(|n| job(&format!("n{n:02}"), ago(n), MINUTE, JobResult::Succeeded))
            .collect()
    };
    screen.answer(Answer::Jobs(numbered(50)));
    let first = |screen: &Screen| {
        let text = screen.text();
        let mut lines = text.lines().skip_while(|line| !line.contains("RESULT"));
        let words = lines.nth(1).unwrap().split_whitespace();
        words.collect::<Vec<_>>()[2].to_owned()
    };
    assert_eq!(first(&screen), "n49");
    let room = screen.text().matches(" ✓ ").count();
    let last = format!("n{:02}", room - 1);
    for (keys, there) in [
        ("k", "n49"),
        ("j", "n48"),
        ("down", "n47"),
        ("up", "n48"),
        ("k", "n49"),
        ("G", &last),
        ("j", &last),
        ("g", "n49"),
        ("end", &last),
        ("home", "n49"),
    ] {
        screen.press(keys);
        assert_eq!(first(&screen), there, "{keys}");
    }
    screen.mouse(MouseEventKind::ScrollDown, 5, 5);
    assert_eq!(first(&screen), "n46");
    screen.hear(Said::Runner(web(RunnerState::Idle, Duration::ZERO)));
    let new = [
        job("new", Duration::ZERO, Duration::ZERO, JobResult::Failed),
        numbered(50).remove(0),
    ];
    screen.answer(Answer::Jobs(new.to_vec()));
    assert_eq!(first(&screen), "n46");
    // Whoever looks at the newest sees the new one.
    screen.press("g");
    assert_eq!(first(&screen), "new");
}

#[test]
fn tui_7_every_size_of_the_jobs_can_be_drawn() {
    let mut screen = Screen::new(80, 24);
    open(&mut screen);
    let mut jobs = history(200);
    jobs[1].name = "日本語 ".repeat(60);
    screen.answer(Answer::Jobs(jobs));
    for width in 60..200 {
        for height in [15, 16, 18, 19, 24, 31, 40] {
            screen.resize(width, height);
            assert!(screen.text().contains("TOOK"), "{width} by {height}");
        }
    }
}
