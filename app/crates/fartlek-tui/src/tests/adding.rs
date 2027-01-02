use fartlek_api::accounts::v1::{Account, AccountKind, AccountState, UserState};
use fartlek_api::daemon::v1::watch_response::Event as Said;
use fartlek_api::daemon::v1::{Error, GetInfoResponse, Operation, OperationState, Step, StepState};
use fartlek_api::runners::v1::{Runner, RunnerState};
use fartlek_api::storage::v1::Storage;
use fartlek_core::runner::{Arch, Machine};
use insta::assert_snapshot;

use std::time::Duration;

use crate::testing::{Screen, being, both, in_state, named, start, storage, succeeded};
use crate::wishes::{Answer, Wish};
use crate::{Checked, Deed, Message, NewRunner, SignIn, Targets, Trouble};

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
        no_linux: None,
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
        "no GitHub token was found",
    ]
    .into_iter()
    .enumerate()
    {
        let mut screen = Screen::new(80, 24);
        screen.connect(vec![]);
        match step {
            0 => screen.hear(Said::Storage(gone.clone())),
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

/// The form for `acme/api`, of which GitHub has these runners.
fn form(screen: &mut Screen, taken: &[&str]) {
    open(screen);
    screen.answer(targets());
    screen.press("down down enter");
    screen.answer(Answer::Checked(Checked {
        target: "acme/api".to_owned(),
        taken: taken.iter().map(|name| (*name).to_owned()).collect(),
        no_linux: None,
    }));
    // From what it runs on to its name.
    screen.press("down");
}

fn filled(taken: &[&str]) -> Screen {
    let mut screen = Screen::new(80, 24);
    form(&mut screen, taken);
    screen
}

/// What stands on a line of the form.
fn value(screen: &Screen, label: &str) -> String {
    let text = screen.text();
    let mut lines = text.lines().map(str::trim_start);
    let line = lines.find_map(|line| line.strip_prefix(label));
    line.expect("a line of the form").trim().to_owned()
}

fn add(name: &str, pool: Option<&str>, account: &str, labels: &[&str]) -> (String, Deed) {
    let new = NewRunner {
        target: "acme/api".to_owned(),
        pool: pool.map(str::to_owned),
        account: account.to_owned(),
        gui: false,
        linux: None,
        arch: Arch::Arm64,
        labels: labels.iter().map(|label| (*label).to_owned()).collect(),
    };
    (name.to_owned(), Deed::Add(new))
}

/// Adding a runner, at its second step.
fn adding(id: u64, failed: bool) -> Said {
    let step = |name: &str, title: &str, state: StepState| Step {
        name: name.to_owned(),
        title: title.to_owned(),
        state: state.into(),
        ..Default::default()
    };
    let (second, state) = match failed {
        false => (StepState::Running, OperationState::Running),
        true => (StepState::Failed, OperationState::Failed),
    };
    Said::Operation(Operation {
        id,
        state: state.into(),
        steps: vec![
            step("unpack", "Unpack the runner", StepState::Done),
            step("register", "Register it with GitHub", second),
            step("creds", "Check its registration", StepState::Pending),
            step("service", "Start its service", StepState::Pending),
        ],
        failed_step: if failed { "register" } else { "" }.to_owned(),
        error: failed.then(|| Error {
            what: "add the runner api".to_owned(),
            why: "GitHub did not register it".to_owned(),
            next: "Run `fartlek repair api`.".to_owned(),
            ..Default::default()
        }),
        finished_at: failed.then(|| start().into()),
        ..Default::default()
    })
}

#[test]
fn tui_41_the_form_is_filled_in_already() {
    assert_snapshot!(both(|screen| form(screen, &[])));
    let mut screen = filled(&[]);
    screen.press("enter enter enter enter enter");
    assert_eq!(screen.errands(), [add("api", None, "ci", &[])]);
}

#[test]
fn tui_41_cli_50_the_name_is_one_that_is_free() {
    // On GitHub, and on this machine.
    assert_eq!(value(&filled(&["api", "api-2"]), "Name"), "api-3");
    let mut screen = filled(&[]);
    screen.hear(Said::Runner(named("api")));
    assert_eq!(value(&screen, "Name"), "api-2");
    // One that the person wrote stays, and an empty one is found again.
    screen.press("backspace x");
    screen.hear(Said::DeletedRunner("api".to_owned()));
    assert_eq!(value(&screen, "Name"), "api-x");
    screen.press("ctrl-u");
    assert_eq!(value(&screen, "Name"), "");
    screen.press("tab");
    assert_eq!(value(&screen, "Name"), "api");
}

#[test]
fn tui_41_several_runners_make_a_pool() {
    let mut screen = filled(&[]);
    screen.press("tab tab tab");
    screen.type_in("big, gpu");
    screen.press("tab right right");
    assert_snapshot!(screen.frame());
    screen.press("enter");
    let labels = &["big", "gpu"][..];
    let pool = Some("api");
    let expected = [1, 2, 3].map(|number| add(&format!("api-{number}"), pool, "ci", labels));
    assert_eq!(screen.errands(), expected);
}

/// So that no token waits for its turn.
#[test]
fn gh_23_run_92_tui_41_no_more_are_added_at_once_than_the_daemon_works_on() {
    let mut screen = filled(&[]);
    screen.press("tab tab tab tab backspace");
    screen.type_in("6");
    assert!(screen.text().contains("Keep Fartlek open"));
    screen.press("enter");
    let names = |screen: &mut Screen| {
        let errands = screen.errands().into_iter();
        errands.map(|(name, _)| name).collect::<Vec<_>>()
    };
    assert_eq!(names(&mut screen), ["api-1", "api-2", "api-3", "api-4"]);
    assert!(screen.text().contains("· api-5 has not begun yet"));
    screen.begin(1, 11);
    screen.begin(2, 12);
    screen.hear(adding(11, false));
    assert_eq!(names(&mut screen), [""; 0]);
    screen.hear(succeeded(11));
    assert_eq!(names(&mut screen), ["api-5"]);
    // One that failed makes room too.
    screen.hear(adding(12, true));
    assert_eq!(names(&mut screen), ["api-6"]);
}

#[test]
fn tui_41_the_account_is_the_one_that_fits_the_target() {
    let of = |name: &str, target: &str, account: &str| -> Runner {
        being(named(target), |identity| {
            identity.name = name.to_owned();
            identity.account = account.to_owned();
        })
    };
    let choose = |runners: Vec<Runner>| {
        let mut screen = Screen::new(80, 24);
        screen.connect(runners);
        for name in ["ci", "desktop", "other"] {
            screen.hear(account(name));
        }
        screen.press("a");
        screen.answer(targets());
        screen.answer_check("acme/api");
        value(&screen, "Account")
    };
    assert_eq!(choose(vec![]), "ci");
    assert_eq!(choose(vec![of("one", "web", "ci")]), "desktop");
    let runners = vec![of("one", "web", "ci"), of("two", "api", "other")];
    assert_eq!(choose(runners), "other");
}

#[test]
fn tui_41_acc_44_an_account_that_is_shared_is_warned_of() {
    let mut screen = filled(&[]);
    // `web` is another target's, and runs as `ci`.
    assert!(
        screen
            .text()
            .contains("▲ The account `ci` already has a runner")
    );
    screen.hear(account("other"));
    assert!(!screen.text().contains("▲"));
    assert_eq!(value(&screen, "Account"), "other");
}

/// The account that it says to make is one that can have a desktop, once that was chosen.
#[test]
fn tui_41_acc_47_the_warning_of_a_shared_account_goes_by_the_desktop() {
    let mut screen = Screen::new(120, 60);
    form(&mut screen, &[]);
    assert!(!screen.text().contains("account adopt"));
    screen.press("tab tab right");
    assert!(screen.text().contains("account adopt"));
}

#[test]
fn tui_44_gui_1_a_desktop_is_there_to_choose() {
    assert_snapshot!(both(|screen| {
        form(screen, &[]);
        screen.hear(account("other"));
        screen.press("tab tab right");
    }));
    let mut screen = filled(&[]);
    assert_eq!(value(&screen, "Desktop"), "no");
    assert!(!screen.text().contains("--gui"));
    screen.press("tab tab");
    assert!(value(&screen, "Desktop").starts_with("no  ← → yes"));
    for (key, expected) in [("right", "yes"), ("right", "no"), ("left", "yes")] {
        screen.press(key);
        assert!(value(&screen, "Desktop").starts_with(expected));
    }
    // Letters mean nothing there.
    screen.type_in("no");
    screen.report(crossterm::event::Event::Paste("no".to_owned()));
    assert!(value(&screen, "Desktop").starts_with("yes"));
    assert!(screen.text().contains("--name api --account ci --gui`"));
    assert!(
        screen
            .text()
            .contains("only while the user `ci` is signed in")
    );
    screen.press("tab tab right enter");
    let expected = ["api-1", "api-2"].map(|name| {
        let (name, deed) = add(name, Some("api"), "ci", &[]);
        let Deed::Add(new) = deed else { unreachable!() };
        (name, Deed::Add(NewRunner { gui: true, ..new }))
    });
    assert_eq!(screen.errands(), expected);
}

#[test]
fn tui_44_gui_3_a_managed_account_has_no_desktop_and_the_form_says_so() {
    let mut screen = Screen::new(80, 24);
    screen.connect(vec![]);
    let Said::Account(own) = account("own") else {
        unreachable!()
    };
    screen.hear(Said::Account(Account {
        kind: AccountKind::Managed.into(),
        ..own
    }));
    screen.press("a");
    screen.answer(targets());
    screen.answer_check("acme/api");
    screen.press("tab tab right");
    // At once, and it cannot be added like that.
    assert_snapshot!(screen.frame());
    screen.press("tab tab enter");
    assert!(screen.text().contains("can never sign in"));
    assert_eq!(screen.errands(), []);
    screen.press("up up right down down enter");
    assert_eq!(screen.errands(), [add("api", None, "own", &[])]);
}

#[test]
fn tui_44_gui_6_a_second_runner_on_one_desktop_is_warned_of() {
    let with = |gui: bool| {
        let mut screen = Screen::new(80, 30);
        screen.connect(vec![being(named("api"), |identity| {
            (identity.account, identity.gui) = ("ci".to_owned(), gui);
        })]);
        screen.hear(account("ci"));
        screen.press("a");
        screen.answer(targets());
        screen.answer_check("acme/api");
        screen
    };
    let mut screen = with(true);
    assert!(!screen.text().contains("share the desktop"));
    screen.press("tab tab right");
    assert_snapshot!(screen.frame());
    // One without a desktop shares nothing, but those that are added together do.
    let mut screen = with(false);
    screen.press("tab tab right");
    assert!(!screen.text().contains("share the desktop"));
    screen.press("tab tab right");
    assert!(screen.text().contains("2 runners share the desktop"));
}

#[test]
fn tui_44_what_there_is_no_room_for_is_said_to_be_there() {
    let more = "There is more to read in a larger window.";
    let mut screen = filled(&[]);
    screen.press("tab tab right tab tab right");
    assert!(screen.text().contains(more), "{}", screen.text());
    screen.resize(80, 40);
    assert!(!screen.text().contains(more), "{}", screen.text());
    assert!(screen.text().contains("2 runners share the desktop"));
    assert!(screen.text().contains("already has a runner"));
}

/// The form on a Mac with 12 cores and 24 GB, at its first line.
fn on_a_mac(screen: &mut Screen, accounts: &[&str], no_linux: Option<Trouble>) {
    on_a_mac_with(true, screen, accounts, no_linux);
}

fn on_a_mac_with(
    has_translator: bool,
    screen: &mut Screen,
    accounts: &[&str],
    no_linux: Option<Trouble>,
) {
    let mac = GetInfoResponse {
        processor_cores: 12,
        memory: 24 << 30,
        has_translator,
        ..Default::default()
    };
    screen.connect_to(mac, vec![]);
    for name in accounts {
        screen.hear(account(name));
    }
    screen.press("a");
    screen.answer(targets());
    screen.press("down down enter");
    screen.answer(Answer::Checked(Checked {
        target: "acme/api".to_owned(),
        taken: vec![],
        no_linux,
    }));
}

fn linux(name: &str, pool: Option<&str>, machine: Machine, labels: &[&str]) -> (String, Deed) {
    let (name, deed) = add(name, pool, "", labels);
    let Deed::Add(new) = deed else { unreachable!() };
    let linux = Some(machine);
    (name, Deed::Add(NewRunner { linux, ..new }))
}

#[test]
fn tui_45_lnx_1_a_linux_runner_is_there_to_choose() {
    assert_snapshot!(both(|screen| on_a_mac(screen, &["ci"], None)));
    assert_snapshot!(both(|screen| {
        on_a_mac(screen, &["ci"], None);
        screen.press("right");
    }));
    let mut screen = Screen::new(80, 24);
    on_a_mac(&mut screen, &["ci"], None);
    screen.press("right enter enter enter enter enter enter enter enter enter");
    let expected = linux("api", None, Machine::default(), &[]);
    assert_eq!(screen.errands(), [expected]);
}

#[test]
fn tui_45_lnx_3_what_its_machines_get_is_typed() {
    let mut screen = Screen::new(80, 24);
    on_a_mac(&mut screen, &["ci"], None);
    screen.press("left tab tab tab 4 tab");
    for (text, next) in [
        ("8GB", "tab"),
        ("100GB", "tab"),
        ("6h", "tab"),
        ("deep", "tab right"),
    ] {
        screen.type_in(text);
        screen.press(next);
    }
    assert_snapshot!(screen.frame());
    let text = screen
        .text()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let command = "--linux --name api --cpus 4 --memory 8GB --disk 100GB --time-limit 6h \
                   --labels deep --count 2`";
    assert!(text.contains(command), "{text}");
    screen.press("enter");
    let machine = Machine {
        cpus: Some(4),
        memory: Some(8 << 30),
        disk: Some(100 << 30),
        time_limit: Some(Duration::from_secs(6 * 3600)),
    };
    let two = ["api-1", "api-2"].map(|name| linux(name, Some("api"), machine, &["deep"]));
    assert_eq!(screen.errands(), two);
}

#[test]
fn tui_45_lnx_60_lnx_66_a_linux_runner_for_x64_is_there_to_choose() {
    let mut screen = Screen::new(80, 30);
    on_a_mac(&mut screen, &["ci"], None);
    screen.press("right tab right");
    assert_snapshot!(screen.frame());
    let text = screen.text();
    assert!(text.contains("--linux --arch x64 --name api"), "{text}");
    screen.press("enter enter enter enter enter enter enter enter");
    let (name, deed) = linux("api", None, Machine::default(), &[]);
    let Deed::Add(new) = deed else {
        panic!("{deed:?}");
    };
    let arch = Arch::X64;
    let expected = (name, Deed::Add(NewRunner { arch, ..new }));
    assert_eq!(screen.errands(), [expected]);
}

#[test]
fn tui_45_lnx_64_without_a_translator_the_form_says_how_to_get_one() {
    let mut screen = Screen::new(80, 30);
    on_a_mac_with(false, &mut screen, &["ci"], None);
    screen.press("right tab right");
    let text = screen.text();
    assert!(text.contains("softwareupdate"), "{text}");
    screen.press("enter enter enter enter enter enter enter enter");
    assert_eq!(screen.errands(), []);
    // The other kind needs none.
    screen.press("up up up up up up up right");
    assert!(!screen.text().contains("softwareupdate"));
}

#[test]
fn tui_45_lnx_4_what_its_machines_cannot_get_is_said_in_the_form() {
    for (at, wrong, why) in [
        ("tab tab tab", "0", "That number of cores cannot be used"),
        ("tab tab tab", "13", "this Mac has 12 processor cores"),
        ("tab tab tab", "x", "a whole number"),
        ("tab tab tab tab", "lots", "That memory cannot be used"),
        ("tab tab tab tab", "13GB", "Give it 12GB or less"),
        ("tab tab tab tab tab", "1", "That disk cannot be used"),
        (
            "tab tab tab tab tab tab",
            "soon",
            "That time limit cannot be used",
        ),
    ] {
        let mut screen = Screen::new(80, 30);
        on_a_mac(&mut screen, &["ci"], None);
        screen.press("right");
        screen.press(at);
        screen.type_in(wrong);
        screen.press("tab tab tab tab tab tab tab enter");
        assert_eq!(screen.errands(), [], "{wrong}");
        let text = screen
            .text()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        assert!(text.contains(why), "{wrong}: {text}");
    }
}

/// As soon as Linux is chosen, and before anything is added.
#[test]
fn tui_45_lnx_7_a_missing_app_is_said_at_once() {
    let missing = Trouble {
        what: String::new(),
        why: "no GitHub App of acme is connected".to_owned(),
        next: "Connect one with `fartlek linux connect acme/api`.".to_owned(),
    };
    let mut screen = Screen::new(80, 24);
    on_a_mac(&mut screen, &["ci"], Some(missing.clone()));
    assert!(!screen.text().contains("no GitHub App"));
    screen.press("right");
    assert_snapshot!(screen.frame());
    screen.press("tab tab tab tab tab tab tab tab enter");
    assert_eq!(screen.errands(), []);
    // The other kind can still be added.
    screen.press("up up up up up up up up left down down down down down enter");
    assert_eq!(screen.errands(), [add("api", None, "ci", &[])]);
    // Without an account there is nothing that it could be, and the Mac is what most people want.
    let mut screen = Screen::new(80, 24);
    on_a_mac(&mut screen, &[], Some(missing));
    assert!(value(&screen, "Runs on").starts_with("this Mac"));
    assert!(screen.text().contains("fartlek account create"));
}

#[test]
fn tui_45_tui_43_linux_runners_need_no_account() {
    let mut screen = Screen::new(80, 24);
    on_a_mac(&mut screen, &[], None);
    assert!(value(&screen, "Runs on").starts_with("a new Linux machine"));
    screen.press("right");
    assert!(screen.text().contains("this machine has no account"));
    screen.press("tab tab tab tab tab enter");
    assert_eq!(screen.errands(), []);
    // It goes on by itself once there is one, and what the person chose stays.
    screen.hear(account("ci"));
    assert_eq!(value(&screen, "Account"), "ci");
    assert!(value(&screen, "Runs on").starts_with("this Mac"));
}

/// Where a person is and what there is to say are never outside the window.
#[test]
fn tui_45_tui_7_every_size_of_the_form_can_be_drawn() {
    let mut screen = Screen::new(80, 24);
    on_a_mac(&mut screen, &["ci"], None);
    screen.press("right");
    for label in [
        "Runs on",
        "Processor",
        "Name",
        "Cores",
        "Memory",
        "Disk",
        "Time limit",
        "Labels",
        "Count",
    ] {
        for (width, height) in [(60, 15), (60, 18), (80, 15), (129, 40)] {
            screen.resize(width, height);
            let text = screen.text();
            assert!(text.contains(label), "{label}: {text}");
            assert!(text.contains("fartlek add acme/api"), "{label}: {text}");
            let hides = |label: &str| !text.contains(&format!("\n  {label} "));
            assert_eq!(text.contains('↑'), hides("Runs on"), "{label}: {text}");
            assert_eq!(text.contains('↓'), hides("Count"), "{label}: {text}");
        }
        screen.press("tab");
    }
}

#[test]
fn tui_81_tui_4_every_key_of_the_form_does_what_it_says() {
    let mut screen = filled(&[]);
    screen.hear(account("other"));
    screen.press("tab");
    assert!(value(&screen, "Account").starts_with("other  ← → 1 more"));
    screen.press("right");
    assert!(value(&screen, "Account").starts_with("ci"));
    screen.press("left");
    assert!(value(&screen, "Account").starts_with("other"));
    // Letters mean nothing there.
    screen.type_in("xyz");
    assert!(value(&screen, "Account").starts_with("other"));
    screen.press("up");
    screen.type_in("x");
    assert_eq!(value(&screen, "Name"), "apix");
    screen.press("down down down");
    screen.report(crossterm::event::Event::Paste("big".to_owned()));
    assert_eq!(value(&screen, "Labels"), "big");
    screen.press("enter right right left");
    assert_eq!(value(&screen, "Count"), "2");
    screen.press("shift-tab x");
    assert_eq!(value(&screen, "Labels"), "bigx");
    screen.click("Name");
    screen.type_in("y");
    assert_eq!(value(&screen, "Name"), "apixy");
    screen.press("esc");
    assert!(screen.text().contains("What should it run jobs for?"));
    assert_eq!(screen.errands(), []);
}

#[test]
fn tui_41_what_cannot_be_used_is_said_in_the_form() {
    let refuse = |fill: &dyn Fn(&mut Screen), why: &str| {
        let mut screen = filled(&["old"]);
        fill(&mut screen);
        screen.press("tab tab tab tab tab enter");
        assert_eq!(screen.errands(), []);
        let text = screen.text().replace('\n', " ");
        let text: Vec<_> = text.split_whitespace().collect();
        assert!(text.join(" ").contains(why), "{}", screen.text());
        screen
    };
    let name = |name: &'static str| {
        move |screen: &mut Screen| {
            screen.press("ctrl-u");
            screen.type_in(name);
        }
    };
    let screen = refuse(&name("A b"), "That name cannot be used");
    assert_snapshot!(screen.frame());
    refuse(
        &name("web"),
        "this machine already has a runner called `web`",
    );
    refuse(
        &name("old"),
        "GitHub already has a runner called `old` for acme/api",
    );
    let labels = |screen: &mut Screen| {
        screen.press("tab tab tab");
        screen.type_in("fartlek-1");
    };
    refuse(&labels, "Those labels cannot be used");
    let mut screen = refuse(
        &|screen: &mut Screen| screen.press("tab tab tab tab ctrl-u 0 tab"),
        "That count cannot be used",
    );
    screen.press("backspace 1");
    assert!(!screen.text().contains("cannot be used"));
    screen.press("enter");
    assert_eq!(screen.errands().len(), 1);
}

#[test]
fn tui_42_progress_is_a_live_checklist() {
    assert_snapshot!(both(|screen| {
        form(screen, &[]);
        screen.press("enter enter enter enter enter");
        screen.begin(1, 7);
        screen.hear(adding(7, false));
    }));
}

#[test]
fn tui_42_several_runners_have_a_checklist_together() {
    let mut screen = filled(&[]);
    screen.press("tab tab tab tab backspace 5 enter");
    for number in 1..=4 {
        screen.begin(number, 10 + number);
    }
    screen.hear(succeeded(11));
    screen.hear(adding(12, false));
    assert_snapshot!(screen.frame());
}

#[test]
fn tui_42_it_returns_to_the_dashboard_with_the_new_runner_selected() {
    // Also when it was narrowed down to others.
    let mut screen = Screen::new(80, 24);
    screen.connect(vec![named("web"), named("zebra")]);
    screen.hear(account("ci"));
    screen.press("/ w enter a");
    screen.answer(targets());
    screen.answer_check("acme/api");
    screen.press("enter enter enter enter enter");
    screen.begin(1, 7);
    screen.hear(Said::Runner(in_state(
        "api",
        RunnerState::Installing,
        Duration::ZERO,
    )));
    screen.hear(adding(7, false));
    assert!(screen.text().contains("Adding api for acme/api"));
    screen.hear(succeeded(7));
    assert!(screen.text().contains("● Added api."));
    assert!(screen.text().contains("3 runners"));
    screen.press("enter");
    assert!(screen.text().contains("Overview"));
    assert!(
        screen
            .text()
            .contains("On GitHub   https://github.com/acme/api")
    );
}

/// Leaving the page leaves the daemon alone (TUI-5).
#[test]
fn tui_42_tui_81_esc_goes_to_the_dashboard_and_adding_goes_on() {
    for key in ["esc", "enter"] {
        let mut screen = filled(&[]);
        screen.press("enter enter enter enter enter");
        screen.begin(1, 7);
        screen.hear(adding(7, false));
        screen.press(key);
        assert!(
            screen
                .text()
                .contains("Adding api: Register it with GitHub")
        );
        screen.hear(succeeded(7));
        assert!(screen.text().contains("● Added api."));
    }
}

#[test]
fn tui_42_tui_52_a_failure_stays_until_it_is_dismissed() {
    let mut screen = filled(&[]);
    screen.press("enter enter enter enter enter");
    screen.begin(1, 7);
    screen.hear(Said::Runner(in_state(
        "api",
        RunnerState::Failed,
        Duration::ZERO,
    )));
    screen.hear(adding(7, true));
    screen.wait(Duration::from_secs(3600));
    assert_snapshot!(screen.frame());
    // Then there is nothing more to see here.
    screen.press("esc");
    assert!(screen.text().contains("2 runners"));
    assert!(!screen.text().contains("Could not"));
}

/// The storage root can go away while it is added. What is said about that is what the daemon says.
#[test]
fn tui_43_what_comes_in_the_way_later_does_not_hide_the_progress() {
    let mut screen = filled(&[]);
    let gone = Storage {
        unavailable_why: "the volume it is on is not there".to_owned(),
        ..storage()
    };
    screen.type_in("x");
    screen.hear(Said::Storage(gone.clone()));
    assert!(screen.text().contains("Could not add a runner"));
    screen.press("enter");
    screen.hear(Said::Storage(storage()));
    // What was filled in is still there.
    assert_eq!(value(&screen, "Name"), "apix");
    screen.press("enter enter enter enter enter");
    screen.begin(1, 7);
    screen.hear(adding(7, false));
    screen.hear(Said::Storage(gone));
    assert!(screen.text().contains("Register it with GitHub"));
}

#[test]
fn tui_7_every_size_of_the_form_and_the_progress_can_be_drawn() {
    let mut screen = filled(&[]);
    for (keys, expected) in [
        ("", "Name"),
        ("tab tab tab tab right enter", "Adding 2 runners"),
    ] {
        screen.press(keys);
        for width in (60..130).step_by(7) {
            for height in 15..30 {
                screen.resize(width, height);
                assert!(screen.text().contains(expected), "{}", screen.text());
            }
        }
    }
}
