use std::time::Duration;

use fartlek_api::accounts::v1::Account;
use fartlek_api::daemon::v1::watch_response::Event as Said;
use fartlek_api::runners::v1::{BlockedReason, RunnerState};
use insta::assert_snapshot;

use crate::checkup::REST;
use crate::testing::{Screen, both, doing, in_state, named, storage};
use crate::{Finding, Findings, Message, SignIn, Trouble, Unchecked};

/// Three things to do, and one that nobody could look at.
fn found() -> Findings {
    Findings {
        findings: vec![
            Finding {
                rule: "ACC-44".to_owned(),
                what: "The account `ci` has runners of several targets: acme/api and acme/web."
                    .to_owned(),
                why: "A job of one can read and change what the jobs of the others leave behind."
                    .to_owned(),
                next: "Give each target an account of its own. To make one, run `fartlek account \
                       create <name>`."
                    .to_owned(),
                is_state_of_runner: false,
            },
            Finding {
                rule: "STO-34".to_owned(),
                what: "There are only 12 GB free where the storage root is.".to_owned(),
                why: "A job that finds no room fails.".to_owned(),
                next: "Make room on that volume.".to_owned(),
                is_state_of_runner: false,
            },
            Finding {
                rule: "RUN-5".to_owned(),
                what: "The runner `web` is blocked, because its user is gone.".to_owned(),
                why: "It runs no jobs until then.".to_owned(),
                next: "To remove it, run `fartlek rm web`.".to_owned(),
                is_state_of_runner: true,
            },
        ],
        unchecked: vec![Unchecked {
            rules: vec!["STO-32".to_owned(), "STO-35".to_owned()],
            why: "The system did not say what kind of volume this is.".to_owned(),
        }],
    }
}

#[test]
fn tui_60_d_lists_each_finding_with_its_state_and_its_fix() {
    assert_snapshot!(both(|screen| {
        screen.connect(vec![named("web")]);
        screen.press("D");
        screen.find(Ok(found()));
    }));
}

#[test]
fn tui_60_while_nobody_has_looked_it_says_so() {
    let mut screen = Screen::new(80, 24);
    screen.connect(vec![named("web")]);
    screen.press("D");
    assert!(screen.app.moves_in().is_some());
    assert_snapshot!(screen.frame());
}

#[test]
fn tui_60_that_all_is_well_is_said() {
    let mut screen = Screen::new(80, 24);
    screen.connect(vec![named("web")]);
    screen.press("D");
    screen.find(Ok(Findings::default()));
    assert_snapshot!(screen.frame());
}

#[test]
fn tui_60_checks_that_could_not_be_run_are_not_called_well() {
    let mut screen = Screen::new(80, 24);
    screen.connect(vec![named("web")]);
    screen.press("D");
    screen.find(Err(Trouble {
        what: "look at this machine".to_owned(),
        why: "the operating system did not answer".to_owned(),
        next: "Run `fartlek doctor` to see more.".to_owned(),
    }));
    assert_snapshot!(screen.frame());
}

#[test]
fn tui_60_without_a_daemon_nothing_old_is_shown() {
    let mut screen = Screen::new(80, 24);
    screen.connect(vec![named("web")]);
    screen.press("D");
    screen.find(Ok(found()));
    screen.tell(Message::Lost);
    assert!(screen.text().contains("Connecting to the daemon again"));
    // Another daemon may be another machine.
    screen.connect(vec![named("web")]);
    assert!(screen.text().contains("Looking for what is wrong"));
}

#[test]
fn tui_81_every_key_of_the_doctor_does_what_it_says() {
    let mut screen = Screen::new(80, 15);
    screen.connect(vec![named("web")]);
    let dashboard = screen.text();
    screen.press("D");
    screen.find(Ok(found()));
    let first = |screen: &Screen| {
        let text = screen.text();
        text.lines().nth(3).expect("a line").trim().to_owned()
    };
    let top = first(&screen);
    assert!(top.contains("ACC-44"));
    screen.press("j");
    let second = first(&screen);
    assert_ne!(second, top);
    screen.press("down k up");
    assert_eq!(first(&screen), top);
    for (last, back) in [("G", "g"), ("end", "home")] {
        screen.press(last);
        assert!(screen.text().contains("what kind of volume this is"));
        screen.press(back);
        assert_eq!(first(&screen), top);
    }
    screen.press("esc");
    assert_eq!(screen.text(), dashboard);
}

