use std::time::Duration;

use crossterm::event::{MouseButton, MouseEventKind};
use fartlek_api::daemon::v1::watch_response::Event as Said;
use fartlek_api::runners::v1::target::Kind;
use fartlek_api::runners::v1::{BlockedReason, FailedReason, Runner, RunnerState, Target};
use insta::assert_snapshot;
use ratatui::style::{Color, Modifier};

use crate::testing::{Screen, being, both, doing, in_state, named, start};

const fn minutes(minutes: u64) -> Duration {
    Duration::from_secs(minutes * 60)
}

fn busy(name: &str, job: &str, time: Duration) -> Runner {
    let runner = in_state(name, RunnerState::Busy, time);
    doing(runner, |status| status.job = job.to_owned())
}

fn blocked(name: &str, reason: BlockedReason) -> Runner {
    let runner = in_state(name, RunnerState::Blocked, minutes(6));
    doing(runner, |status| status.blocked_reason = reason.into())
}

fn failed(name: &str, reason: FailedReason) -> Runner {
    let runner = in_state(name, RunnerState::Failed, minutes(6));
    doing(runner, |status| status.failed_reason = reason.into())
}

fn in_pool(runner: Runner, pool: &str) -> Runner {
    being(runner, |identity| {
        identity.pool = pool.to_owned();
        identity.target = Some(Target {
            kind: Some(Kind::Repository(format!("acme/{pool}"))),
            ..Default::default()
        });
    })
}

/// The machine in the picture in the spec.
fn machine() -> Vec<Runner> {
    let ios = |runner| in_pool(runner, "ios-app");
    let organisation = Target {
        kind: Some(Kind::Organisation("example-org".to_owned())),
        ..Default::default()
    };
    vec![
        ios(busy(
            "ios-app-1",
            "build-and-test / ios",
            Duration::from_secs(192),
        )),
        ios(in_state("ios-app-2", RunnerState::Idle, minutes(41))),
        in_state("web", RunnerState::Idle, minutes(120)),
        being(
            blocked("mac-app", BlockedReason::SessionRequired),
            |identity| identity.account = "desktop".to_owned(),
        ),
        being(
            in_state("shared", RunnerState::Stopped, minutes(1500)),
            |identity| identity.target = Some(organisation),
        ),
    ]
}

/// The names in the list, from top to bottom.
fn names(screen: &Screen) -> Vec<String> {
    let text = screen.text();
    let lines = text.lines().skip(3);
    let lines = lines.take_while(|line| !line.starts_with('─'));
    lines.map(name_in).filter(|name| !name.is_empty()).collect()
}

/// The name in the line of a runner.
fn name_in(line: &str) -> String {
    let from_name = line.chars().skip(17);
    from_name.take_while(|c| *c != ' ').collect()
}

/// The runner whose line is shown the other way round.
fn current(screen: &Screen) -> String {
    let frame = screen.draw();
    let is_reversed = |y: &usize| {
        let modifier = frame[(0, *y as u16)].modifier;
        modifier.contains(Modifier::REVERSED)
    };
    let text = screen.text();
    let lines: Vec<_> = text.lines().collect();
    let found: Vec<_> = (0..lines.len()).filter(is_reversed).collect();
    assert_eq!(found.len(), 1);
    name_in(lines[found[0]])
}

#[test]
fn tui_21_the_dashboard_shows_every_runner() {
    assert_snapshot!(both(|screen| screen.connect(machine())));
}

#[test]
fn tui_7_in_the_narrowest_window_the_least_important_columns_give_way() {
    let mut screen = Screen::new(60, 15);
    screen.connect(machine());
    assert_snapshot!(screen.frame());
}

/// Every state, and every reason there can be for being blocked or having failed.
#[test]
fn tui_10_every_state_has_a_symbol_a_word_and_a_colour() {
    let job = |state| {
        doing(
            in_state(&format!("{state:?}").to_lowercase(), state, minutes(6)),
            |status| {
                if matches!(state, RunnerState::Busy | RunnerState::Draining) {
                    status.job = "build / test".to_owned();
                }
            },
        )
    };
    let mut runners: Vec<_> = (0..)
        .map_while(|number| RunnerState::try_from(number).ok())
        .filter(|state| !matches!(state, RunnerState::Blocked | RunnerState::Failed))
        .map(job)
        .collect();
    let reasons = (0..).map_while(|number| BlockedReason::try_from(number).ok());
    runners.extend(reasons.map(|reason| blocked(&format!("b{}", reason as i32), reason)));
    let reasons = (0..).map_while(|number| FailedReason::try_from(number).ok());
    runners.extend(reasons.map(|reason| failed(&format!("f{}", reason as i32), reason)));
    // One for each: the two that a newer daemon could send without a reason we know as well.
    assert_eq!(runners.len(), 9 + 4 + 6);
    assert_snapshot!(both(|screen| screen.connect(runners.clone())));
}

