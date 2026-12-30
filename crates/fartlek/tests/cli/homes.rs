//! Where the homes of accounts are, and that what jobs leave there lands on the storage volume (ACC-23,
//! ACC-28, STO-3), on a simulated daemon in a process of its own.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use fartlek_api::runners::v1::RunnerState;
use fartlek_api::simulation::v1::tell_pretend_runner_request::Order;
use fartlek_api::storage::v1::Volume;
use insta::assert_snapshot;
use serde_json::{Value, json};

use crate::harness::{Shown, SimulatedDaemon};
use crate::running::wait_for_state;

const APP: &str = "pretend-person/app";

fn succeeds(daemon: &SimulatedDaemon, args: &[&str]) -> Shown {
    let shown = daemon.run(args);
    assert_eq!(shown.code, 0, "{shown}");
    shown
}

/// Makes a directory on a volume of its own the storage root.
async fn move_storage(daemon: &SimulatedDaemon) -> PathBuf {
    let volume = daemon.dir().join("Volumes/Data");
    let root = volume.join("fartlek");
    fs::create_dir_all(&root).expect("a directory");
    let mounted_at = volume.to_str().expect("text").to_owned();
    daemon
        .set_volume(Volume {
            id: "5E1F".to_owned(),
            mounted_at,
            filesystem: "apfs".to_owned(),
            ..Default::default()
        })
        .await;
    succeeds(
        daemon,
        &["storage", "init", root.to_str().expect("text"), "--yes"],
    );
    root
}

fn findings(daemon: &SimulatedDaemon) -> Value {
    let shown = succeeds(daemon, &["status", "--json"]);
    let status: Value = serde_json::from_str(&shown.stdout).expect("one JSON document");
    assert_eq!(status["unchecked"], json!([]));
    status["findings"].clone()
}

fn named(daemon: &SimulatedDaemon, shown: &Shown) -> String {
    let dir = daemon.dir().to_string_lossy();
    shown.to_string().replace(&*dir, "[DIR]")
}

#[tokio::test]
async fn acc_23_sto_3_run_33_what_a_job_caches_lands_in_the_storage_root() {
    let dir = tempfile::tempdir().unwrap();
    let cached = |home: &Path, name: &str| {
        let file = fs::read_to_string(home.join(name));
        assert_eq!(file.unwrap(), "cached\n");
        let mode = fs::metadata(home).unwrap().permissions().mode();
        assert_eq!(mode & 0o7777, 0o700);
    };
    let daemon = SimulatedDaemon::start_in(dir.path());
    let create = ["account", "create", "builds"];
    let add = ["add", APP, "--name", "web"];
    // First in the storage root that every machine has, then in one that was chosen.
    succeeds(&daemon, &create);
    succeeds(&daemon, &add);
    wait_for_state(&daemon, RunnerState::Idle).await;
    daemon.tell("web", Order::Cache("npm".to_owned())).await;
    let first = dir.path().join("state/data/homes/builds");
    cached(&first, "npm");
    succeeds(&daemon, &["rm", "web", "--yes"]);
    succeeds(&daemon, &["account", "rm", "builds", "--yes"]);
    assert!(!first.exists());

    let home = move_storage(&daemon).await.join("homes/builds");
    succeeds(&daemon, &create);
    succeeds(&daemon, &add);
    wait_for_state(&daemon, RunnerState::Idle).await;
    daemon.tell("web", Order::Cache("npm".to_owned())).await;
    cached(&home, "npm");
    // The next daemon starts it with the same home.
    daemon.kill();
    let daemon = SimulatedDaemon::start_in(dir.path());
    succeeds(&daemon, &["restart", "web", "--now"]);
    wait_for_state(&daemon, RunnerState::Idle).await;
    daemon.tell("web", Order::Cache("cargo".to_owned())).await;
    cached(&home, "npm");
    cached(&home, "cargo");
    assert!(!first.exists());
}

#[tokio::test]
async fn acc_28_an_existing_account_whose_home_is_elsewhere_gets_a_warning() {
    let daemon = SimulatedDaemon::start_with_account();
    succeeds(&daemon, &["add", APP, "--name", "early", "--stopped"]);
    assert_eq!(findings(&daemon), json!([]));
    succeeds(&daemon, &["rm", "early", "--yes"]);
    // The account was there first, and the volume came later.
    move_storage(&daemon).await;
    assert_eq!(findings(&daemon), json!([]), "nothing fills its home");

    let adopt = ["account", "adopt", "gui", "--user", "desktop"];
    let would = daemon.run(&[&adopt[..], &["--dry-run"]].concat());
    let adopted = succeeds(&daemon, &adopt);
    assert_eq!(would.stderr, adopted.stderr);
    assert_snapshot!("acc_28_adopt", named(&daemon, &adopted));

    succeeds(&daemon, &["account", "create", "builds"]);
    for (name, account) in [("one", "ci"), ("two", "ci"), ("own", "builds")] {
        let add = [
            "add",
            APP,
            "--stopped",
            "--name",
            name,
            "--account",
            account,
        ];
        succeeds(&daemon, &add);
    }
    let found = findings(&daemon);
    assert_eq!(found.as_array().unwrap().len(), 1, "{found}");
    assert_eq!(found[0]["rule"], "ACC-28");
    let about = [("account", "ci"), ("runner", "one"), ("runner", "two")];
    let about = about.map(|(kind, name)| json!({ "kind": kind, "name": name }));
    assert_eq!(found[0]["about"], json!(about));
    let shown = daemon.run(&["doctor"]);
    assert_eq!(shown.code, 5, "{shown}");
    assert_snapshot!("acc_28_doctor", named(&daemon, &shown));
}
