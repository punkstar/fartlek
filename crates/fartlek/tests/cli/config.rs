//! `fartlek plan` (CFG-10, CFG-20 to CFG-25) and what is wrong with a file (CFG-6), on a simulated daemon
//! in a process of its own. What a plan is made of is tested in `fartlek-core`.

use std::fs;

use fartlek_api::simulation::v1::GithubFault;
use insta::assert_snapshot;
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::harness::{Shown, SimulatedDaemon, fartlek};
use crate::storage::{mkdir, volume};

const APP: &str = "pretend-person/app";
const REPOSITORY: &str = "GET /repos/{owner}/{repo}";

/// A directory with this `fartlek.toml` in it.
pub fn directory(text: &str) -> TempDir {
    let dir = tempfile::tempdir().expect("a directory");
    fs::write(dir.path().join("fartlek.toml"), text).expect("a file");
    dir
}

/// Runs a command in a directory with this `fartlek.toml`.
pub fn run(daemon: &SimulatedDaemon, text: &str, args: &[&str]) -> Shown {
    daemon.command(args).in_dir(directory(text).path()).run()
}

/// A file with the account that the simulated machine has, and more.
pub fn file(more: &str) -> String {
    let account = "[accounts.ci]\nkind = \"existing\"\nuser = \"ci\"\n";
    format!("version = 1\n{account}{more}")
}

/// A runner for a repository that the pretend person manages.
pub fn runner(name: &str, lines: &str) -> String {
    let target = if lines.contains("org =") {
        ""
    } else {
        "repo = \"pretend-person/app\"\n"
    };
    format!("[[runners]]\nname = \"{name}\"\n{target}{lines}\n")
}

pub fn json(shown: &Shown) -> Value {
    serde_json::from_str(&shown.stdout).unwrap_or_else(|error| panic!("{error}: {shown}"))
}

/// Everything that can be wrong with a file.
#[test]
fn cfg_6_every_mistake_says_where_it_is_and_what_was_expected() {
    let account = "version = 1\n[accounts.ci]\n";
    let managed = "version = 1\naccounts.ci.kind = \"managed\"\n";
    let with = |lines: &str| {
        format!("{managed}[[runners]]\nname = \"web\"\nrepo = \"acme/web\"\n{lines}\n")
    };
    let groups = [
        (
            "file",
            vec![
                String::new(),
                "version = \"1\"\n".to_owned(),
                "version = 2\nnew = 1\n".to_owned(),
                "version = 1\nstorage = 1\nrunner = []\n".to_owned(),
                "version = 1\n[storage]\nsize = 1\n".to_owned(),
                "version = 1\nstorage.root = \"data\"\n".to_owned(),
                "version = 1\n[runners]\nname = \"web\"\n".to_owned(),
                "version = 1\nrunners = [1]\n".to_owned(),
            ],
        ),
        (
            "toml",
            vec![
                "version = \nstorage = [\n".to_owned(),
                with("labels = [xcode]\nname = \"api\"\nrun = \"stopped"),
                "version = 1\n[accounts.ci\nkind = \"managed\"\n\u{1b}[31m = 1\n".to_owned(),
            ],
        ),
        (
            "accounts",
            vec![
                "version = 1\naccounts = []\n".to_owned(),
                "version = 1\naccounts.ci = 1\n".to_owned(),
                "version = 1\naccounts.CI.kind = \"managed\"\n".to_owned(),
                format!("{account}path = \"bin\"\nhome = \"/b\"\n"),
                format!("{account}kind = \"own\"\n"),
                format!("{account}kind = \"managed\"\nuser = \"me\"\n"),
                format!("{account}kind = \"existing\"\n"),
                format!("{account}kind = \"existing\"\nuser = \"a b\"\n"),
                format!(
                    "{account}kind = \"existing\"\nuser = \"me\"\n[accounts.other]\nkind = \
                     \"existing\"\nuser = \"me\"\n"
                ),
            ],
        ),
        (
            "runners",
            vec![
                format!("{managed}[[runners]]\nnaem = \"web\"\n"),
                with("org = \"acme\""),
                with("").replace("acme/web", "acme"),
                with("").replace("repo = \"acme/web\"", "org = \"acme/web\""),
                with("").replace("\"web\"", "\"Web\""),
                with("count = 0"),
                with("count = \"2\""),
                with("count = 2").replace("\"web\"", &format!("\"{}\"", "a-".repeat(31))),
                with("[[runners]]\nname = \"web\"\nrepo = \"acme/api\""),
                with("[[runners]]\nname = \"web\"\nrepo = \"acme/api\"\ncount = 2"),
                with("[accounts.other]\nkind = \"managed\""),
                with("account = \"CI\""),
                with("account = \"cii\""),
                with("group = \"Default\""),
                with("group = \"\""),
                with("run = \"paused\""),
                with("run = false"),
                with("labels = \"xcode\""),
                with("labels = [1, \"a b\", \"fartlek-x\"]"),
            ],
        ),
        (
            "secrets",
            vec![
                with("env = \"hunter2\""),
                with("env = { \"A B\" = \"hunter2\", GITHUB_A = \"hunter2\", C = 5 }"),
                with("env.A = \"hunter2\\u0000\""),
                with("[runners.env]\nA = hunter2"),
                with("token = \"ghp_hunter2\""),
                with("ghp_hunter2 = 1"),
            ],
        ),
    ];
    let daemon = SimulatedDaemon::start();
    for (name, files) in groups {
        let mut story = String::new();
        for text in files {
            let shown = run(&daemon, &text, &["plan"]);
            assert_eq!((shown.code, &*shown.stdout), (1, ""), "{text}\n{shown}");
            assert!(!shown.stderr.contains("hunter2"), "{shown}");
            assert!(!shown.stderr.contains('\u{1b}'), "{shown}");
            let text = text.replace('\u{1b}', "␛");
            story += &format!("{text}---\n{}\n========\n", without_version(&shown.stderr));
        }
        assert_snapshot!(format!("mistakes_{name}"), story);
    }
    assert!(!daemon.log().contains("hunter2"));
}

