use super::*;

/// The example of the spec.
fn example() -> &'static str {
    let spec = include_str!("../../../../../../specs/config/spec.md");
    let (_, rest) = spec.split_once("```toml\n").expect("an example");
    rest.split_once("```").expect("its end").0
}

/// A file with an account and one runner, which has these lines too.
fn with(lines: &str) -> String {
    format!(
        "version = 1\n[accounts.ci]\nkind = \"managed\"\n[[runners]]\nname = \"web\"\nrepo = \
         \"acme/web\"\n{lines}\n"
    )
}

/// What is wrong, each with the text that it is about.
fn wrong(text: &str) -> Vec<(String, String)> {
    let refused = File::read(text).expect_err("something is wrong");
    assert_eq!(refused.shown.len(), text.len(), "nothing has moved");
    for problem in &refused.problems {
        assert!(!problem.why.ends_with('.'), "{problem:?}");
        assert!(problem.expected.ends_with('.'), "{problem:?}");
    }
    let shown = refused.shown;
    let problems = refused.problems.into_iter();
    problems
        .map(|problem| (shown[problem.at].to_owned(), problem.why))
        .collect()
}

/// There is one problem, about this text, and it says this.
fn assert_wrong(text: &str, about: &str, says: &str) {
    let found = wrong(text);
    let [(at, why)] = &found[..] else {
        panic!("one problem was expected: {found:?}\n{text}");
    };
    assert_eq!(at, about, "{text}");
    assert!(why.contains(says), "{why:?} does not say {says:?}");
}

fn names(file: &File) -> Vec<&str> {
    let runners = file.runners.iter();
    runners
        .map(|runner| runner.identity.name().as_str())
        .collect()
}

#[test]
fn cfg_1_cfg_2_cfg_3_the_example_in_the_spec_is_read() {
    let file = File::read(example()).unwrap();
    let root = file.storage_root.as_ref().unwrap();
    assert_eq!(root.path().to_str(), Some("/Volumes/Data/fartlek"));
    let Some(Metrics::At(listen)) = file.metrics else {
        panic!("metrics are on: {file:?}");
    };
    assert_eq!(listen, USUAL);
    let accounts: Vec<_> = file
        .accounts
        .iter()
        .map(|a| (a.name.as_str(), &a.user))
        .collect();
    let runner = User::Existing(UserName::parse("runner").unwrap());
    assert_eq!(accounts, [("ci", &User::Managed), ("desktop", &runner)]);
    assert!(file.accounts[0].path.is_none());
    let path = file.accounts[1].path.as_ref().unwrap();
    assert!(path.as_str().starts_with("/opt/homebrew/bin:"));

    // The two of a `count` are alike in everything but their names.
    assert_eq!(names(&file), ["ios-app-1", "ios-app-2", "shared"]);
    let [one, two, shared] = &file.runners[..] else {
        panic!("three runners");
    };
    assert_eq!(one.settings, two.settings);
    for ios in [one, two] {
        assert_eq!(ios.identity.pool().unwrap().as_str(), "ios-app");
        assert_eq!(ios.identity.target().to_string(), "acme/ios-app");
        assert_eq!(ios.settings.labels.first().unwrap().as_str(), "xcode");
        assert_eq!(ios.settings.run, Run::Running);
    }
    assert_eq!(shared.identity.pool(), None);
    assert!(matches!(shared.identity.target(), Target::Organisation(_)));
    assert_eq!(shared.identity.group().unwrap().as_str(), "Default");
    assert_eq!(shared.settings.run, Run::Stopped);
    let env: Vec<_> = shared.settings.env.iter().collect();
    assert_eq!(env[0].0.as_str(), "FASTLANE_SKIP_UPDATE_CHECK");
    assert_eq!(env[0].1, "1");
}

#[test]
fn cfg_1_the_version_is_required_and_a_newer_one_is_not_judged() {
    assert!(File::read("version = 1").unwrap().runners.is_empty());
    assert_wrong("", "", "does not say which version");
    for version in ["0", "-1", "\"1\"", "1.0"] {
        assert_wrong(&format!("version = {version}"), version, "no version");
    }
    // Whatever else is in it may be right there.
    let newer = "version = 2\nsomething = \"new\"\n";
    assert_wrong(newer, "2", "newer than Fartlek");
    let refused = File::read(newer).unwrap_err();
    let expected = &refused.problems[0].expected;
    let this = concat!("Fartlek ", env!("CARGO_PKG_VERSION"), " reads version 1.");
    assert!(expected.starts_with(this), "{expected}");
    assert!(
        expected.contains("To read version 2, upgrade"),
        "{expected}"
    );
}

