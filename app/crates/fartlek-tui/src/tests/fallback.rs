use fartlek_api::runners::v1::target::Kind;
use fartlek_api::runners::v1::{Runner, Target};
use insta::assert_snapshot;

use crate::testing::{Screen, both, named};
use crate::wishes::{Answer, Wish};
use crate::{Deed, TokenPage, Trouble};

const TOKEN: &str = "github_pat_not_a_real_token";

fn of_organisation(name: &str) -> Runner {
    let mut runner = named(name);
    let identity = runner.identity.as_mut().expect("an identity");
    identity.target = Some(Target {
        kind: Some(Kind::Organisation("acme".to_owned())),
        ..Default::default()
    });
    runner
}

fn page(repositories: &[&str]) -> TokenPage {
    let name = "runner-check-".to_owned() + "app";
    TokenPage {
        repositories: repositories.iter().map(|&name| name.to_owned()).collect(),
        replaced: vec![],
        address: format!(
            "https://github.com/settings/personal-access-tokens/new?name={name}&target_name=acme\
             &expires_in=366&administration=read"
        ),
        can_open: true,
        permission: "“Administration” (read-only)",
        pretend: None,
    }
}

fn ask(screen: &mut Screen) {
    screen.press(":");
    screen.type_in("fallback");
    screen.press("enter");
}

fn ready(screen: &mut Screen, page: TokenPage) {
    screen.connect(vec![named("web")]);
    ask(screen);
    screen.answer(Answer::TokenPage(page));
}

fn paste(screen: &mut Screen, text: &str) {
    screen.report(crossterm::event::Event::Paste(text.to_owned()));
}

/// The one errand there is: for which repositories it is, and its token.
fn sent(screen: &mut Screen) -> (Vec<String>, bool, String) {
    let errands = screen.errands();
    let [(_, deed)] = &errands[..] else {
        panic!("not one errand: {errands:?}");
    };
    let Deed::SaveFallbackToken {
        repositories,
        org,
        token,
    } = deed
    else {
        panic!("another errand: {deed:?}");
    };
    assert!(!format!("{deed:?}").contains(TOKEN));
    let secret = token.take().expect("a token");
    assert!(token.take().is_none(), "it can be taken once");
    (repositories.clone(), *org, secret.expose().to_owned())
}

fn bad() -> Trouble {
    Trouble {
        what: "save the fallback action's token".to_owned(),
        why: "GitHub does not accept that token".to_owned(),
        next: "Nothing was saved.".to_owned(),
    }
}

#[test]
fn tui_72_tui_73_the_page_says_what_to_do() {
    assert_snapshot!(both(|screen| ready(screen, page(&["acme/web"]))));
}

/// With everything that can be on it.
#[test]
fn tui_73_without_a_browser_the_address_is_shown_from_edge_to_edge() {
    let cannot = || TokenPage {
        can_open: false,
        replaced: vec!["acme/web".to_owned()],
        pretend: Some("github_pat_pretend".to_owned()),
        ..page(&["acme/web"])
    };
    assert_snapshot!(both(|screen| ready(screen, cannot())));
    let mut screen = Screen::new(80, 24);
    ready(&mut screen, cannot());
    let text = screen.text();
    let lines: Vec<_> = text.lines().collect();
    let first = lines.iter().position(|line| line.starts_with("https:"));
    let first = first.expect("the address at the left edge");
    let copied = lines[first].to_owned() + lines[first + 1].trim_end();
    assert_eq!(copied, cannot().address);
}

#[test]
fn tui_73_enter_opens_the_page_and_then_saves_what_is_pasted() {
    let mut screen = Screen::new(80, 24);
    screen.connect(vec![named("web")]);
    ask(&mut screen);
    let wish = Wish::TokenPage {
        repositories: vec!["acme/web".to_owned()],
        org: false,
    };
    assert_eq!(screen.app.wishes()[2], Some(wish));
    // Nothing can be typed before it is known.
    screen.type_in("x");
    screen.answer(Answer::TokenPage(page(&["acme/web"])));
    assert_eq!(screen.app.wishes()[2], None);
    screen.press("enter");
    let Some(Wish::Open { address, .. }) = screen.app.wishes()[2].clone() else {
        panic!("the page is not opened");
    };
    assert_eq!(address, page(&[]).address);
    screen.answer(Answer::Opened(true));
    assert!(screen.text().contains("is open in your browser"));
    assert_eq!(screen.app.wishes()[2], None);
    // It can be opened again, and here that fails.
    screen.press("enter");
    screen.answer(Answer::Opened(false));
    assert!(screen.text().contains("\nhttps://github.com/settings/"));

    paste(&mut screen, &format!("{TOKEN}\n"));
    assert!(screen.text().contains("Token  …"));
    assert!(!screen.text().contains("github_pat"));
    assert!(screen.text().contains("Enter save"));
    screen.press("enter");
    let saved = (vec!["acme/web".to_owned()], false, TOKEN.to_owned());
    assert_eq!(sent(&mut screen), saved);
    assert!(
        screen
            .text()
            .contains("Saving the fallback action's token for acme/web…")
    );
}

