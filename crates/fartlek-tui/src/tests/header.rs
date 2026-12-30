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