#[test]
fn cfg_2_a_runner_has_exactly_one_target() {
    assert_wrong(&with("org = \"acme\""), "org", "both a `repo` and an `org`");
    let neither = with("").replace("repo = \"acme/web\"\n", "");
    assert_wrong(&neither, "[[runners]]", "neither a `repo` nor an `org`");
    let org = with("").replace("repo = \"acme/web\"", "org = \"acme/web\"");
    assert_wrong(&org, "\"acme/web\"", "does not name an organisation");
    let repo = with("").replace("acme/web", "acme");
    assert_wrong(&repo, "\"acme\"", "does not name a repository");
}

#[test]
fn cfg_3_a_count_stands_for_that_many_runners() {
    let file = |lines: &str| File::read(&with(lines)).unwrap();
    assert_eq!(names(&file("")), ["web"]);
    assert_eq!(names(&file("count = 1")), ["web"]);
    assert_eq!(names(&file("count = 3")), ["web-1", "web-2", "web-3"]);
    assert_wrong(&with("count = 0"), "0", "a count of 0 stands for no runner");
    for count in ["-1", "65536", "\"2\"", "1.5"] {
        assert_wrong(
            &with(&format!("count = {count}")),
            count,
            "cannot be a `count`",
        );
    }
}

#[test]
fn cfg_3_run_1_no_name_is_there_twice() {
    let two = |first: &str, second: &str| {
        let second = format!("{first}\n[[runners]]\nrepo = \"acme/api\"\n{second}");
        with(&second)
    };
    let text = two("", "name = \"web\"");
    assert_wrong(&text, "\"web\"", "called `web` already");
    let text = two("count = 3", "name = \"web-2\"");
    assert_wrong(&text, "\"web-2\"", "called `web-2` already");
    // A name never stands for a runner and for a pool.
    for (first, second) in [("count = 2", ""), ("", "count = 2")] {
        let text = two(first, &format!("name = \"web\"\n{second}"));
        assert_wrong(
            &text,
            "\"web\"",
            "`web` is the name of a runner and of several",
        );
    }
    // This is only a name with a number in it.
    let text = two("count = 2", "name = \"web-3\"");
    assert_eq!(
        names(&File::read(&text).unwrap()),
        ["web-1", "web-2", "web-3"]
    );
}

#[test]
fn cfg_4_the_account_can_be_left_out_if_there_is_only_one() {
    let file = File::read(&with("")).unwrap();
    assert_eq!(file.runners[0].identity.account().as_str(), "ci");
    let two = with("[accounts.other]\nkind = \"managed\"");
    assert_wrong(&two, "[[runners]]", "does not say which account");
    let none = with("").replace("[accounts.ci]\nkind = \"managed\"\n", "");
    assert_wrong(&none, "[[runners]]", "does not say which account");
    // An account that only the machine has can be named.
    let file = File::read(&with("account = \"old\"")).unwrap();
    assert_eq!(file.runners[0].identity.account().as_str(), "old");
}

#[test]
fn cfg_5_every_key_that_is_not_known_is_an_error() {
    for (text, key, place) in [
        ("version = 1\nrunner = []".to_owned(), "runner", "the file"),
        (
            "version = 1\nstorage = { root = \"/a\", size = 1 }".to_owned(),
            "size",
            "`[storage]`",
        ),
        (
            with("[accounts.b]\nkind = \"managed\"\nhome = \"/b\"")
                + "\n[[runners]]\nname=\"x\"\norg=\"x\"\naccount=\"b\"",
            "home",
            "an account",
        ),
        (with("lables = [\"xcode\"]"), "lables", "a runner"),
        (with("replace = true"), "replace", "a runner"),
    ] {
        let found = wrong(&text);
        let found = found.iter().find(|(at, _)| at == key).expect("the key");
        assert_eq!(found.1, format!("Fartlek does not know `{key}` in {place}"));
    }
}