#[test]
fn cfg_6_cli_3_cli_7_mistakes_are_errors_and_have_colour_on_a_terminal() {
    // Whatever is wrong with the file is said without a daemon.
    let dir = directory("version = 1\nrun = 1\n");
    let quiet = fartlek(&["plan", "--quiet"]).in_dir(dir.path()).run();
    assert_eq!(quiet.code, 1);
    assert!(quiet.stderr.contains("fartlek.toml:2:1"), "{quiet}");
    let shown = fartlek(&["plan", "--color", "always"])
        .in_dir(dir.path())
        .run();
    assert!(shown.stderr.contains('\u{1b}'), "{shown}");
}

#[test]
fn cfg_10_the_file_is_the_one_that_was_named_or_the_one_that_is_here() {
    let daemon = SimulatedDaemon::start_with_account();
    let dir = directory(&file(""));
    let other = dir.path().join("other file.toml");
    fs::write(&other, file(&runner("web", ""))).unwrap();
    let plan = |args: &[&str]| {
        daemon
            .command(&[&["plan"], args].concat())
            .in_dir(dir.path())
            .run()
    };
    let mut story = String::new();
    for (args, code) in [
        (&[][..], 0),
        (&["--file", "other file.toml", "--prune"], 0),
        (&["--file", "gone.toml"], 6),
        (&["--file", "."], 1),
    ] {
        let shown = plan(args);
        assert_eq!(shown.code, code, "{shown}");
        story += &format!("{shown}\n");
    }
    assert_snapshot!("which_file", story);
    assert_eq!(json(&plan(&["--json"]))["file"], "./fartlek.toml");
}

/// A machine that differs from the file in every way that there is.
#[tokio::test]
async fn cfg_20_cfg_23_cfg_25_a_plan_shows_every_change_and_makes_none() {
    let daemon = SimulatedDaemon::start_with_account();
    daemon.set_user("me", false, false).await;
    for args in [
        &["account", "adopt", "me", "--user", "me"][..],
        &["account", "create", "old"],
        &[
            "add",
            APP,
            "--name",
            "web",
            "--account",
            "ci",
            "--labels",
            "a",
            "--env",
            "A=hunter2",
            "--stopped",
        ],
        &["add", APP, "--name", "api", "--account", "ci", "--stopped"],
        &["add", APP, "--name", "gone", "--account", "ci", "--stopped"],
    ] {
        let shown = daemon.run(args);
        assert_eq!(shown.code, 0, "{shown}");
    }
    let before = daemon.run(&["status", "--all", "--json"]).stdout;
    let text = [
        "version = 1\n[accounts.ci]\nkind = \"existing\"\nuser = \"ci\"\npath = \"/bin\"\n",
        "[accounts.me]\nkind = \"managed\"\n[accounts.new]\nkind = \"managed\"\n",
        &runner(
            "web",
            "account = \"ci\"\nlabels = [\"b\"]\nenv.B = \"hunter3\"",
        ),
        &runner("api", "account = \"new\""),
        &runner("ios", "account = \"new\"\ncount = 2"),
        &runner("mini", "account = \"me\""),
    ]
    .concat();
    let plan = run(&daemon, &text, &["plan"]);
    let pruned = run(&daemon, &text, &["plan", "--prune"]);
    assert_eq!((plan.code, pruned.code), (0, 0), "{plan}{pruned}");
    assert_snapshot!("plan", format!("{plan}\n{pruned}"));

    let plan = json(&run(&daemon, &text, &["plan", "--json"]));
    assert_eq!(
        plan["changes"][0],
        json!({
            "change": "change", "kind": "account", "name": "ci", "details": ["`PATH` /bin"]
        })
    );
    assert_eq!(plan["changes"].as_array().unwrap().len(), 6);
    assert_eq!(plan["not_possible"][0]["name"], "me");
    assert_eq!(
        plan["left_alone"][0],
        json!({ "kind": "runner", "name": "gone", "why": null })
    );
    assert!(!plan.to_string().contains("hunter"));

    assert_eq!(daemon.run(&["status", "--all", "--json"]).stdout, before);
}

