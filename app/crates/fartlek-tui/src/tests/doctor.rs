use std::time::Duration;

use fartlek_api::accounts::v1::Account;
use fartlek_api::daemon::v1::Acceptable;
use fartlek_api::daemon::v1::watch_response::Event as Said;
use fartlek_api::runners::v1::{BlockedReason, RunnerState};
use insta::assert_snapshot;

use crate::checkup::REST;
use crate::testing::{Screen, both, doing, in_state, named, start, storage};
use crate::{Accepted, Deed, Finding, Findings, Message, SignIn, Trouble, Unchecked};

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
                acceptable: None,
            },
            Finding {
                rule: "STO-34".to_owned(),
                what: "There are only 12 GB free where the storage root is.".to_owned(),
                why: "A job that finds no room fails.".to_owned(),
                next: "Make room on that volume.".to_owned(),
                is_state_of_runner: false,
                acceptable: None,
            },
            Finding {
                rule: "RUN-5".to_owned(),
                what: "The runner `web` is blocked, because its user is gone.".to_owned(),
                why: "It runs no jobs until then.".to_owned(),
                next: "To remove it, run `fartlek rm web`.".to_owned(),
                is_state_of_runner: true,
                acceptable: None,
            },
        ],
        unchecked: vec![Unchecked {
            rules: vec!["STO-32".to_owned(), "STO-35".to_owned()],
            why: "The system did not say what kind of volume this is.".to_owned(),
        }],
        accepted: vec![],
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
    assert!(screen.text().contains("1 runner"));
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

