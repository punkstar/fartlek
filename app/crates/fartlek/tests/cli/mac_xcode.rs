//! What Xcode can do in a runner's service on a real Mac: launchd starts Fartlek's shim as it does for a
//! runner, and a script that calls `xcodebuild` is in the place of GitHub's runner. GitHub is not asked for
//! anything. These tests take minutes, so CI runs them in a workflow of their own.
#![cfg(target_os = "macos")]

use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use fartlek_core::runner::log::{LOG_IN, RUNNER_IN, file_names};
use fartlek_core::runner::{Mark, Run, Settings, environment, service_environment};
use fartlek_platform::{
    Environment, ManagedUser, Platform, ServiceName, ServiceSpec, User, native,
};
use rustix::process::geteuid;
use tempfile::TempDir;

use crate::harness::read_log;

/// The app and the UI test of spike S-3, which can be built for iOS and for the Mac.
const PROJECT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../specs/spikes/S-3/project"
);

const PASSED: &str = "** TEST SUCCEEDED **";

/// GitHub's Mac needs a few minutes to start its first simulator.
const LONGEST: Duration = Duration::from_secs(15 * 60);

/// Makes an iPhone of whichever kind the installed iOS supports, and runs the test in it.
const IN_A_SIMULATOR: &str = r#"#!/bin/bash
id
launchctl managername
for kind in $(xcrun simctl list devicetypes | sed -n 's/.*(\(com.apple.CoreSimulator.SimDeviceType.iPhone[^)]*\)).*/\1/p' | tail -r); do
  device=$(xcrun simctl create fartlek-test "$kind" 2>/dev/null) && break
  device=''
done
[ -n "$device" ] || { echo "no iOS simulator could be made"; echo "ended with 1"; exec sleep 3600; }
echo "$kind"
xcrun simctl bootstatus "$device" -b
xcodebuild -project ../project/Spike.xcodeproj -scheme Spike -destination "id=$device" -derivedDataPath "$PWD/derived" test
code=$?
xcrun simctl shutdown "$device"
xcrun simctl delete "$device"
echo "ended with $code"
exec sleep 3600
"#;

const ON_THE_DESKTOP: &str = r#"#!/bin/bash
id
launchctl managername
xcodebuild -project ../project/Spike.xcodeproj -scheme Spike -destination platform=macOS -derivedDataPath "$PWD/derived" test
echo "ended with $?"
exec sleep 3600
"#;

fn destructive() -> Platform {
    let allowed = std::env::var("FARTLEK_TEST_DESTRUCTIVE").is_ok_and(|value| value == "1");
    assert!(allowed, "this changes the machine it runs on");
    assert!(geteuid().is_root(), "run it as root");
    native()
}

fn run(program: &str, args: &[&str]) {
    let ran = Command::new(program).args(args).output().expect(program);
    assert!(ran.status.success(), "{program} {args:?}: {ran:?}");
}

/// A place for a runner. Only root can change it, and everybody can pass through.
struct Place {
    dir: TempDir,
    name: ServiceName,
}

impl Place {
    fn new(name: &str) -> Self {
        let dir = tempfile::tempdir_in("/private/var").expect("a directory");
        fs::set_permissions(dir.path(), Permissions::from_mode(0o755)).expect("its mode");
        let place = Self {
            dir,
            name: name.parse().expect("a good name"),
        };
        run(
            "/bin/cp",
            &[env!("CARGO_BIN_EXE_fartlek"), place.text("fartlek")],
        );
        run("/bin/cp", &["-R", PROJECT, place.text("source")]);
        run("/bin/chmod", &["-R", "go+rX", place.text("source")]);
        place
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn text(&self, name: &str) -> &'static str {
        let path = self.path(name).into_os_string().into_string();
        Box::leak(path.expect("text").into_boxed_str())
    }