/// The states and colours are the ones in the spec's table.
#[test]
fn tui_10_the_symbols_and_colours_are_the_ones_in_the_spec() {
    let spec = include_str!("../../../../specs/tui/spec.md");
    let mut states = 0;
    for row in spec.lines().filter(|line| line.starts_with("| `")) {
        let cells: Vec<_> = row.split('|').map(str::trim).collect();
        let [_, names, symbol, color, _] = cells[..] else {
            panic!("{row}");
        };
        for name in names.split(',').map(|name| name.trim().trim_matches('`')) {
            let value = format!("RUNNER_STATE_{}", name.to_uppercase());
            let state = RunnerState::from_str_name(&value).unwrap();
            let mut screen = Screen::new(80, 24);
            screen.connect(vec![in_state("web", state, minutes(1))]);
            let frame = screen.draw();
            let cell = &frame[(2, 3)];
            match symbol {
                "spinner" => assert!("⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏".contains(cell.symbol()), "{name}"),
                _ => assert_eq!(symbol, format!("`{}`", cell.symbol()), "{name}"),
            }
            let looks = match cell.fg {
                Color::Yellow => "amber".to_owned(),
                Color::Reset => "dim".to_owned(),
                color => color.to_string().to_lowercase(),
            };
            assert_eq!(looks, color, "{name}");
            assert!(screen.text().contains(name));
            states += 1;
        }
    }
    assert_eq!(states, 10);
}

#[test]
fn tui_11_only_what_needs_a_person_is_amber() {
    let amber = |runners| {
        let mut screen = Screen::new(120, 40);
        screen.connect(runners);
        let frame = screen.draw();
        let is_amber = |y: &u16| (0..120).any(|x| frame[(x, *y)].fg == Color::Yellow);
        (0..40).filter(is_amber).count()
    };
    let mut runners = machine();
    // Its own line, and the one at the bottom that says how many there are.
    assert_eq!(amber(runners.clone()), 2);
    runners.remove(3);
    assert_eq!(amber(runners), 0);
}

#[test]
fn tui_12_a_runner_moves_only_while_work_is_in_progress() {
    let mut screen = Screen::new(80, 24);
    let turn = Duration::from_millis(100);
    screen.connect(machine());
    let before = screen.frame();
    screen.wait(turn);
    assert_eq!(screen.frame(), before);
    assert_eq!(screen.app.moves_in(), Some(Duration::from_secs(1)));

    screen.hear(Said::Runner(in_state(
        "web",
        RunnerState::Starting,
        minutes(0),
    )));
    assert_eq!(screen.app.moves_in(), Some(turn));
    let before = screen.frame();
    screen.wait(turn);
    assert_ne!(screen.frame(), before);
}

#[test]
fn tui_22_the_time_in_a_state_counts_up() {
    let mut screen = Screen::new(80, 24);
    screen.connect(vec![in_state("web", RunnerState::Idle, minutes(2))]);
    assert!(screen.text().contains("2m 0s"));
    screen.wait(Duration::from_secs(1));
    assert!(screen.text().contains("2m 1s"));
    screen.wait(minutes(60));
    assert!(screen.text().contains("1h"));
}

#[test]
fn tui_1_the_list_follows_what_the_daemon_says() {
    let mut screen = Screen::new(80, 24);
    screen.connect(vec![named("web"), named("api")]);
    assert_eq!(names(&screen), ["api", "web"]);
    screen.hear(Said::Runner(busy("web", "build", minutes(0))));
    screen.hear(Said::Runner(in_state(
        "docs",
        RunnerState::Installing,
        minutes(0),
    )));
    screen.hear(Said::DeletedRunner("api".to_owned()));
    assert_eq!(names(&screen), ["docs", "web"]);
    assert!(screen.text().contains("2 runners · 1 busy"));
    assert!(screen.text().contains("build"));
}