/// Files are written all the time. Only that there is too little room now, or enough again, is a reason.
#[test]
fn tui_1_sto_34_how_much_is_free_is_no_reason_to_look_until_it_is_too_little() {
    let mut screen = Screen::new(80, 24);
    screen.connect(vec![named("web")]);
    screen.find(Ok(Findings::default()));
    let mut looks_with = |free| {
        screen.wait(REST);
        screen.hear(Said::Storage(fartlek_api::storage::v1::Storage {
            free_bytes: Some(free),
            ..storage()
        }));
        let looks = screen.app.wants_checkup().is_some();
        if looks {
            screen.find(Ok(Findings::default()));
        }
        looks
    };
    assert!(!looks_with(400_000_000_000));
    assert!(!looks_with(20_000_000_000));
    assert!(looks_with(19_999_999_999));
    assert!(!looks_with(1));
    assert!(looks_with(30_000_000_000));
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

/// The runner that waits is one of the things, and is not counted twice.
#[test]
fn tui_60_the_dashboard_counts_what_the_machine_needs() {
    let blocked = |name| in_state(name, RunnerState::Blocked, Duration::from_secs(60));
    assert_snapshot!(both(|screen| {
        screen.connect(vec![named("api"), blocked("web")]);
        screen.find(Ok(found()));
    }));
}

fn status(screen: &Screen) -> String {
    let text = screen.text();
    let lines: Vec<_> = text.lines().collect();
    lines[lines.len() - 2].trim().to_owned()
}

#[test]
fn tui_60_a_dashboard_that_looks_well_hides_nothing() {
    let some = |findings: &[Finding], unchecked: &[Unchecked]| {
        Ok(Findings {
            findings: findings.to_vec(),
            unchecked: unchecked.to_vec(),
            accepted: vec![],
        })
    };
    let Findings {
        findings,
        unchecked,
        ..
    } = found();
    let trouble = Err(Trouble::default());
    for (found, expected) in [
        (some(&[], &[]), ""),
        // The list says this one.
        (some(&findings[2..], &[]), ""),
        (some(&findings[..1], &[]), "1 needs you · D shows it"),
        (some(&findings, &unchecked), "2 need you · D shows them"),
        (some(&[], &unchecked), "1 not checked · D shows it"),
        (trouble, "1 not checked · D shows it"),
    ] {
        let mut screen = Screen::new(80, 24);
        screen.connect(vec![]);
        screen.find(found.clone());
        assert_eq!(status(&screen), expected);
        let mut screen = Screen::new(80, 24);
        screen.connect(vec![named("web")]);
        screen.find(found);
        let expected = format!("1 runner · {expected}");
        let expected = expected.trim_end_matches(" · ");
        assert_eq!(status(&screen), expected);
    }
}

/// In the narrowest window, what is at work goes first.
#[test]
fn tui_60_the_count_is_there_at_every_width() {
    let mut screen = Screen::new(60, 24);
    let busy = |name: &str| in_state(name, RunnerState::Busy, Duration::ZERO);
    let many = (10..40).map(|number| busy(&format!("web-{number}")));
    screen.connect(many.collect());
    let mut found = found();
    found.findings = vec![found.findings[0].clone(); 10];
    screen.find(Ok(found));
    let wide = "30 runners · 30 busy · 10 need you · D shows them";
    assert_eq!(status(&screen), wide);
    screen.press("space space");
    let narrow = "30 runners · 2 selected · 10 need you · D shows them";
    assert_eq!(status(&screen), narrow);
}

fn acceptable(rule: &str, covers: &str) -> Acceptable {
    Acceptable {
        rule: rule.to_owned(),
        account: "ci".to_owned(),
        covers: vec![covers.to_owned()],
    }
}

/// A shared account that can be accepted, something that cannot, and a home that was accepted.
fn with_choices() -> Findings {
    let mut found = found();
    found.findings.truncate(2);
    found.findings[0].acceptable = Some(acceptable("ACC-44", "acme/api"));
    found.unchecked.clear();
    found.accepted = vec![Accepted {
        finding: Finding {
            rule: "ACC-28".to_owned(),
            what: "The home of `ci` is not on the volume with the storage root.".to_owned(),
            next: "To take that back, run `fartlek doctor accept ACC-28 ci --undo`.".to_owned(),
            acceptable: Some(acceptable("ACC-28", "/Users/ci")),
            ..Finding::default()
        },
        by: "nick".to_owned(),
        at: Some(start() - Duration::from_secs(2 * 86_400)),
    }];
    found
}

fn accepting(screen: &mut Screen, found: Findings) {
    screen.connect(vec![named("web")]);
    screen.press("D");
    screen.find(Ok(found));
    screen.press("a");
}

#[test]
fn tui_61_acc_49_what_was_accepted_is_at_the_end_and_needs_nobody() {
    let mut screen = Screen::new(80, 30);
    screen.connect(vec![named("web")]);
    screen.press("D");
    screen.find(Ok(with_choices()));
    assert_snapshot!(screen.frame());
    assert!(screen.text().contains("2 need you"));

    let mut only_accepted = with_choices();
    only_accepted.findings.clear();
    let mut screen = Screen::new(80, 24);
    screen.connect(vec![named("web")]);
    screen.find(Ok(only_accepted));
    assert_eq!(status(&screen), "1 runner");
    screen.press("D");
    assert!(screen.text().contains("All is well."));
    assert!(screen.text().contains("`nick` accepted this 2 days ago."));
}

#[test]
fn tui_61_a_lists_what_can_be_accepted_and_what_was() {
    assert_snapshot!(both(|screen| accepting(screen, with_choices())));
}

#[test]
fn tui_61_tui_81_every_key_of_the_list_does_what_it_says() {
    let mut screen = Screen::new(80, 24);
    accepting(&mut screen, with_choices());
    assert!(screen.text().contains("Enter accept"));
    for (down, up) in [("j", "k"), ("down", "up")] {
        screen.press(down);
        assert!(screen.text().contains("Enter take back"));
        // There is nothing after the last one.
        screen.press(down);
        assert!(screen.text().contains("Enter take back"));
        screen.press(up);
        assert!(screen.text().contains("Enter accept"));
    }
    for leave in ["esc", "n"] {
        screen.press(leave);
        assert!(screen.text().contains("▲ needs you · STO-34"));
        screen.press("a");
        assert!(screen.text().contains("Which warning is fine"));
    }
    assert_eq!(screen.errands(), []);

    screen.press("enter");
    let accept = Deed::Accept(acceptable("ACC-44", "acme/api"));
    assert_eq!(screen.errands(), [("ACC-44 for ci".to_owned(), accept)]);
    assert!(screen.text().contains("Accepting ACC-44 for ci"));
    screen.finish(1);
    assert!(screen.text().contains("Accepted ACC-44 for ci."));
    screen.press("a j enter");
    let take_back = Deed::TakeBack(acceptable("ACC-28", "/Users/ci"));
    assert_eq!(screen.errands(), [("ACC-28 for ci".to_owned(), take_back)]);
    screen.finish(2);
    assert!(
        screen
            .text()
            .contains("Took back the acceptance of ACC-28 for ci.")
    );
}

/// Without that, `a` does nothing, and is not shown.
#[test]
fn tui_61_the_key_is_there_only_if_there_is_something_to_accept() {
    let mut screen = Screen::new(80, 24);
    accepting(&mut screen, found());
    assert!(!screen.text().contains("a accept"));
    assert!(!screen.text().contains("Which warning is fine"));
    screen.press("esc D");
    screen.find(Ok(with_choices()));
    assert!(screen.text().contains("a accept"));
}

/// Also if somebody was looking already, who may have looked before it was accepted.
#[test]
fn tui_61_acc_50_the_doctor_looks_again_after_it() {
    let mut screen = Screen::new(80, 24);
    accepting(&mut screen, with_choices());
    let before = screen.app.wants_checkup();
    assert_eq!(before, None);
    screen.press("enter");
    screen.finish(1);
    let after = screen.app.wants_checkup();
    assert!(after.is_some());
    screen.press("a enter");
    screen.refuse(
        2,
        Trouble {
            what: "accept ACC-44 for ci".to_owned(),
            why: "there is more to it now than you saw".to_owned(),
            next: "Look again.".to_owned(),
        },
    );
    // The rest of it is on the next line.
    assert!(screen.text().contains("there is more to it now than you"));
    assert_eq!(screen.app.wants_checkup(), after);
    screen.find(Ok(with_choices()));
    assert!(screen.app.wants_checkup() > after);
    screen.press("esc");
    assert!(!screen.text().contains("there is more to it"));
}

/// The list changes under whoever reads it. What they chose stays chosen.
#[test]
fn tui_61_the_current_one_stays_current_and_the_page_follows() {
    let mut screen = Screen::new(60, 15);
    accepting(&mut screen, with_choices());
    screen.press("j");
    assert!(screen.text().contains("accepted · ACC-28 for ci"));
    let mut fewer = with_choices();
    fewer.findings.remove(0);
    for (runner, found, expected) in [
        ("api", fewer, "Enter take back"),
        ("docs", Findings::default(), "There is nothing to accept"),
    ] {
        screen.wait(REST);
        screen.hear(Said::Runner(named(runner)));
        screen.find(Ok(found));
        assert!(screen.text().contains(expected), "{}", screen.text());
    }
}
