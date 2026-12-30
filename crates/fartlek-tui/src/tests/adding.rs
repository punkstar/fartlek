use fartlek_api::accounts::v1::{Account, AccountKind, AccountState, UserState};
use fartlek_api::daemon::v1::watch_response::Event as Said;
use fartlek_api::storage::v1::Storage;
use insta::assert_snapshot;

use crate::testing::{Screen, both, named, storage};
use crate::wishes::{Answer, Wish};
use crate::{Checked, Message, SignIn, Targets, Trouble};

fn account(name: &str) -> Said {
    Said::Account(Account {
        name: name.to_owned(),
        user: name.to_owned(),
        kind: AccountKind::Existing.into(),
        user_state: UserState::Present.into(),
        state: AccountState::Ready.into(),
        ..Default::default()
    })
}

fn targets() -> Answer {
    let names = ["example-org", "acme/web", "acme/api", "acme/website"];
    Answer::Targets(Targets {
        names: names.map(str::to_owned).to_vec(),
        no_organisations: None,
    })
}

fn checked(target: &str) -> Answer {
    Answer::Checked(Checked {
        target: target.to_owned(),
        taken: vec![],
    })
}

/// A machine with an account, and the page for adding.
fn open(screen: &mut Screen) {
    screen.connect(vec![named("web")]);
    screen.hear(account("ci"));
    screen.press("a");
}

fn opened() -> Screen {
    let mut screen = Screen::new(80, 24);
    open(&mut screen);
    screen.answer(targets());
    screen
}

/// The target that GitHub is asked about.
fn asked(screen: &Screen) -> Option<String> {
    match &screen.app.wishes()[2] {
        Some(Wish::Target { target, .. }) => Some(target.clone()),
        _ => None,
    }
}

fn refused() -> Trouble {
    Trouble {
        what: "add a runner for acme/web".to_owned(),
        why: "you are not an administrator of acme/web".to_owned(),
        next: "Ask one of its administrators to make you one.".to_owned(),
    }
}

#[test]
fn tui_40_repositories_and_organisations_are_there_to_choose_from() {
    assert_snapshot!(both(|screen| {
        open(screen);
        screen.answer(targets());
    }));
}

#[test]
fn tui_40_the_list_is_filtered_as_the_person_types() {
    let mut screen = opened();
    screen.type_in("WEB acme");
    let text = screen.text();
    assert!(text.contains("acme/web\n") && text.contains("acme/website"));
    assert!(!text.contains("acme/api") && !text.contains("example-org"));
    assert!(text.contains("2 of 4"));
    // Newer ones stay first.
    screen.press("enter");
    assert_eq!(asked(&screen).as_deref(), Some("acme/web"));
}

#[test]
fn tui_40_a_target_that_is_not_in_the_list_is_typed_in_full() {
    let mut screen = opened();
    screen.type_in("someone/else");
    assert_snapshot!(screen.frame());
    screen.press("enter");
    assert_eq!(asked(&screen).as_deref(), Some("someone/else"));
    // Before the list is there, and when there is none.
    let mut screen = Screen::new(80, 24);
    open(&mut screen);
    assert!(screen.text().contains("Asking GitHub"));
    screen.answer(Answer::Trouble(refused()));
    assert!(screen.text().contains("You can type a target in full"));
    screen.type_in("some-org");
    assert!(screen.text().contains("some-org (org)"));
    screen.press("enter");
    assert_eq!(asked(&screen).as_deref(), Some("some-org"));
}

#[test]
fn tui_40_organisations_that_github_does_not_list_are_said_to_be_missing() {
    let mut screen = Screen::new(80, 24);
    open(&mut screen);
    screen.answer(Answer::Targets(Targets {
        names: vec!["acme/web".to_owned()],
        no_organisations: Some("the token lacks the scope read:org".to_owned()),
    }));
    assert_snapshot!(screen.frame());
}

#[test]
fn tui_81_tui_4_every_key_of_the_list_does_what_it_says() {
    let first = |keys: &str| {
        let mut screen = opened();
        screen.press(keys);
        screen.press("enter");
        asked(&screen).unwrap()
    };
    assert_eq!(first(""), "example-org");
    assert_eq!(first("down"), "acme/web");
    assert_eq!(first("tab tab"), "acme/api");
    assert_eq!(first("down down up"), "acme/web");
    assert_eq!(first("down down shift-tab"), "acme/web");
    assert_eq!(first("up"), "example-org");
    let mut screen = opened();
    screen.click("acme/website");
    screen.press("enter");
    assert_eq!(asked(&screen).as_deref(), Some("acme/website"));

    let mut screen = opened();
    screen.press("esc");
    assert!(screen.text().contains("1 runner"));
    // Letters are text, and nothing else.
    let mut screen = opened();
    screen.type_in("q?jk");
    assert!(!screen.app.is_leaving());
    assert!(screen.text().contains("q?jk"));
}