#[test]
fn tui_21_pools_stand_together_and_who_needs_someone_is_at_the_top() {
    let mut screen = Screen::new(120, 40);
    screen.connect(vec![
        in_pool(named("web-10"), "web"),
        in_pool(named("web-2"), "web"),
        named("web-1a"),
        named("api"),
        in_pool(named("web-1"), "web"),
        named("zoo"),
    ]);
    let calm = ["api", "web-1", "web-2", "web-10", "web-1a", "zoo"];
    assert_eq!(names(&screen), calm);
    screen.hear(Said::Runner(in_pool(
        failed("web-10", FailedReason::KeepsDying),
        "web",
    )));
    screen.hear(Said::Runner(blocked("zoo", BlockedReason::AccountMissing)));
    let troubled = ["web-10", "zoo", "api", "web-1", "web-2", "web-1a"];
    assert_eq!(names(&screen), troubled);
}

#[test]
fn tui_24_without_runners_it_says_what_fartlek_is() {
    assert_snapshot!(both(|screen| screen.connect(vec![])));
}

#[test]
fn tui_24_a_offers_to_add_a_runner() {
    let mut screen = Screen::new(80, 24);
    screen.connect(vec![]);
    screen.press("a");
    assert_snapshot!(screen.frame());
    screen.press("esc");
    assert!(screen.text().contains("to add the first runner"));
}

#[test]
fn tui_81_the_keys_that_move_move() {
    let mut screen = Screen::new(80, 24);
    screen.connect(["a", "b", "c", "d"].map(named).to_vec());
    for (keys, at) in [
        ("", "a"),
        ("k", "a"),
        ("j", "b"),
        ("down", "c"),
        ("up", "b"),
        ("k", "a"),
        ("G", "d"),
        ("j", "d"),
        ("g", "a"),
        ("end", "d"),
        ("home", "a"),
    ] {
        screen.press(keys);
        assert_eq!(current(&screen), at, "{keys}");
    }
}

#[test]
fn tui_81_the_current_runner_stays_the_same_when_the_list_changes() {
    let mut screen = Screen::new(80, 24);
    screen.connect(["a", "b", "c"].map(named).to_vec());
    screen.press("j");
    screen.hear(Said::Runner(failed("c", FailedReason::KeepsDying)));
    assert_eq!(
        (names(&screen), current(&screen).as_str()),
        (vec!["c".to_owned(), "a".to_owned(), "b".to_owned()], "b")
    );
    // The one that takes its place.
    screen.hear(Said::DeletedRunner("b".to_owned()));
    assert_eq!(current(&screen), "a");
    // It is the same one after the daemon was away.
    screen.tell(crate::Message::Lost);
    screen.connect(["0", "a", "b"].map(named).to_vec());
    assert_eq!(current(&screen), "a");
}

#[test]
fn tui_4_a_click_makes_a_runner_the_current_one() {
    let mut screen = Screen::new(80, 24);
    screen.connect(["ant", "bee", "cat"].map(named).to_vec());
    screen.click("cat");
    assert_eq!(current(&screen), "cat");
    // There is nothing to choose here.
    for text in ["NAME", "3 runners"] {
        screen.click(text);
        assert_eq!(current(&screen), "cat");
    }
    screen.mouse(MouseEventKind::Down(MouseButton::Left), 5, 12);
    assert_eq!(current(&screen), "cat");
}

#[test]
fn tui_4_the_wheel_scrolls_a_long_list() {
    let mut screen = Screen::new(80, 24);
    let all: Vec<_> = (10..60).map(|number| format!("r{number}")).collect();
    screen.connect(all.iter().map(|name| named(name)).collect());
    let room = names(&screen).len();
    assert_eq!(names(&screen), all[..room]);
    screen.mouse(MouseEventKind::ScrollDown, 5, 5);
    assert_eq!(names(&screen), all[3..3 + room]);
    // The current one stays inside the window.
    assert_eq!(current(&screen), "r13");
    screen.press("G");
    assert_eq!(names(&screen), all[50 - room..]);
    assert_eq!(current(&screen), "r59");
    screen.mouse(MouseEventKind::ScrollUp, 5, 5);
    assert_eq!(names(&screen), all[47 - room..47]);
    assert_eq!(current(&screen), "r56");
    // A click counts from what is in the window.
    screen.click("r50");
    assert_eq!(current(&screen), "r50");
    screen.resize(80, 60);
    assert_eq!(names(&screen), all);
}

#[test]
fn tui_10_a_clock_that_was_put_back_is_no_reason_to_fail() {
    let mut screen = Screen::new(80, 24);
    let later = Some((start() + minutes(5)).into());
    screen.connect(vec![doing(named("web"), |status| status.since = later)]);
    assert!(screen.text().contains("0s"));
}
