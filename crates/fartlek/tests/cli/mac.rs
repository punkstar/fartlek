//! Fartlek on a real Mac, with the daemon as the service that it is for a person. These tests need root,
//! change the machine, and are only for one that is thrown away. None asks GitHub for anything.
#![cfg(target_os = "macos")]

use std::path::Path;
use std::process::Command;

use rustix::process::geteuid;
use serde_json::Value;

use crate::harness::{Shown, fartlek};

const LEFT: [&str; 5] = [
    "/Library/Application Support/Fartlek",
    "/Library/LaunchDaemons/tech.nickjones.fartlek.daemon.plist",
    "/var/db/fartlek",
    "/var/log/fartlek",
    "/var/run/fartlek/daemon.sock",
];

/// Takes away what a test that failed has left.
struct Uninstall;

impl Drop for Uninstall {
    fn drop(&mut self) {
        let _ = Command::new("/bin/launchctl")
            .args(["bootout", "system/tech.nickjones.fartlek.daemon"])
            .output();
        for path in LEFT {
            let _ = Command::new("/bin/rm").args(["-rf", path]).status();
        }
    }
}

fn json(shown: &Shown) -> Value {
    serde_json::from_str(&shown.stdout).expect("one JSON document")
}

fn works(args: &[&str]) -> Shown {
    let shown = fartlek(args).run();
    assert_eq!(shown.code, 0, "{args:?}: {shown}");
    shown
}

fn process_of_daemon() -> String {
    let printed = Command::new("/bin/launchctl")
        .args(["print", "system/tech.nickjones.fartlek.daemon"])
        .output();
    let printed = String::from_utf8(printed.expect("launchctl").stdout).expect("text");
    let line = printed.lines().find(|line| line.starts_with("\tpid = "));
    line.expect("a process").to_owned()
}

/// Asked by somebody who is not root. It changes nothing, and has nothing to say on a Mac that has Fartlek.
#[test]
fn cli_52_cli_53_a_mac_without_fartlek_says_that_there_is_no_daemon() {
    if geteuid().is_root() || Path::new(LEFT[1]).exists() {
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let doctor = fartlek(&["doctor"]).home(home.path()).run();
    assert_eq!(doctor.code, 5, "{doctor}");
    assert!(doctor.stdout.contains("not installed"), "{doctor}");
    let install = fartlek(&["daemon", "install", "--yes"]).run();
    assert_eq!(install.code, 1, "{install}");
    assert!(install.stderr.contains("sudo"), "{install}");
    assert!(!Path::new(LEFT[0]).exists());
}

#[test]
#[ignore = "changes the machine"]
fn destructive_dmn_2_dmn_13_dmn_15_acc_26_a_mac_gets_a_daemon_and_is_rid_of_it() {
    let allowed = std::env::var("FARTLEK_TEST_DESTRUCTIVE").is_ok_and(|value| value == "1");
    assert!(allowed, "this changes the machine it runs on");
    assert!(geteuid().is_root(), "run it as root");
    let _uninstall = Uninstall;

    let installed = json(&works(&["daemon", "install", "--yes", "--json"]));
    let program = "/Library/Application Support/Fartlek/fartlek";
    assert_eq!(installed["program"], program);
    assert_eq!(installed["version"], env!("CARGO_PKG_VERSION"));
    let first = process_of_daemon();
    works(&["daemon", "status"]);
    works(&["version"]);
    let shown = works(&["ls", "--json"]);
    assert_eq!(json(&shown)["runners"], Value::Array(vec![]));

    // Again, over one that runs, and by itself.
    works(&["daemon", "install", "--yes"]);
    let second = process_of_daemon();
    assert_ne!(first, second);
    works(&["daemon", "restart"]);
    assert_ne!(process_of_daemon(), second);

    // An existing user becomes an account. An administrator does not.
    works(&["account", "adopt", "ci", "--user", "nobody"]);
    let accounts = json(&works(&["account", "ls", "--json"]));
    assert_eq!(accounts["accounts"][0]["user"], "nobody");
    let administrator = std::env::var("SUDO_USER").expect("whoever ran sudo");
    let refused = fartlek(&["account", "adopt", "boss", "--user", &administrator]).run();
    assert_ne!(refused.code, 0, "{refused}");
    assert!(refused.stderr.contains("administrator"), "{refused}");
    works(&["account", "rm", "ci", "--yes"]);

    works(&["daemon", "uninstall", "--yes"]);
    for path in LEFT {
        assert!(!Path::new(path).exists(), "{path}");
    }
    let doctor = fartlek(&["doctor"]).run();
    assert_eq!(doctor.code, 5, "{doctor}");
}