#[test]
fn tui_81_tui_4_a_list_that_does_not_fit_scrolls() {
    let mut screen = Screen::new(60, 15);
    open(&mut screen);
    let names = (10..60).map(|number| format!("acme/app-{number}"));
    screen.answer(Answer::Targets(Targets {
        names: names.collect(),
        no_organisations: None,
    }));
    assert!(!screen.text().contains("app-59"));
    screen.tell(Message::Scroll(100));
    assert!(screen.text().contains("app-59"));
    screen.press("up enter");
    assert_eq!(asked(&screen).as_deref(), Some("acme/app-58"));
}

/// Before the person has filled in anything else.
#[test]
fn tui_43_a_target_that_is_not_the_persons_is_refused_at_once() {
    let mut screen = opened();
    screen.press("down enter");
    assert!(
        screen
            .text()
            .contains("Looking whether you can add runners for acme/web…")
    );
    screen.answer(Answer::Trouble(refused()));
    assert_snapshot!(screen.frame());
    // The next choice is another matter.
    screen.press("down enter");
    assert!(!screen.text().contains("not an administrator"));
    assert_eq!(asked(&screen).as_deref(), Some("acme/api"));
    // Esc goes back to the list first.
    screen.press("esc");
    assert_eq!(asked(&screen), None);
    assert!(screen.text().contains("4 of 4"));
    screen.press("enter");
    screen.answer(checked("acme/api"));
    assert!(screen.text().contains("Add a runner for acme/api"));
    screen.press("esc");
    assert!(screen.text().contains("4 of 4"));
}

#[test]
fn tui_43_whatever_would_stop_it_is_said_before_anything_is_typed() {
    let gone = Storage {
        unavailable_why: "the volume it is on is not there".to_owned(),
        unavailable_next: "Plug it in.".to_owned(),
        ..storage()
    };
    let nobody = SignIn::Missing(Trouble {
        what: "ask GitHub who you are".to_owned(),
        why: "no GitHub token was found".to_owned(),
        next: "Sign in with `gh auth login`.".to_owned(),
    });
    let mut pages = String::new();
    for (step, why) in [
        "the volume it is on is not there",
        "this machine has no account for its jobs",
        "no GitHub token was found",
    ]
    .into_iter()
    .enumerate()
    {
        let mut screen = Screen::new(80, 24);
        screen.connect(vec![]);
        match step {
            0 => screen.hear(Said::Storage(gone.clone())),
            1 => {}
            _ => {
                screen.hear(account("ci"));
                screen.tell(Message::SignIn(nobody.clone()));
            }
        }
        screen.press("a");
        assert!(screen.text().contains(why), "{}", screen.text());
        // GitHub need not be asked, and there is nothing to type into.
        assert_eq!(screen.app.wishes(), [None, None, None]);
        pages += &screen.frame();
        // It goes on by itself.
        screen.hear(Said::Storage(storage()));
        screen.hear(account("ci"));
        screen.tell(Message::SignIn(SignIn::As("octocat".to_owned())));
        assert!(matches!(screen.app.wishes()[2], Some(Wish::Targets { .. })));
        screen.answer(targets());
        assert!(screen.text().contains("acme/web"));
    }
    assert_snapshot!(pages);
}

/// Somebody signed in as somebody else, or for the first time.
#[test]
fn tui_43_the_list_is_the_one_of_whoever_is_signed_in() {
    let mut screen = opened();
    screen.tell(Message::SignIn(SignIn::As("octocat".to_owned())));
    assert_eq!(screen.app.wishes()[2], None);
    screen.tell(Message::SignIn(SignIn::As("hubot".to_owned())));
    assert!(matches!(screen.app.wishes()[2], Some(Wish::Targets { .. })));
}

#[test]
fn gh_7_a_token_that_is_typed_is_not_shown() {
    let mut screen = opened();
    let token = format!("ghp_{}", "a1".repeat(18));
    screen.report(crossterm::event::Event::Paste(token.clone()));
    assert!(!screen.text().contains("a1a1"));
    assert!(screen.text().contains("That looks like a token"));
    screen.press("enter");
    assert_eq!(asked(&screen), None);
}

#[test]
fn tui_25_adding_waits_for_a_daemon_that_is_away() {
    let mut screen = opened();
    screen.type_in("api");
    screen.tell(Message::Lost);
    assert!(screen.text().contains("Connecting to the daemon again"));
    screen.connect(vec![]);
    screen.hear(account("ci"));
    // What was typed is still there.
    assert!(screen.text().contains("1 of 4"));
}

#[test]
fn tui_7_every_size_of_the_targets_can_be_drawn() {
    let mut screen = opened();
    screen.press("enter");
    screen.answer(Answer::Trouble(refused()));
    for width in (60..130).step_by(7) {
        for height in 15..30 {
            screen.resize(width, height);
            assert!(screen.text().contains("Target"));
        }
    }
}
