//! The view of one runner.

use std::time::Duration;

use crossterm::event::MouseEventKind;
use fartlek_api::accounts::v1::{Account, AccountKind, UserState};
use fartlek_api::daemon::v1::watch_response::Event as Said;
use fartlek_api::runners::v1::target::Kind;
use fartlek_api::runners::v1::{Run, Runner, RunnerSettings, RunnerState, Target, WayOut};
use insta::assert_snapshot;
use ratatui::style::Modifier;

use crate::Message;
use crate::testing::{Screen, being, both, doing, in_state, named, unsure};

const HOUR: Duration = Duration::from_secs(3600);

/// The account `ci`.
fn ci(administrator: bool) -> Said {
    Said::Account(Account {
        name: "ci".to_owned(),
        user: "ci".to_owned(),
        kind: AccountKind::Existing.into(),
        user_state: UserState::Present.into(),
        administrator,
        ..Default::default()
    })
}

/// A runner about which there is much to say.
fn ios() -> Runner {
    let runner = in_state("ios-app-1", RunnerState::Busy, Duration::from_secs(192));
    let runner = being(runner, |identity| {
        identity.pool = "ios-app".to_owned();
        identity.target = Some(Target {
            kind: Some(Kind::Repository("acme/ios-app".to_owned())),
            ..Default::default()
        });
    });
    let runner = doing(runner, |status| {
        status.job = "build-and-test / ios".to_owned();
        status.way_out = way_out(
            "To stop it after this job, run `fartlek stop ios-app-1`.",
            "fartlek stop ios-app-1",
        );
    });
    settled(Runner {
        settings: Some(RunnerSettings {
            labels: vec!["xcode".to_owned(), "arm".to_owned()],
            env: [("TOKEN", "hidden"), ("CI_HOME", "/ci")]
                .map(|(name, value)| (name.to_owned(), value.to_owned()))
                .into(),
            ..Default::default()
        }),
        ..runner
    })
}

/// Registered once, with a mark, and meant to run.
fn settled(mut runner: Runner) -> Runner {
    let settings = runner.settings.get_or_insert_default();
    settings.run = Run::Running.into();
    Runner {
        registrations: 1,
        mark: "fartlek-0123456789abcdef".to_owned(),
        ..runner
    }
}

fn way_out(advice: &str, command: &str) -> Option<WayOut> {
    Some(WayOut {
        advice: advice.to_owned(),
        command: command.to_owned(),
    })
}

fn failed() -> Runner {
    let runner = in_state("api", RunnerState::Failed, 3 * HOUR);
    settled(doing(runner, |status| {
        status.why = "GitHub does not know its registration any more".to_owned();
        status.way_out = way_out(
            "To register it again, run `fartlek repair api`.",
            "fartlek repair api",
        );
    }))
}

fn blocked() -> Runner {
    let runner = in_state("mac-app", RunnerState::Blocked, HOUR);
    settled(doing(runner, |status| {
        status.why = "the user it runs as is not signed in to this machine".to_owned();
        status.way_out = way_out(
            "It starts by itself when you sign in at the desktop as that user. You can switch to another \
             user after that. To stop it from waiting, run `fartlek stop mac-app`.",
            "fartlek stop mac-app",
        );
    }))
}

/// Opens the view of the first runner in the list.
fn open(screen: &mut Screen, runners: Vec<Runner>) {
    screen.connect(runners);
    screen.hear(ci(false));
    screen.press("enter");
}

#[test]
fn tui_30_the_overview_shows_everything_about_a_runner() {
    assert_snapshot!(both(|screen| open(screen, vec![ios()])));
}

#[test]
fn tui_30_a_failed_runner_says_why_and_what_to_do_next() {
    assert_snapshot!(both(|screen| open(screen, vec![failed()])));
}

#[test]
fn tui_30_a_blocked_runner_says_why_and_what_to_do_next() {
    assert_snapshot!(both(|screen| open(screen, vec![blocked()])));
}

#[test]
fn tui_30_run_99_a_runner_of_whose_output_a_part_was_missed_says_so_and_names_no_job() {
    let web = |state| settled(unsure("web", state, HOUR));
    assert_snapshot!(
        "a_runner_that_may_be_busy",
        both(|screen| open(screen, vec![web(RunnerState::Busy)]))
    );
    assert_snapshot!(
        "a_runner_that_may_be_busy_and_is_draining",
        both(|screen| open(screen, vec![web(RunnerState::Draining)]))
    );
    // It says something, and all is known again.
    let mut screen = Screen::new(80, 24);
    open(&mut screen, vec![web(RunnerState::Busy)]);
    assert!(
        screen
            .text()
            .contains("Output      part of it was missed, 30 minutes ago")
    );
    screen.hear(Said::Runner(named("web")));
    assert!(!screen.text().contains("Output"), "{}", screen.text());
}