#[test]
fn tui_73_what_is_not_a_token_is_not_sent() {
    let mut screen = Screen::new(80, 24);
    ready(&mut screen, page(&["acme/web"]));
    screen.type_in("two words");
    assert!(!screen.text().contains("two words"));
    screen.press("enter");
    assert!(screen.text().contains("That is not a token."));
    assert_eq!(screen.errands(), []);
    screen.press("ctrl-u");
    assert!(!screen.text().contains("That is not a token."));
}

#[test]
fn tui_74_when_it_is_saved_the_page_says_how_to_use_it() {
    assert_snapshot!(both(|screen| {
        ready(screen, page(&["acme/web"]));
        paste(screen, TOKEN);
        screen.press("enter");
        screen.errands();
        screen.finish(1);
    }));
}

#[test]
fn tui_74_after_a_failure_another_token_can_be_pasted() {
    let fail = |screen: &mut Screen| {
        ready(screen, page(&["acme/web"]));
        paste(screen, TOKEN);
        screen.press("enter");
        screen.errands();
        screen.refuse(1, bad());
    };
    assert_snapshot!(both(fail));
    let mut screen = Screen::new(80, 24);
    fail(&mut screen);
    paste(&mut screen, TOKEN);
    screen.press("enter");
    sent(&mut screen);
    // It takes the place of what failed.
    assert!(!screen.text().contains("does not accept"));
    screen.refuse(2, bad());
    // First the failure goes, and then the page.
    screen.press("esc");
    assert!(!screen.text().contains("does not accept"));
    assert!(screen.text().contains("  Token\n"));
    screen.press("esc");
    assert!(screen.text().contains("1 runner"));
}

/// It goes on, and the dashboard says what became of it.
#[test]
fn tui_74_tui_52_it_is_saved_although_the_page_was_left() {
    let mut screen = Screen::new(80, 24);
    ready(&mut screen, page(&["acme/web"]));
    paste(&mut screen, TOKEN);
    screen.press("enter");
    sent(&mut screen);
    screen.press("esc");
    screen.refuse(1, bad());
    assert!(screen.text().contains("1 runner"));
    assert!(screen.text().contains("does not accept"));
}

#[test]
fn tui_72_an_organisation_s_runner_takes_the_names_of_repositories() {
    assert_snapshot!(both(|screen| {
        screen.connect(vec![of_organisation("big")]);
        ask(screen);
        screen.type_in("app, acme/web");
    }));
    let mut screen = Screen::new(80, 24);
    screen.connect(vec![of_organisation("big")]);
    ask(&mut screen);
    for wrong in ["", "other/app", "a/b/c"] {
        screen.type_in(wrong);
        screen.press("enter");
        assert!(screen.text().contains("Type the names"), "{wrong}");
        screen.press("ctrl-u");
    }
    screen.type_in("app, acme/web");
    screen.press("enter");
    let repositories = ["acme/app", "acme/web"];
    let wish = Wish::TokenPage {
        repositories: repositories.map(str::to_owned).to_vec(),
        org: true,
    };
    assert_eq!(screen.app.wishes()[2], Some(wish));
    screen.answer(Answer::TokenPage(page(&repositories)));
    let command = "`fartlek fallback token acme/app acme/web --org`";
    assert!(screen.text().contains(command));
    assert!(!screen.text().contains("Repository access"));
    paste(&mut screen, TOKEN);
    screen.press("enter");
    assert!(sent(&mut screen).1);
}

#[test]
fn tui_72_several_runners_share_a_token_if_they_have_one_owner() {
    let other = || {
        let mut runner = named("other");
        let identity = runner.identity.as_mut().expect("an identity");
        identity.target = Some(Target {
            kind: Some(Kind::Repository("somebody/other".to_owned())),
            ..Default::default()
        });
        runner
    };
    let select = |runners: Vec<Runner>| {
        let mut screen = Screen::new(80, 24);
        screen.connect(runners);
        screen.press("space space");
        ask(&mut screen);
        screen
    };
    let screen = select(vec![named("api"), named("web")]);
    let wish = Wish::TokenPage {
        repositories: vec!["acme/api".to_owned(), "acme/web".to_owned()],
        org: false,
    };
    assert_eq!(screen.app.wishes()[2], Some(wish));
    for more in [other(), of_organisation("big")] {
        let mut screen = select(vec![named("api"), more]);
        assert!(screen.text().contains("Select fewer"));
        assert_eq!(screen.app.wishes()[2], None);
        screen.press("enter");
        assert_eq!(screen.errands(), []);
    }
}

#[test]
fn tui_73_what_github_would_refuse_is_said_first() {
    let mut screen = Screen::new(80, 24);
    screen.connect(vec![named("web")]);
    ask(&mut screen);
    screen.answer(Answer::Trouble(bad()));
    assert!(screen.text().contains("Could not save"));
    paste(&mut screen, TOKEN);
    screen.press("enter");
    assert_eq!(screen.errands(), []);
}

#[test]
fn tui_81_tui_73_the_arrows_move_a_page_that_does_not_fit() {
    let mut screen = Screen::new(60, 15);
    ready(&mut screen, page(&["acme/web"]));
    let before = screen.frame();
    assert!(before.contains("Token  "));
    screen.press(&"down ".repeat(30));
    assert!(screen.text().contains("`fartlek fallback token acme/web`"));
    screen.press(&"up ".repeat(30));
    assert_eq!(screen.frame(), before);
}
