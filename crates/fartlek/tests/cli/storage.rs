//! `fartlek storage status` and `init`, on a simulated daemon in a process of its own.

use std::fs;
use std::path::PathBuf;

use fartlek_api::storage::v1::Volume;
use insta::assert_snapshot;
use rustix::process::Signal;
use serde_json::Value;

use crate::harness::{Shown, SimulatedDaemon};

const APP: &str = "pretend-person/app";

/// The pretend disk on which runners' files are to go.
fn volume(daemon: &SimulatedDaemon) -> Volume {
    Volume {
        id: "5E1F".to_owned(),
        mounted_at: at(daemon, "Data"),
        filesystem: "apfs".to_owned(),
        is_network: false,
        ignores_ownership: false,
    }
}

fn at(daemon: &SimulatedDaemon, path: &str) -> String {
    let path = daemon.dir().join("Volumes").join(path);
    path.to_str().expect("text").to_owned()
}

/// Makes a directory on the pretend machine, as a person would.
fn mkdir(daemon: &SimulatedDaemon, path: &str) -> String {
    let path = at(daemon, path);
    fs::create_dir_all(&path).expect("a directory");
    path
}

/// Whatever differs from one machine to the next gets a name.
fn named(daemon: &SimulatedDaemon, shown: &Shown) -> String {
    let mut text = shown
        .to_string()
        .replace(&*daemon.dir().to_string_lossy(), "[DIR]");
    for dir in ["state/data", "Volumes/Data/fartlek", "Volumes/My Data"] {
        let marker = fs::read_to_string(daemon.dir().join(dir).join(".fartlek-storage"));
        let marker = marker.unwrap_or_default();
        if let Some(id) = marker.lines().find_map(|line| line.strip_prefix("id ")) {
            text = text.replace(id, "[ID]");
        }
    }
    text
}

fn json(shown: &Shown) -> Value {
    assert_eq!(shown.code, 0, "{shown}");
    serde_json::from_str(&shown.stdout).expect("one JSON document")
}

#[tokio::test]
async fn sto_10_sto_11_cli_20_another_storage_root_is_chosen_and_looked_at() {
    let daemon = SimulatedDaemon::start_with_account();
    let mut story = String::new();
    let mut tell = |shown: Shown, code: i32| {
        assert_eq!(shown.code, code, "{shown}");
        story += &named(&daemon, &shown);
        story += "\n";
    };
    tell(daemon.run(&["storage", "status"]), 0);
    let path = mkdir(&daemon, "Data/fartlek");
    daemon.set_volume(volume(&daemon)).await;
    let init = ["storage", "init", &path];
    tell(daemon.run(&[&init[..], &["--dry-run"]].concat()), 0);
    tell(daemon.run(&init), 7);
    let refused = daemon.command(&init).typed("n\n").run();
    assert_eq!(refused.code, 7, "{refused}");
    assert_eq!(fs::read_dir(&path).unwrap().count(), 0);
    tell(daemon.command(&init).typed("y\n").run(), 0);
    tell(daemon.run(&["storage", "status"]), 0);
    // It is the one there is now, so there is nothing to ask.
    tell(daemon.run(&init), 0);
    // The marker is gone, as when the volume is.
    fs::remove_file(PathBuf::from(&path).join(".fartlek-storage")).unwrap();
    let shown = daemon.run(&["storage", "status"]);
    story += &shown
        .to_string()
        .replace(&*daemon.dir().to_string_lossy(), "[DIR]")
        .lines()
        .filter(|line| !line.starts_with("Id"))
        .collect::<Vec<_>>()
        .join("\n");
    assert_snapshot!(story);
}

#[tokio::test]
async fn cli_2_sto_11_each_prints_one_json_document() {
    let daemon = SimulatedDaemon::start();
    let status = || json(&daemon.run(&["storage", "status", "--json"]));
    let before = status();
    assert_eq!(before["marker"], "matches");
    assert_eq!(before["volume"]["filesystem"], "apfs");
    assert_eq!(before["volume"]["id"], before["recorded_volume"]);
    let path = mkdir(&daemon, "Data/fartlek");
    daemon.set_volume(volume(&daemon)).await;
    let init = ["storage", "init", &path, "--yes", "--json"];
    let chosen = json(&daemon.run(&init));
    assert_eq!(chosen["changed"], true);
    assert_eq!(chosen["previous_path"], before["path"]);
    assert_eq!(chosen["storage"], status());
    assert_eq!(chosen["storage"]["path"], path);
    assert_eq!(chosen["storage"]["recorded_volume"], "5E1F");
    let again = json(&daemon.run(&init));
    assert_eq!(again["changed"], false);
    assert_eq!(again["previous_path"], Value::Null);
}