/// The state is a word and a symbol in every one (TUI-10).
#[test]
fn tui_30_every_state_has_an_overview() {
    let states = (0..).map_while(|number| RunnerState::try_from(number).ok());
    let states: Vec<_> = states.collect();
    assert_eq!(states.len(), 11);
    for state in states {
        let mut screen = Screen::new(80, 24);
        open(&mut screen, vec![in_state("web", state, HOUR)]);
        let name = state.as_str_name().trim_start_matches("RUNNER_STATE_");
        let name = match name {
            "UNSPECIFIED" => "unknown".to_owned(),
            name => name.to_lowercase(),
        };
        let shown = screen.text();
        assert!(shown.contains(&format!("{name} for 1h")), "{shown}");
    }
}

#[test]
fn tui_30_an_organisation_has_a_group() {
    let shared = |group: &str| {
        being(named("shared"), |identity| {
            identity.group = group.to_owned();
            identity.target = Some(Target {
                kind: Some(Kind::Organisation("example-org".to_owned())),
                ..Default::default()
            });
        })
    };
    let mut screen = Screen::new(80, 24);
    open(&mut screen, vec![shared("")]);
    let shown = screen.text();
    assert!(shown.contains("example-org (org)"), "{shown}");
    assert!(shown.contains("https://github.com/example-org"), "{shown}");
    assert!(shown.contains("Group       the default one"), "{shown}");
    screen.hear(Said::Runner(shared("fast")));
    assert!(screen.text().contains("Group       fast"));
}

#[test]
fn tui_30_acc_11_jobs_of_someone_with_too_many_rights_are_warned_of() {
    let mut screen = Screen::new(80, 24);
    open(&mut screen, vec![ios()]);
    assert!(!screen.text().contains("administrator"));
    screen.hear(ci(true));
    let shown = screen.text();
    assert!(
        shown.contains("▲ Jobs of `ios-app-1` run as `ci`"),
        "{shown}"
    );
    screen.hear(Said::DeletedAccount("ci".to_owned()));
    assert!(!screen.text().contains("administrator"));
}

#[test]
fn tui_30_tui_1_the_overview_changes_as_the_runner_does() {
    let mut screen = Screen::new(80, 24);
    open(&mut screen, vec![ios()]);
    assert!(screen.text().contains("busy for 3m 12s"));
    screen.wait(Duration::from_secs(1));
    assert!(screen.text().contains("busy for 3m 13s"));
    assert_eq!(screen.app.moves_in(), Some(Duration::from_secs(1)));
    let starting = in_state("ios-app-1", RunnerState::Starting, Duration::ZERO);
    screen.hear(Said::Runner(starting));
    assert!(screen.text().contains("starting for 1s"));
    assert_eq!(screen.app.moves_in(), Some(Duration::from_millis(100)));
}

#[test]
fn tui_30_a_runner_that_was_removed_is_said_to_be_gone() {
    let mut screen = Screen::new(80, 24);
    open(&mut screen, vec![named("web")]);
    screen.hear(Said::DeletedRunner("web".to_owned()));
    assert_snapshot!(screen.frame());
    screen.hear(Said::Runner(named("web")));
    assert!(screen.text().contains("idle for 1h"));
}

#[test]
fn tui_25_a_runner_is_not_said_to_be_gone_while_the_daemon_is() {
    let mut screen = Screen::new(80, 24);
    open(&mut screen, vec![named("web")]);
    screen.tell(Message::Lost);
    let shown = screen.text();
    assert!(shown.contains("Connecting to the daemon again"), "{shown}");
    assert!(!shown.contains("any more"), "{shown}");
    screen.connect(vec![named("web")]);
    assert!(screen.text().contains("idle for 1h"));
}