/// Everything that a value can be wrong in, with the text that is wrong.
#[test]
fn cfg_6_a_value_that_cannot_be_is_pointed_at() {
    for (lines, about, says) in [
        (
            "labels = \"xcode\"",
            "\"xcode\"",
            "`labels` is text, and not a list",
        ),
        ("labels = [\"a\", 2]", "2", "this label is a number"),
        ("labels = [\"a\", \"b c\"]", "\"b c\"", "cannot be a label"),
        (
            "labels = [\"Fartlek-x\"]",
            "\"Fartlek-x\"",
            "start with `fartlek-`",
        ),
        (
            "group = \"Default\"",
            "\"Default\"",
            "only organisations have runner groups",
        ),
        (
            "group = \" \"",
            "\" \"",
            "cannot be the name of a runner group",
        ),
        (
            "run = \"paused\"",
            "\"paused\"",
            "nothing that a runner can be told",
        ),
        (
            "gui = \"yes\"",
            "\"yes\"",
            "`gui` is text, and not `true` or `false`",
        ),
        (
            "run = true",
            "true",
            "`run` is `true` or `false`, and not text",
        ),
        ("account = \"CI\"", "\"CI\"", "cannot be an account's name"),
        ("env = 1", "env", "`env` is a number, and not a table"),
        (
            "env.GITHUB_X = \"hunter2\"",
            "GITHUB_X",
            "belong to GitHub's runner",
        ),
        ("env.A = 5", "A", "the value of this variable is a number"),
        ("env.A = \"hunter2\\u0000\"", "A", "zero byte"),
    ] {
        assert_wrong(&with(lines), about, says);
    }
    let long = with("count = 10").replace(
        "\"web\"",
        &format!("{:?}", "w".repeat(39) + &"-".repeat(22)),
    );
    assert!(wrong(&long)[0].1.contains("which is too long"), "{long}");
    for (text, about, says) in [
        ("storage = 1", "storage", "`[storage]` is a number"),
        (
            "storage = {}",
            "storage",
            "does not say where the storage root is",
        ),
        ("storage.root = \"data\"", "\"data\"", "is not a whole path"),
        ("metrics = true", "metrics", "`[metrics]` is"),
        ("metrics = {}", "metrics", "where metrics are served"),
        ("metrics.listen = 10062", "10062", "a number, and not text"),
        (
            "metrics.listen = \"localhost:10062\"",
            "\"localhost:10062\"",
            "is not an IP address and a port",
        ),
        (
            "metrics.listen = \"0.0.0.0:0\"",
            "\"0.0.0.0:0\"",
            "0 is not a port",
        ),
        ("accounts = []", "accounts", "`[accounts]` is a list"),
        ("accounts.ci = 1", "ci", "an account is a number"),
        (
            "accounts.CI = { kind = \"managed\" }",
            "CI",
            "cannot be an account's name",
        ),
        ("accounts.ci = {}", "ci", "does not say of which kind"),
        (
            "accounts.ci.kind = \"own\"",
            "\"own\"",
            "is no kind of account",
        ),
        (
            "accounts.ci.kind = \"existing\"",
            "ci",
            "does not say which user",
        ),
        (
            "accounts.ci = { kind = \"managed\", user = \"me\" }",
            "\"me\"",
            "a user that Fartlek names",
        ),
        (
            "accounts.ci = { kind = \"existing\", user = \"5\" }",
            "\"5\"",
            "cannot be the name of a user",
        ),
        (
            "accounts.ci = { kind = \"managed\", path = \"bin\" }",
            "\"bin\"",
            "does not start with `/`",
        ),
        (
            "[runners]\nname = \"web\"",
            "runners",
            "is not a list of runners",
        ),
        ("runners = [1]", "1", "a runner is a number"),
    ] {
        assert_wrong(&format!("version = 1\n{text}"), about, says);
    }
}

#[test]
fn cfg_6_acc_5_one_user_is_one_account() {
    let text = "version = 1\n[accounts]\na = { kind = \"existing\", user = \"me\" }\nb = { kind = \
                \"existing\", user = \"me\" }\n";
    assert_wrong(
        text,
        "\"me\"",
        "the account `a` already stands for the user `me`",
    );
}

#[test]
fn cfg_6_all_that_is_wrong_is_found_at_once_in_the_order_of_the_file() {
    let text =
        "version = 1\nstorage = 3\n[[runners]]\nnaem = \"web\"\nrepo = \"acme\"\ncount = 0\n";
    let found = wrong(text);
    let at: Vec<_> = found.iter().map(|(at, _)| at.as_str()).collect();
    // What is missing is where the runner starts.
    assert_eq!(
        at,
        ["storage", "[[runners]]", "[[runners]]", "naem", "\"acme\""]
    );
}

#[test]
fn cfg_6_what_is_not_toml_is_found_together_with_the_rest() {
    let text = with("labels = [xcode]\ncuont = 2\nrun = \nenv.A = hunter2\nenv.B = \"hunter3");
    let found = wrong(&text);
    let toml = found
        .iter()
        .filter(|(_, why)| why.starts_with("this is not TOML: "));
    assert_eq!(toml.count(), 4, "{found:?}");
    assert!(found.contains(&(
        "cuont".to_owned(),
        "Fartlek does not know `cuont` in a runner".to_owned()
    )));
    assert_eq!(found.len(), 5, "nothing is said twice: {found:?}");
    // A line that cannot be read may be the one that is missing.
    let found = wrong("versoin = 1\nversion 1\n");
    assert_eq!(found.len(), 2, "{found:?}");
}

