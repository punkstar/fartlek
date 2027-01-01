use fartlek_api::daemon::v1::GetInfoResponse;
use fartlek_api::daemon::v1::watch_response::Event as Said;
use fartlek_api::storage::v1::{MarkerState, Storage};
use insta::assert_snapshot;

use crate::testing::{Screen, both, named, reached, storage};
use crate::{Message, SignIn, Trouble};

fn gone(marker: MarkerState) -> Storage {
    Storage {
        marker: marker.into(),
        unavailable_why: "it is not there".to_owned(),
        unavailable_next: "Bring it back.".to_owned(),
        ..storage()
    }
}

fn trouble() -> Trouble {
    Trouble {
        what: "ask GitHub who you are".to_owned(),
        why: "no GitHub token was found".to_owned(),
        next: "Sign in with `gh auth login`, pipe a token into `fartlek auth login --with-token`, \
               or put one in `FARTLEK_GITHUB_TOKEN`."
            .to_owned(),
    }
}

fn top(screen: &Screen) -> String {
    let text = screen.text();
    text.lines()
        .take_while(|line| !line.starts_with('─'))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn tui_20_the_header_says_what_to_do_about_each_thing_that_needs_a_person() {
    assert_snapshot!(both(|screen| {
        screen.connect(vec![named("web")]);
        screen.tell(Message::Reached {
            info: Box::default(),
            update: Some(
                "Run `sudo fartlek daemon install` to bring the daemon up to date.".to_owned(),
            ),
        });
        screen.list(vec![named("web")]);
        screen.tell(Message::SignIn(SignIn::Missing(trouble())));
        screen.hear(Said::Storage(gone(MarkerState::Missing)));
    }));
}

/// Each state of each part, in a wide window and in the narrowest.
#[test]
fn tui_20_each_part_has_a_symbol_and_a_word_for_its_state() {
    let mut page = String::new();
    for width in [100, 60] {
        let mut show = |name: &str, happen: &dyn Fn(&mut Screen)| {
            let mut screen = Screen::new(width, 24);
            screen.connect(vec![]);
            happen(&mut screen);
            page += &format!("{name}\n{}\n\n", top(&screen));
        };
        show("all is well", &|_| {});
        show("everything is asked", &|screen| {
            screen.tell(Message::Lost);
            screen.tell(reached(GetInfoResponse::default()));
        });
        show("fell behind", &|screen| screen.tell(Message::FellBehind));
        show("the daemon went away", &|screen| screen.tell(Message::Lost));
        show("no daemon", &|screen| {
            screen.tell(Message::Unreachable(trouble()));
        });
        show("another storage root", &|screen| {
            screen.hear(Said::Storage(gone(MarkerState::Another)));
        });
        show("GitHub does not answer", &|screen| {
            screen.tell(Message::SignIn(SignIn::Unclear(trouble())));
        });
    }
    assert_snapshot!(page);
}

fn with_free(bytes: u64) -> Said {
    Said::Storage(Storage {
        free_bytes: Some(bytes),
        ..storage()
    })
}

#[test]
fn tui_20_the_header_shows_how_much_room_there_is() {
    assert_snapshot!(both(|screen| {
        screen.connect(vec![named("web")]);
        screen.hear(with_free(412_000_000_000));
    }));
}

#[test]
fn tui_11_tui_20_sto_34_too_little_room_is_amber_with_what_to_do() {
    assert_snapshot!(both(|screen| {
        screen.connect(vec![named("web")]);
        screen.hear(with_free(12_000_000_000));
    }));
}

/// It is said at every width, and only below the threshold.
#[test]
fn tui_20_sto_34_what_to_do_is_there_as_long_as_there_is_too_little_room() {
    for width in 60..140 {
        let mut screen = Screen::new(width, 15);
        screen.connect(vec![]);
        for (free, is_enough) in [
            (20_000_000_000, true),
            (19_000_000_000, false),
            (0, false),
            (21_000_000_000, true),
        ] {
            screen.hear(with_free(free));
            let top = top(&screen);
            let symbol = if is_enough {
                "storage ●"
            } else {
                "storage ▲"
            };
            assert!(top.contains(symbol), "{free} at {width}:\n{top}");
            assert_eq!(top.contains("storage: Only "), !is_enough, "{top}");
        }
    }
}

/// An older daemon does not say it.
#[test]
fn tui_20_dmn_61_without_an_answer_about_room_the_storage_is_ready() {
    let mut screen = Screen::new(100, 24);
    screen.connect(vec![]);
    assert!(top(&screen).contains("storage ● ready"));
    screen.hear(with_free(412_000_000_000));
    assert!(top(&screen).contains("storage ● 412 GB free"));
    screen.hear(Said::Storage(storage()));
    assert!(top(&screen).contains("storage ● ready"));
}

#[test]
fn tui_20_what_was_wrong_is_gone_when_it_is_put_right() {
    let mut screen = Screen::new(100, 24);
    screen.connect(vec![named("web")]);
    let before = screen.frame();
    screen.hear(Said::Storage(gone(MarkerState::Missing)));
    screen.tell(Message::SignIn(SignIn::Missing(trouble())));
    assert_ne!(screen.frame(), before);
    screen.hear(Said::Storage(storage()));
    screen.tell(Message::SignIn(SignIn::As("octocat".to_owned())));
    assert_eq!(screen.frame(), before);
}

#[test]
fn tui_4_a_click_finds_the_runner_also_below_a_higher_header() {
    let mut screen = Screen::new(80, 24);
    screen.connect(vec![named("ant"), named("bee")]);
    screen.hear(Said::Storage(gone(MarkerState::Missing)));
    screen.click("bee");
    screen.press("space");
    assert!(screen.text().contains("✓ ● idle         bee"));
}

const LONG: &str = "build-machine-in-the-cupboard.example.org";

/// What happened, and what the first line has to say about it in the narrowest window.
fn unwell() -> [(&'static str, Vec<Message>); 3] {
    let old = Message::Reached {
        info: Box::default(),
        update: Some("Bring it up to date.".to_owned()),
    };
    [
        (
            "daemon ▲ not reached",
            vec![Message::Unreachable(trouble())],
        ),
        ("daemon ⠋ connecting", vec![Message::Lost]),
        (
            "daemon ▲ other version",
            vec![old, Message::SignIn(SignIn::Missing(trouble()))],
        ),
    ]
}

/// The daemon's symbol and its word are there as long as anything is.
#[test]
fn tui_7_tui_20_what_is_wrong_with_the_daemon_is_said_at_every_width_and_for_every_name() {
    for host in ["m", "runnervmee2he", LONG] {
        for (says, messages) in unwell() {
            for width in 60..140 {
                let mut screen = Screen::on(host, width, 15, true);
                for message in messages.clone() {
                    screen.tell(message);
                }
                screen.hear(Said::Storage(gone(MarkerState::Another)));
                if says.contains("version") {
                    screen.list(vec![]);
                }
                let top = top(&screen);
                assert!(top.contains(says), "{host} at {width}:\n{top}");
                assert!(top.starts_with(" fartlek "), "{top}");
            }
        }
    }
}

/// Tests that wait for a word in the first line of the real program count on this.
#[test]
fn tui_20_the_name_of_the_machine_changes_nothing_but_itself() {
    let right = |host: &str, width| {
        let mut screen = Screen::on(host, width, 15, true);
        screen.connect(vec![]);
        let top = top(&screen);
        top[top.find("daemon").unwrap()..].to_owned()
    };
    for width in 60..140 {
        let short = right("m", width);
        for host in ["", "runnervmee2he", LONG] {
            assert_eq!(right(host, width), short, "{host} at {width}");
        }
    }
}

/// From the widest to the narrowest: which words go first.
#[test]
fn tui_20_a_long_name_and_less_room() {
    let mut page = String::new();
    for width in [130, 100, 80, 70, 60] {
        page += &format!("{width} columns\n");
        let mut show = |name: &str, happen: &dyn Fn(&mut Screen)| {
            let mut screen = Screen::on(LONG, width, 15, true);
            screen.connect(vec![]);
            happen(&mut screen);
            let text = screen.text();
            page += &format!("{name}\n{}\n", text.lines().next().unwrap_or_default());
        };
        show("all is well", &|_| {});
        show("no daemon", &|screen| {
            screen.tell(Message::Unreachable(trouble()));
        });
        show("everything needs someone", &|screen| {
            screen.tell(unwell()[2].1[0].clone());
            screen.hear(Said::Storage(gone(MarkerState::Missing)));
            screen.list(vec![]);
            screen.hear(Said::Storage(gone(MarkerState::Missing)));
            screen.tell(Message::SignIn(SignIn::Missing(trouble())));
        });
        page.push('\n');
    }
    assert_snapshot!(page);
}

/// As long as versions get before 1.0.0 is out.
const ALPHA: &str = "1.0.0-alpha.4";

fn with_version(version: &'static str, width: u16) -> Screen {
    let mut screen = Screen::of(version, "mini.local", width, 15, true);
    screen.connect(vec![named("web")]);
    screen.hear(with_free(412_000_000_000));
    screen
}

#[test]
fn tui_26_the_header_shows_the_version() {
    let mut page = String::new();
    for width in [120, 100, 80, 70, 60] {
        for version in ["1.0.0", ALPHA] {
            page += &format!("{width} columns\n{}\n", top(&with_version(version, width)));
        }
    }
    assert_snapshot!(page);
}

/// It takes room from the machine's name, and from nothing else.
#[test]
fn tui_26_the_version_takes_no_word_from_the_daemon_storage_or_github() {
    let right = |screen: &Screen| {
        let top = top(screen);
        top[top.find("daemon").unwrap()..].to_owned()
    };
    for width in 60..140 {
        let mut screens = ["1", ALPHA].map(|version| with_version(version, width));
        for happen in [
            None,
            Some(Message::SignIn(SignIn::Missing(trouble()))),
            Some(Message::Lost),
            Some(Message::Unreachable(trouble())),
        ] {
            for screen in &mut screens {
                happen.iter().for_each(|happen| screen.tell(happen.clone()));
            }
            let [short, long] = &screens;
            assert_eq!(right(long), right(short), "at {width}");
            assert!(top(long).starts_with(" fartlek "), "at {width}");
        }
    }
}

#[test]
fn tui_26_a_pretend_machine_is_called_that_whether_or_not_there_is_room_for_the_version() {
    for width in 60..140 {
        let [without, with] = [
            "a-version-that-never-has-room-in-any-window-of-these",
            ALPHA,
        ]
        .map(|version| {
            let mut screen = Screen::of(version, "mini.local", width, 15, true);
            screen.tell(reached(GetInfoResponse {
                simulated: true,
                ..Default::default()
            }));
            screen.list(vec![]);
            top(&screen)
        });
        let whole = "a pretend machine";
        assert_eq!(with.contains(whole), without.contains(whole), "{with}");
    }
}

#[test]
fn tui_26_the_help_shows_the_version_at_every_width() {
    for width in 60..140 {
        for height in [15, 50] {
            let mut screen = Screen::of(ALPHA, "mini.local", width, height, true);
            screen.press("?");
            let text = screen.text();
            let bottom = text.lines().rev().take(2).collect::<String>();
            assert!(bottom.contains("fartlek 1.0.0-alpha.4"), "{width}:\n{text}");
        }
    }
}
