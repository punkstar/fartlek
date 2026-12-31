//! Fartlek on a real Mac, with the daemon as the service that it is for a person. These tests need root,
//! change the machine, and are only for one that is thrown away. None asks GitHub for anything.
#![cfg(target_os = "macos")]

use std::path::{Path, PathBuf};
use std::process::Command;

use fartlek_platform::{Paths, native};
use rustix::process::geteuid;
use serde_json::Value;

use crate::harness::{Shown, fartlek};

const PLIST: &str = "/Library/LaunchDaemons/tech.nickjones.fartlek.daemon.plist";

fn paths() -> Paths {
    native().layout.paths().expect("where things are on a Mac")
}

/// All that an installed Fartlek has.
fn installed() -> Vec<PathBuf> {
    let paths = paths();
    let directory = |file: &Path| file.parent().expect("a directory").to_owned();
    let log = paths.daemon_log.expect("a log");
    vec![
        PLIST.into(),
        directory(&paths.daemon_program),
        directory(&log),
        paths.socket,
        paths.state_dir,
    ]
}

/// Takes away what a test that failed has left.
struct Uninstall;

impl Drop for Uninstall {
    fn drop(&mut self) {
        let _ = Command::new("/bin/launchctl")
            .args(["bootout", "system/tech.nickjones.fartlek.daemon"])
            .output();
        for path in installed() {
            let _ = Command::new("/bin/rm").arg("-rf").arg(path).status();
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
    if geteuid().is_root() || Path::new(PLIST).exists() {
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let doctor = fartlek(&["doctor"]).home(home.path()).run();
    assert_eq!(doctor.code, 5, "{doctor}");
    assert!(doctor.stdout.contains("not installed"), "{doctor}");
    let install = fartlek(&["daemon", "install", "--yes"]).run();
    assert_eq!(install.code, 1, "{install}");
    assert!(install.stderr.contains("sudo"), "{install}");
    assert!(!paths().daemon_program.exists());
}

/// GitHub's own runner, unpacked and started by an account where the daemon puts one. It looks at every
/// directory above its own before it does anything (STO-2, DMN-12). Asked for its version, it talks to
/// nobody.
fn real_runner_can_start_as(user: &str) {
    const VERSION: &str = "2.339.0";
    let kind = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        _ => "x64",
    };
    let runners = paths().default_storage_root().join("runners");
    let dir = runners.join("fartlek-test");
    let run = |program: &str, args: &[&str]| {
        let ran = Command::new(program).args(args).output().expect(program);
        let said = [ran.stdout, ran.stderr].concat();
        let said = String::from_utf8_lossy(&said).into_owned();
        assert!(ran.status.success(), "{program} {args:?}: {said}");
        said
    };
    let place = dir.to_str().expect("text");
    run("/usr/bin/install", &["-d", "-o", user, "-m", "700", place]);
    let file = format!("actions-runner-osx-{kind}-{VERSION}.tar.gz");
    let from = format!("https://github.com/actions/runner/releases/download/v{VERSION}/{file}");
    let script = "cd \"$1\" && export HOME=\"$1\" && /usr/bin/curl -sSfL --retry 3 -o runner.tar.gz \
                  \"$2\" && /usr/bin/tar -xzf runner.tar.gz && ./config.sh --version";
    let args = ["-u", user, "/bin/sh", "-c", script, "sh", place, &from];
    let said = run("/usr/bin/sudo", &args);
    assert!(said.contains(VERSION), "{said}");
    run("/bin/rm", &["-rf", place]);
}

#[test]
#[ignore = "changes the machine"]
fn destructive_dmn_2_dmn_13_dmn_15_acc_26_a_mac_gets_a_daemon_and_is_rid_of_it() {
    let allowed = std::env::var("FARTLEK_TEST_DESTRUCTIVE").is_ok_and(|value| value == "1");
    assert!(allowed, "this changes the machine it runs on");
    assert!(geteuid().is_root(), "run it as root");
    let _uninstall = Uninstall;

    let shown = json(&works(&["daemon", "install", "--yes", "--json"]));
    let program = paths().daemon_program;
    assert_eq!(shown["program"], program.to_str().expect("text"));
    assert_eq!(shown["version"], env!("CARGO_PKG_VERSION"));
    for path in installed() {
        assert!(path.exists(), "{path:?}");
    }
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
    real_runner_can_start_as("nobody");
    works(&["account", "rm", "ci", "--yes"]);

    works(&["daemon", "uninstall", "--yes"]);
    for path in installed() {
        assert!(!path.exists(), "{path:?}");
    }
    let doctor = fartlek(&["doctor"]).run();
    assert_eq!(doctor.code, 5, "{doctor}");
}

/// Takes away the user that `setup` makes, however the test ended.
struct DeleteUser;

impl Drop for DeleteUser {
    fn drop(&mut self) {
        for place in ["/Users", "/Groups"] {
            let _ = Command::new("/usr/bin/dscl")
                .args([".", "-delete", &format!("{place}/_fartlek-ci")])
                .output();
        }
    }
}

/// `setup` for real: it installs the daemon as root, and creates a user. It stops before GitHub.
#[test]
#[ignore = "changes the machine"]
fn destructive_cli_54_acc_20_acc_24_a_mac_is_set_up_as_far_as_github() {
    let allowed = std::env::var("FARTLEK_TEST_DESTRUCTIVE").is_ok_and(|value| value == "1");
    assert!(allowed, "this changes the machine it runs on");
    assert!(geteuid().is_root(), "run it as root");
    let _delete_user = DeleteUser;
    let _uninstall = Uninstall;
    let knows_user = || {
        let id = Command::new("/usr/bin/id").arg("_fartlek-ci").output();
        id.expect("id").status.success()
    };
    // Without a token, it ends where somebody has to sign in.
    let home = tempfile::tempdir().unwrap();
    let setup = || {
        let command = fartlek(&["setup", "--yes", "--no-runner"]);
        command.home(home.path()).run()
    };
    let first = setup();
    assert_eq!(first.code, 4, "{first}");
    let accounts = json(&works(&["account", "ls", "--json"]));
    assert_eq!(accounts["accounts"][0]["user"], "_fartlek-ci");
    assert!(knows_user());
    let again = setup();
    assert_eq!(again.code, 4, "{again}");
    assert!(!again.stdout.contains("This runs"), "{again}");
    works(&["account", "rm", "ci", "--yes"]);
    assert!(!knows_user());
    // One that is deleted can be made again at once.
    works(&["account", "create", "ci"]);
    assert!(knows_user());
    works(&["account", "rm", "ci", "--yes"]);
    works(&["daemon", "uninstall", "--yes"]);
    assert!(!knows_user());
}