/// It begins by itself, once all is known, and each time something changes that the checks are about.
#[test]
fn tui_1_tui_60_the_checks_are_run_when_something_has_changed_and_not_on_a_timer() {
    let mut screen = Screen::new(80, 24);
    assert_eq!(screen.app.wants_checkup(), None);
    screen.connect(vec![named("web")]);
    assert_eq!(screen.app.wants_checkup(), Some(1));
    screen.find(Ok(found()));
    // However long it takes.
    for _ in 0..100 {
        screen.wait(Duration::from_secs(600));
    }
    // A job is none of it.
    screen.hear(Said::Runner(in_state(
        "web",
        RunnerState::Busy,
        Duration::ZERO,
    )));
    screen.tell(Message::SignIn(SignIn::As("octocat".to_owned())));
    screen.hear(Said::Storage(storage()));
    assert_eq!(screen.app.wants_checkup(), None);

    let blocked = in_state("web", RunnerState::Blocked, Duration::ZERO);
    let blocked = doing(blocked, |status| {
        status.blocked_reason = BlockedReason::StorageUnavailable.into();
    });
    let account = Account {
        name: "ci".to_owned(),
        ..Default::default()
    };
    let gone = fartlek_api::storage::v1::Storage {
        unavailable_why: "its volume is not there".to_owned(),
        ..storage()
    };
    let missing = SignIn::Missing(Trouble::default());
    let changes: [&dyn Fn(&mut Screen); 6] = [
        &|screen| screen.hear(Said::Runner(blocked.clone())),
        &|screen| screen.hear(Said::Runner(named("api"))),
        &|screen| screen.hear(Said::DeletedRunner("api".to_owned())),
        &|screen| screen.hear(Said::Account(account.clone())),
        &|screen| screen.hear(Said::Storage(gone.clone())),
        &|screen| screen.tell(Message::SignIn(missing.clone())),
    ];
    for (index, change) in changes.iter().enumerate() {
        screen.wait(REST);
        change(&mut screen);
        assert_eq!(screen.app.wants_checkup(), Some(index as u64 + 2));
        screen.find(Ok(found()));
        assert_eq!(screen.app.wants_checkup(), None);
    }
}

/// GitHub is asked every time.
#[test]
fn tui_1_many_changes_at_once_are_one_checkup_or_two() {
    let mut screen = Screen::new(80, 24);
    screen.connect(vec![named("web")]);
    // While somebody looks, nobody else begins.
    screen.hear(Said::Runner(named("api")));
    assert_eq!(screen.app.wants_checkup(), Some(1));
    screen.find(Ok(found()));
    // And not at once after it either.
    screen.hear(Said::Runner(named("docs")));
    assert_eq!(screen.app.wants_checkup(), None);
    assert!(screen.app.moves_in().is_some_and(|time| time <= REST));
    screen.wait(REST);
    assert_eq!(screen.app.wants_checkup(), Some(2));
    // A late answer to an earlier one is none to this one.
    screen.tell(Message::Found {
        turn: 1,
        found: Ok(Findings::default()),
    });
    assert_eq!(screen.app.wants_checkup(), Some(2));
}

#[test]
fn tui_60_opening_it_looks_anew_and_shows_what_was_known_meanwhile() {
    let mut screen = Screen::new(80, 24);
    screen.connect(vec![named("web")]);
    screen.find(Ok(found()));
    screen.press("D");
    assert_eq!(screen.app.wants_checkup(), Some(2));
    assert!(screen.text().contains("ACC-44"));
    assert!(screen.text().contains("looking again"));
    screen.find(Ok(Findings::default()));
    assert!(screen.text().contains("All is well."));
}