/// As a person reads each. What makes a volume unsuitable is in `fartlek-core`.
#[tokio::test]
async fn sto_10_sto_12_what_cannot_be_the_storage_root_is_refused() {
    let daemon = SimulatedDaemon::start();
    let path = mkdir(&daemon, "Data/fartlek");
    let mut story = String::new();
    let init = |path: &str| daemon.run(&["storage", "init", path, "--yes"]);
    let good = volume(&daemon);
    let share = Volume {
        filesystem: "smbfs".to_owned(),
        is_network: true,
        ..good.clone()
    };
    let without_owners = Volume {
        filesystem: "exfat".to_owned(),
        ..good.clone()
    };
    let ignoring = Volume {
        ignores_ownership: true,
        ..good.clone()
    };
    for volume in [share, without_owners, ignoring] {
        daemon.set_volume(volume).await;
        let shown = init(&path);
        assert_eq!(shown.code, 1, "{shown}");
        story += &named(&daemon, &shown);
        story += "\n";
    }
    daemon.set_volume(good).await;
    for path in ["fartlek", &at(&daemon, "absent"), &at(&daemon, "Data")] {
        let shown = init(path);
        assert_eq!(shown.code, 2, "{shown}");
        story += &named(&daemon, &shown);
        story += "\n";
    }
    assert_snapshot!(story);
    assert!(!PathBuf::from(at(&daemon, "absent")).exists());
    assert_eq!(fs::read_dir(&path).unwrap().count(), 0);
}

#[tokio::test]
async fn sto_13_a_space_in_the_path_gets_a_warning_before_the_question() {
    let daemon = SimulatedDaemon::start();
    let path = mkdir(&daemon, "My Data");
    let init = ["storage", "init", &path];
    let refused = daemon.run(&init);
    assert_eq!(refused.code, 7, "{refused}");
    assert_snapshot!(named(&daemon, &refused));
    let asked = daemon.command(&init).typed("y\n").run();
    assert_eq!(asked.code, 0, "{asked}");
    let (warned, question) = (
        asked.stderr.find("warning:"),
        asked.stderr.find("Go ahead?"),
    );
    assert!(warned.is_some() && warned < question, "{asked}");
    // Runners work there all the same.
    daemon.adopt_ci();
    assert_eq!(daemon.run(&["add", APP]).code, 0);
}

#[tokio::test]
async fn sto_14_the_storage_root_stays_while_something_is_in_it() {
    let daemon = SimulatedDaemon::start_with_account();
    let path = mkdir(&daemon, "Data/fartlek");
    let init = ["storage", "init", &path, "--yes"];
    assert_eq!(daemon.run(&["account", "create", "builds"]).code, 0);
    let add = ["add", APP, "--name", "web", "--account", "ci", "--stopped"];
    assert_eq!(daemon.run(&add).code, 0);
    let refused = daemon.run(&init);
    assert_eq!(refused.code, 1, "{refused}");
    assert_snapshot!(named(&daemon, &refused));
    // What it says to do is enough. The account `ci` stays.
    assert_eq!(daemon.run(&["rm", "web", "--yes"]).code, 0);
    assert_eq!(daemon.run(&["account", "rm", "builds", "--yes"]).code, 0);
    assert_eq!(daemon.run(&init).code, 0);
}

/// Everything about a runner works there, and the next daemon finds it.
#[tokio::test]
async fn sto_1_sto_4_dmn_8_runners_work_in_the_storage_root_that_was_chosen() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = SimulatedDaemon::start_in(dir.path());
    let path = PathBuf::from(mkdir(&daemon, "Data/fartlek"));
    let init = ["storage", "init", path.to_str().unwrap(), "--yes"];
    assert_eq!(daemon.run(&init).code, 0);
    assert_eq!(daemon.run(&["account", "create", "builds"]).code, 0);
    let added = daemon.run(&["add", APP, "--name", "web"]);
    assert_eq!(added.code, 0, "{added}");
    for place in ["runners/web", "logs/web", "homes/builds"] {
        assert!(path.join(place).is_dir(), "{place}");
        assert!(!dir.path().join("state/data").join(place).exists());
    }
    daemon.end(Signal::TERM);

    let daemon = SimulatedDaemon::start_in(dir.path());
    let status = json(&daemon.run(&["storage", "status", "--json"]));
    assert_eq!(status["path"], path.to_str().unwrap());
    assert_eq!(daemon.run(&["restart", "web", "--now"]).code, 0);
    assert_eq!(daemon.run(&["rm", "web", "--yes"]).code, 0);
    assert!(!path.join("runners/web").exists());
    assert!(!path.join("logs/web").exists());
}