/// Neither where something is wrong with the variable, nor where it is only near.
#[test]
fn cfg_6_cfg_7_no_problem_shows_a_variable_s_value_or_a_token() {
    for lines in [
        "env = { A = \"hunter2\", GITHUB_A = \"hunter2\" }",
        "env = \"hunter2\"",
        "[runners.env]\nA = hunter2",
        "[runners.env]\nA = \"hunter2",
        "[runners.env]\nA = \"\\q hunter2\"",
        "[runners.env]\nA hunter2",
        "[runners.env]\nA = \"1\"\nA = \"hunter2\"",
        "env.A = hunter2 hunter2",
        "env.A = { b = \"hunter2\" }",
        "token = \"ghp_hunter2\"",
        "account = \"ghp_hunter2!\"",
        "labels = [\"ghp_hunter2 x\"]",
        "ghp_hunter2 = 1",
        "ghp_hunter2",
    ] {
        let refused = File::read(&with(lines)).expect_err(lines);
        let shown = format!("{refused:?}");
        assert!(!shown.contains("hunter2"), "{lines}: {shown}");
    }
}

#[test]
fn cfg_7_there_is_no_key_for_a_token() {
    for key in ["token", "github_token", "Password", "client-secret"] {
        for text in [
            format!("version = 1\n{key} = \"x\""),
            with(&format!("{key} = \"x\"")),
        ] {
            let refused = File::read(&text).unwrap_err();
            let [problem] = &refused.problems[..] else {
                panic!("one problem: {refused:?}");
            };
            assert!(
                problem
                    .expected
                    .starts_with("No token goes into this file.")
            );
        }
    }
}

#[test]
fn cfg_6_no_text_makes_it_fail_otherwise() {
    let text = example();
    for end in (0..text.len()).filter(|end| text.is_char_boundary(*end)) {
        let _ = File::read(&text[..end]);
        let _ = File::read(&text[end..]);
        let _ = File::read(&format!("{}\u{1b}é]{}", &text[..end], &text[end..]));
    }
}

#[test]
fn lnx_1_lnx_2_lnx_3_a_linux_runner_says_what_its_machines_get_and_no_account() {
    let linux = |lines: &str| {
        format!(
            "version = 1\n[[runners]]\nname = \"scan\"\norg = \"acme\"\nlinux = true\n{lines}\n"
        )
    };
    let file = File::read(&linux("cpus = 2\nmemory = \"4GB\"\ncount = 2")).unwrap();
    assert_eq!(names(&file), ["scan-1", "scan-2"]);
    let first = &file.runners[0];
    assert!(first.identity.linux());
    assert_eq!(first.identity.account().as_str(), "linux-scan-1");
    assert_eq!(first.settings.machine.memory, Some(4 << 30));
    assert!(File::read(&linux("gui = false")).is_ok());

    for (lines, about, says) in [
        ("account = \"ci\"", "account", "an account of its own"),
        ("gui = true", "gui", "no desktop"),
        ("cpus = 0", "0", "cannot work without"),
        ("cpus = \"2\"", "\"2\"", "no number of processor cores"),
        ("memory = 4", "4", "not text"),
        ("memory = \"1GB\"", "\"1GB\"", "too little"),
        ("disk = \"big\"", "\"big\"", "not a size"),
        ("time-limit = \"soon\"", "\"soon\"", "not a length of time"),
        ("time-limit = \"9d\"", "\"9d\"", "cannot be given"),
    ] {
        assert_wrong(&linux(lines), about, says);
    }
    assert_wrong(
        &with("cpus = 2"),
        "cpus",
        "for the machines of a Linux runner",
    );
    assert_wrong(&with("linux = 1"), "1", "not `true` or `false`");
}

#[test]
fn lnx_60_a_linux_runner_in_the_file_is_for_arm64_or_says_what_else() {
    let read = |lines: &str| {
        let text = format!("version = 1\n[[runners]]\nname = \"scan\"\norg = \"acme\"\n{lines}\n");
        (
            File::read(&text).map(|file| file.runners[0].identity.arch()),
            text,
        )
    };
    for (lines, arch) in [
        ("linux = true", Arch::Arm64),
        ("linux = true\narch = \"arm64\"", Arch::Arm64),
        ("linux = true\narch = \"x64\"", Arch::X64),
    ] {
        assert_eq!(read(lines).0.unwrap(), Some(arch), "{lines}");
    }
    let (_, text) = read("linux = true\narch = \"intel\"");
    assert_wrong(
        &text,
        "\"intel\"",
        "not something that a Linux runner can be for",
    );
    assert_wrong(&with("arch = \"x64\""), "arch", "for a Linux runner");
}