#[tokio::test]
async fn cfg_20_cfg_24_a_machine_that_is_as_the_file_says_needs_nothing_and_no_github() {
    let daemon = SimulatedDaemon::start_with_account();
    let add = ["add", APP, "--name", "web", "--count", "2", "--stopped"];
    assert_eq!(daemon.run(&add).code, 0);
    daemon.break_github(REPOSITORY, GithubFault::Fail).await;
    let text = file(&runner("web", "count = 2\nrun = \"stopped\""));
    let shown = run(&daemon, &text, &["plan"]);
    assert_eq!(
        (shown.code, shown.stdout.lines().count()),
        (0, 1),
        "{shown}"
    );
    assert_snapshot!("nothing_to_change", shown);
    let left = run(&daemon, &file(""), &["plan"]);
    assert_eq!(left.code, 0, "{left}");
    assert_snapshot!("left_alone", left);
    // Neither does a change to what is there already.
    let shown = run(&daemon, &file(&runner("web", "count = 2")), &["plan"]);
    assert!(shown.stdout.contains("2 to change."), "{shown}");
}

#[tokio::test]
async fn cfg_20_gh_11_gh_30_a_target_that_cannot_be_used_is_found_out() {
    let daemon = SimulatedDaemon::start_with_account();
    let text = file(&(runner("web", "") + &runner("gone", "").replace(APP, "pretend-person/gone")));
    let shown = run(&daemon, &text, &["plan"]);
    assert_eq!(shown.code, 0, "{shown}");
    assert_snapshot!("target", shown);
    // However it is written, it is the same one.
    let add = ["add", APP, "--name", "web", "--stopped"];
    assert_eq!(daemon.run(&add).code, 0);
    let text = file(&runner("web", "run = \"stopped\"").replace(APP, "Pretend-Person/APP"));
    let shown = run(&daemon, &text, &["plan"]);
    assert!(shown.stdout.contains("nothing to change"), "{shown}");
}

#[test]
fn cfg_22_sto_14_another_storage_root_is_refused_with_the_reason() {
    let daemon = SimulatedDaemon::start_with_account();
    assert_eq!(daemon.run(&["account", "create", "old"]).code, 0);
    let text = file("[storage]\nroot = \"/Volumes/Data/fartlek\"\n");
    let shown = run(&daemon, &text, &["plan"]);
    assert_eq!(shown.code, 1, "{shown}");
    let dir = daemon.dir().to_string_lossy().into_owned();
    assert_snapshot!("storage", shown.to_string().replace(&dir, "[DIR]"));
}

/// On a machine with nothing in the storage root that it has.
#[tokio::test]
async fn cfg_22_cfg_31_sto_12_another_storage_root_is_planned_if_it_can_be_chosen() {
    let daemon = SimulatedDaemon::start_with_account();
    daemon.set_volume(volume(&daemon)).await;
    let path = mkdir(&daemon, "Data/my runners");
    let text = |root: &str| {
        file(&format!(
            "[storage]\nroot = {root:?}\n{}",
            runner("web", "")
        ))
    };
    let before = daemon.run(&["storage", "status", "--json"]).stdout;
    let mut story = String::new();
    let mut tell = |root: &str, code: i32| {
        let shown = run(&daemon, &text(root), &["plan"]);
        assert_eq!(shown.code, code, "{shown}");
        story += &format!("{shown}\n");
    };
    tell(&path, 0);
    // Nothing is there, so the volume may not be mounted.
    tell(&format!("{path}/gone"), 1);
    // Something else is in it.
    fs::write(daemon.dir().join("Volumes/Data/other"), "").unwrap();
    tell(path.strip_suffix("/my runners").unwrap(), 1);
    let dir = daemon.dir().to_string_lossy().into_owned();
    assert_snapshot!("storage_chosen", story.replace(&dir, "[DIR]"));
    assert_eq!(daemon.run(&["storage", "status", "--json"]).stdout, before);
}

/// A new version changes no snapshot. How long it is decides where the text around it breaks, so
/// text with a version in it is put on one line.
fn without_version(shown: &str) -> String {
    let version = env!("CARGO_PKG_VERSION");
    if !shown.contains(version) {
        return shown.to_owned();
    }
    shown
        .replace("\n        ", " ")
        .replace(version, "[VERSION]")
}
