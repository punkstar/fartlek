//! Linux runners, as a person has them on a simulated daemon. Their jobs are pretend ones there, without a
//! machine.

use fartlek_core::Target;
use insta::assert_snapshot;
use serde_json::{Value, json};

use crate::harness::{Shown, SimulatedDaemon};
use crate::running::wait_until;

const APP: &str = "pretend-person/app";
const ADD: [&str; 4] = ["add", APP, "--linux", "--name=scan"];

fn succeeds(daemon: &SimulatedDaemon, args: &[&str]) -> Shown {
    let shown = daemon.run(args);
    assert_eq!(shown.code, 0, "{shown}");
    shown
}

fn refused(daemon: &SimulatedDaemon, args: &[&str]) -> Shown {
    let shown = daemon.run(args);
    assert_ne!(shown.code, 0, "{shown}");
    shown
}

fn status(daemon: &SimulatedDaemon, name: &str) -> Value {
    let shown = succeeds(daemon, &["status", name, "--json"]);
    let shown: Value = serde_json::from_str(&shown.stdout).expect("one JSON document");
    shown["runners"][0].clone()
}

/// Nobody is signed in to GitHub here, and no account is there.
#[tokio::test]
async fn lnx_1_lnx_2_a_linux_runner_is_added_used_and_removed() {
    let daemon = SimulatedDaemon::start();
    let more = ["--labels=deep", "--memory=4GB", "--time-limit=6h"];
    let add = [&ADD[..], &more].concat();
    assert_snapshot!(
        "a_linux_runner_to_be_added",
        succeeds(&daemon, &[&add[..], &["--dry-run"]].concat())
    );
    assert!(succeeds(&daemon, &["ls"]).stdout.contains("no runners"));

    succeeds(&daemon, &add);
    let shown = status(&daemon, "scan");
    assert_eq!(shown["linux"], true);
    assert_eq!(shown["account"], "linux-scan");
    assert_eq!(
        shown["machine"],
        json!({
            "cpus": null,
            "memory": 4_u64 << 30,
            "disk": null,
            "time_limit_seconds": 6 * 3600,
        })
    );
    wait_until("it to be idle", async || {
        status(&daemon, "scan")["state"] == "idle"
    })
    .await;
    let page = succeeds(&daemon, &["status", "scan"]).stdout;
    let has = "in a new Linux machine with 4 cores, 4GB of memory, a disk of 60GB and 6h for a job";
    assert!(page.contains(has), "{page}");

    succeeds(&daemon, &["restart", "scan"]);
    succeeds(&daemon, &["stop", "scan"]);
    let steps = succeeds(&daemon, &["rm", "scan", "--dry-run"]).stdout;
    assert!(steps.contains("delete the user that Fartlek made for it"));
    succeeds(&daemon, &["rm", "scan", "--yes"]);
    let accounts = succeeds(&daemon, &["account", "ls"]).stdout;
    assert!(!accounts.contains("linux-scan"), "{accounts}");
}

#[test]
fn lnx_2_it_has_no_account_to_choose_and_no_desktop() {
    let daemon = SimulatedDaemon::start_with_account();
    for more in ["--account=ci", "--gui", "--replace"] {
        let shown = refused(&daemon, &[&ADD[..], &[more]].concat());
        assert_eq!(shown.code, 2, "{shown}");
    }
    let shown = refused(&daemon, &["add", APP, "--name=web", "--memory=4GB"]);
    assert!(shown.stderr.contains("Add `--linux`"), "{shown}");

    // Nobody else's runner gets its account, and nobody is asked to choose between the two.
    succeeds(&daemon, &ADD);
    succeeds(&daemon, &["add", APP, "--name=web", "--stopped"]);
    assert_eq!(status(&daemon, "web")["account"], "ci");
    let taken = ["add", APP, "--name=other", "--account=linux-scan"];
    refused(&daemon, &taken);
    refused(&daemon, &["account", "rm", "linux-scan", "--yes"]);
}

#[test]
fn lnx_3_lnx_4_what_its_machines_may_use_can_be_changed() {
    let daemon = SimulatedDaemon::start_with_account();
    succeeds(&daemon, &ADD);
    succeeds(&daemon, &["add", APP, "--name=web", "--stopped"]);
    let machine = || status(&daemon, "scan")["machine"].clone();
    assert!(machine().as_object().unwrap().values().all(Value::is_null));

    let set = succeeds(&daemon, &["set", "scan", "--cpus=2", "--disk=100GB"]);
    assert_snapshot!("what_its_machines_get_was_set", set);
    // What is not named stays.
    succeeds(&daemon, &["set", "scan", "--memory=8GB"]);
    assert_eq!(
        (&machine()["cpus"], &machine()["disk"]),
        (&json!(2), &json!(100_u64 << 30))
    );
    succeeds(&daemon, &["set", "scan", "--clear", "--cpus=3"]);
    assert_eq!(machine()["memory"], Value::Null);

    assert_snapshot!(
        "more_than_all_may_have",
        refused(&daemon, &["set", "scan", "--memory=20GB"])
    );
    for wrong in [
        "--memory=lots",
        "--memory=1GB",
        "--time-limit=soon",
        "--cpus=0",
    ] {
        let shown = refused(&daemon, &["set", "scan", wrong]);
        assert_eq!(shown.code, 2, "{shown}");
    }
    refused(&daemon, &["set", "scan", "--memory=20GB", "--dry-run"]);
    assert_eq!(refused(&daemon, &["set", "scan"]).code, 2);
    // Nothing happens to one if another has no machines.
    let shown = refused(&daemon, &["set", "scan", "web", "--cpus=1"]);
    assert!(shown.stderr.contains("no Linux runner"), "{shown}");
    assert_eq!(machine()["cpus"], 3);
}