    /// Runs a script as a runner's service runs GitHub's runner, and returns all that it printed once it
    /// says that it has ended.
    async fn run(
        &self,
        platform: &Platform,
        user: &User,
        session: Option<u32>,
        script: &str,
    ) -> String {
        let directories = &platform.directories;
        for dir in ["home", "work"] {
            directories
                .give(&self.path(dir), user)
                .await
                .expect("a directory");
        }
        let logs = self.path("logs");
        fs::create_dir(&logs).expect("a directory");
        for file in file_names().chain(["service.log".to_owned()]) {
            let given = directories.give_file(&logs.join(file), &user.name).await;
            given.expect("a log");
        }
        // The project has to be the account's own, because a build writes beside it.
        run(
            "/bin/cp",
            &["-R", self.text("source"), self.text("project")],
        );
        run(
            "/usr/sbin/chown",
            &["-R", &user.uid.to_string(), self.text("project")],
        );
        let program = self.path("work/run.sh");
        fs::write(&program, script).expect("a script");
        fs::set_permissions(&program, Permissions::from_mode(0o755)).expect("its mode");

        let kind = platform.hardware.kind().expect("a kind");
        let home = user.home.to_str().expect("text");
        let settings = Settings::new([], [], Run::Running).expect("settings");
        let own = environment(kind, &user.name, home, None, &settings);
        let mut env = Environment::new();
        for (name, value) in service_environment(own) {
            env.set(name, value);
        }
        env.set(LOG_IN, logs.to_string_lossy());
        env.set(RUNNER_IN, self.path("work").to_string_lossy());
        let spec = ServiceSpec {
            name: self.name.clone(),
            user: user.name.clone(),
            session,
            program: self.path("fartlek"),
            args: vec!["shim".into(), self.name.to_string().into()],
            env,
            working_dir: "/".into(),
            output: logs.join("service.log"),
        };
        let services = &platform.supervisor;
        services.create(spec).await.expect("a service");
        services.start(&self.name).await.expect("it starts");
        let given_up = Instant::now() + LONGEST;
        let printed = loop {
            let printed = read_log(&logs);
            if printed.contains("ended with ") || Instant::now() > given_up {
                break printed;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        };
        let removed = services.remove(&self.name).await;
        println!("{printed}");
        removed.expect("it is removed");
        printed
    }
}

/// Leaves no user behind, however the test ended.
struct DeleteUser(&'static str);

impl Drop for DeleteUser {
    fn drop(&mut self) {
        for place in ["/Users", "/Groups"] {
            let _ = Command::new("/usr/bin/dscl")
                .args([".", "-delete", &format!("{place}/{}", self.0)])
                .output();
        }
    }
}

/// The user is hidden and has never signed in, and there is no desktop for its service.
#[tokio::test]
#[ignore = "changes the machine, and takes minutes"]
async fn xcode_acc_1_run_30_a_user_that_fartlek_made_runs_a_ui_test_in_the_ios_simulator() {
    const NAME: &str = "_fartlek-xcode";
    let platform = destructive();
    let place = Place::new("fartlek-test-simulator");
    let _delete_user = DeleteUser(NAME);
    let wanted = ManagedUser {
        name: NAME.to_owned(),
        mark: Mark::new(6),
        home: place.path("home"),
        uid: None,
    };
    let user = platform.managed_users.ensure(&wanted).await.unwrap();
    let printed = place.run(&platform, &user, None, IN_A_SIMULATOR).await;
    assert!(printed.contains(NAME) && printed.contains("System"));
    assert!(printed.contains(PASSED) && printed.contains("ended with 0"));
    let deleted = platform.managed_users.delete(NAME, &wanted.mark).await;
    assert_eq!(deleted, Ok(true));
}

/// Whoever is signed in at the desktop of GitHub's Mac has a runner with a desktop.
#[tokio::test]
#[ignore = "changes the machine, and takes minutes"]
async fn xcode_gui_10_a_runner_with_a_desktop_runs_a_ui_test_of_a_mac_app() {
    let platform = destructive();
    let name = std::env::var("SUDO_USER").expect("whoever ran sudo");
    let user = platform.accounts.user(&name).await.unwrap().unwrap();
    assert_eq!(
        platform.sessions.asks_before_ui_tests().await,
        Ok(Some(false))
    );
    let place = Place::new("fartlek-test-desktop");
    let printed = place
        .run(&platform, &user, Some(user.uid), ON_THE_DESKTOP)
        .await;
    assert!(printed.contains("Aqua"));
    assert!(printed.contains(PASSED) && printed.contains("ended with 0"));
}

#[test]
fn the_project_is_where_these_tests_look_for_it() {
    assert!(Path::new(PROJECT).join("Spike.xcodeproj").is_dir());
}