#[test]
fn tui_81_enter_opens_the_current_runner_and_esc_goes_back_to_it() {
    let mut screen = Screen::new(80, 24);
    screen.press("enter");
    // There is nothing to open yet.
    screen.connect(vec![named("api"), named("web")]);
    assert!(screen.text().contains("2 runners"));
    screen.press("j enter");
    assert!(screen.text().contains("https://github.com/acme/web"));
    screen.press("esc");
    let dashboard = screen.frame();
    assert!(dashboard.contains("2 runners"));
    screen.press("enter q");
    assert!(screen.app.is_leaving());
}

/// The smallest window has less room than there is to say.
#[test]
fn tui_81_tui_4_an_overview_that_does_not_fit_scrolls() {
    let mut screen = Screen::new(60, 15);
    open(&mut screen, vec![ios()]);
    let top = screen.frame();
    let has_end = |screen: &Screen| screen.text().contains("run `fartlek stop");
    assert!(top.contains("more below") && !has_end(&screen));
    screen.press("k");
    assert_eq!(screen.frame(), top);
    for (forth, back) in [("j", "k"), ("down", "up"), ("G", "g"), ("end", "home")] {
        screen.press(forth);
        assert_ne!(screen.frame(), top, "{forth}");
        screen.press(back);
        assert_eq!(screen.frame(), top, "{back}");
    }
    screen.press("G");
    let end = screen.frame();
    assert!(has_end(&screen) && !end.contains("more below"));
    screen.press("j");
    assert_eq!(screen.frame(), end);
    screen.mouse(MouseEventKind::ScrollUp, 5, 5);
    assert_ne!(screen.frame(), end);
    // Nothing is above a window that has room for all of it.
    screen.press("G");
    screen.resize(80, 24);
    assert!(screen.text().contains("State"));
}

#[test]
fn tui_81_tui_4_every_way_to_a_tab_leads_there() {
    let mut screen = Screen::new(80, 24);
    open(&mut screen, vec![named("web")]);
    let tab = |screen: &Screen| {
        let frame = screen.draw();
        let line = (0..80).map(|x| &frame[(x, 2)]);
        let current = line.filter(|cell| cell.modifier.contains(Modifier::REVERSED));
        let current: String = current.map(|cell| cell.symbol()).collect();
        let shown = screen.text().contains("Should be");
        assert_eq!(shown, current.contains("Overview"));
        current
    };
    assert_eq!(tab(&screen), " 1 Overview ");
    for (keys, there) in [
        ("tab", " 2 Jobs "),
        ("tab", " 3 Logs "),
        ("tab", " 1 Overview "),
        ("shift-tab", " 3 Logs "),
        ("shift-tab", " 2 Jobs "),
        ("shift-tab", " 1 Overview "),
        ("3", " 3 Logs "),
        ("2", " 2 Jobs "),
        ("2", " 2 Jobs "),
        ("9", " 2 Jobs "),
        ("1", " 1 Overview "),
    ] {
        screen.press(keys);
        assert_eq!(tab(&screen), there, "{keys}");
    }
    screen.click("2 Jobs");
    assert_eq!(tab(&screen), " 2 Jobs ");
    // Nothing is there.
    screen.click("web");
    assert_eq!(tab(&screen), " 2 Jobs ");
    screen.click("3 Logs");
    assert_eq!(tab(&screen), " 3 Logs ");
    screen.click("1 Overview");
    assert_eq!(tab(&screen), " 1 Overview ");
}

#[test]
fn tui_70_every_key_of_a_runner_is_in_its_help() {
    let mut screen = Screen::new(80, 30);
    open(&mut screen, vec![named("web")]);
    screen.press("?");
    let help = screen.text();
    for key in [
        "Tab",
        "Shift-Tab",
        "1",
        "2",
        "3",
        "j ↓",
        "k ↑",
        "s",
        "r",
        "d",
        "L",
        "g Home",
        "G End",
        "?",
        ": Ctrl-P",
        "Esc",
        "q Ctrl-C",
    ] {
        assert!(help.contains(&format!("\n   {key} ")), "{key}");
    }
}

#[test]
fn tui_7_every_size_of_an_overview_can_be_drawn() {
    let long = being(ios(), |identity| identity.name = "n".repeat(63));
    for runner in [long, failed()] {
        let mut screen = Screen::new(80, 24);
        open(&mut screen, vec![runner]);
        for width in 60..130 {
            for height in [15, 16, 24, 40] {
                screen.resize(width, height);
                let shown = screen.text();
                let first = shown.lines().nth(2).unwrap();
                assert!(
                    first.contains("busy") || first.contains("failed"),
                    "{shown}"
                );
            }
        }
    }
}