#[test]
fn lnx_5_its_labels_are_changed_without_github() {
    let daemon = SimulatedDaemon::start();
    succeeds(&daemon, &ADD);
    let set = succeeds(&daemon, &["label", "scan", "--labels=deep"]);
    assert_eq!(set.stderr, "", "{set}");
    assert_eq!(status(&daemon, "scan")["labels"], json!(["deep"]));
}

/// Each machine has a registration of its own, by another name. What a machine left goes with its runner,
/// and nothing else does.
#[tokio::test]
async fn lnx_16_run_96_what_its_machines_left_on_github_goes_with_it() {
    let daemon = SimulatedDaemon::start();
    succeeds(&daemon, &ADD);
    let (github, app) = (daemon.github(), Target::parse(APP).unwrap());
    for name in ["scan-0123abcd", "scan-89abcdef", "scan-of-mine"] {
        daemon.add_github_runner(APP, name).await;
    }
    let mark = status(&daemon, "scan")["mark"].as_str().unwrap().to_owned();
    for runner in github.runners(&app).await.unwrap() {
        if runner.name != "scan-of-mine" {
            let labels = [mark.clone()];
            github.set_labels(&app, runner.id, &labels).await.unwrap();
        }
    }
    succeeds(&daemon, &["rm", "scan", "--yes"]);
    let left = github.runners(&app).await.unwrap();
    let left: Vec<_> = left.iter().map(|runner| &*runner.name).collect();
    assert_eq!(left, ["scan-of-mine"]);
}

/// Without GitHub it is not removed, unless somebody says so, and it goes on working.
#[tokio::test]
async fn lnx_16_run_95_without_github_nothing_of_it_is_removed() {
    use fartlek_api::simulation::v1::GithubFault;
    let daemon = SimulatedDaemon::start();
    succeeds(&daemon, &ADD);
    daemon
        .break_github(
            "GET /repos/{owner}/{repo}/actions/runners",
            GithubFault::Fail,
        )
        .await;
    let shown = refused(&daemon, &["rm", "scan", "--yes"]);
    assert!(shown.stderr.contains("fartlek rm scan --local"), "{shown}");
    assert_eq!(status(&daemon, "scan")["run"], "running");
    succeeds(&daemon, &["rm", "scan", "--yes", "--local"]);
}

/// A file with Linux runners is applied without a sign-in, and what it says comes back.
#[test]
fn lnx_1_lnx_4_cfg_40_linux_runners_in_the_file() {
    let daemon = SimulatedDaemon::start();
    let file = daemon.dir().join("fartlek.toml");
    let path = file.to_str().unwrap();
    let apply = |one: &str, other: &str| {
        let entry = |name: &str, lines: &str| {
            format!("[[runners]]\nname = \"{name}\"\nrepo = \"{APP}\"\nlinux = true\n{lines}\n")
        };
        let text = entry("one", one) + &entry("other", other);
        std::fs::write(&file, format!("version = 1\n{text}")).unwrap();
        daemon.run(&["apply", "--file", path, "--yes"])
    };
    let applied = apply("memory = \"4GB\"", "memory = \"8GB\"\ntime-limit = \"90m\"");
    assert_eq!(applied.code, 0, "{applied}");
    let page = succeeds(&daemon, &["status", "other"]).stdout;
    assert!(page.contains("and 1h30m for a job"), "{page}");
    // The one that gets more waits for the other to have less.
    let applied = apply("memory = \"9GB\"", "memory = \"3GB\"");
    assert_eq!(applied.code, 0, "{applied}");
    let again = apply("memory = \"9GB\"", "memory = \"3GB\"");
    assert!(again.stdout.contains("nothing to change"), "{again}");
    let too_much = apply("memory = \"9GB\"", "memory = \"4GB\"");
    assert_ne!(too_much.code, 0);
    assert!(
        too_much.stderr.contains("leaves 3GB for this one"),
        "{too_much}"
    );

    let exported = succeeds(&daemon, &["export"]).stdout;
    assert_eq!(exported.matches("linux = true").count(), 2, "{exported}");
    assert!(!exported.contains("account"), "{exported}");
    std::fs::write(&file, exported).unwrap();
    let plan = succeeds(&daemon, &["plan", "--file", path, "--prune"]);
    assert!(plan.stdout.contains("nothing to change"), "{plan}");
}
