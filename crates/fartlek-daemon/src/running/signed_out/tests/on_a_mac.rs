//! A runner with a desktop on a real Mac. The daemon's record, its files and GitHub are pretend. launchd,
//! the session and the user who is signed in there are not. It needs root, and is only for a machine that
//! is thrown away.

use std::fs::{self, Permissions};
use std::os::unix::fs::{PermissionsExt, chown};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Instant;

use fartlek_core::runner::log::RUNNER_IN;
use fartlek_platform::{Result, ServiceName, ServiceSpec, ServiceState, ServiceStatus};
use fartlek_platform::{Supervisor, User, native};

use super::*;

const LABEL: &str = "tech.nickjones.fartlek.runner.web";

/// Opens a window and ends once the window server shows it.
const WINDOW: &str = r#"
import AppKit
let app = NSApplication.shared
app.setActivationPolicy(.regular)
let window = NSWindow(contentRect: NSRect(x: 200, y: 200, width: 300, height: 200),
                      styleMask: [.titled], backing: .buffered, defer: false)
window.makeKeyAndOrderFront(nil)
let from = Date()
Timer.scheduledTimer(withTimeInterval: 0.1, repeats: true) { _ in
    let shown = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]]
    let own = (shown ?? []).filter { $0[kCGWindowOwnerPID as String] as? Int32 == getpid() }
    if !own.isEmpty { print("a window is on screen"); exit(0) }
    if Date().timeIntervalSince(from) > 30 { print("no window came"); exit(1) }
}
app.run()
"#;

/// launchd, for the pretend user `ci`, who is really whoever is signed in. What the pretend machine only
/// says belongs to them is given to them first.
struct Launchd {
    real: Arc<dyn Supervisor>,
    user: User,
}

#[tonic::async_trait]
impl Supervisor for Launchd {
    async fn create(&self, mut service: ServiceSpec) -> Result<()> {
        service.user = self.user.name.clone();
        let runner = service.env.iter().find(|(name, _)| *name == RUNNER_IN);
        let runner = PathBuf::from(runner.unwrap().1);
        for path in [&runner, &service.output] {
            chown(path, Some(self.user.uid), Some(self.user.gid)).unwrap();
        }
        self.real.create(service).await
    }

    async fn start(&self, name: &ServiceName) -> Result<()> {
        self.real.start(name).await
    }

    async fn stop(&self, name: &ServiceName) -> Result<()> {
        self.real.stop(name).await
    }

    async fn remove(&self, name: &ServiceName) -> Result<()> {
        self.real.remove(name).await
    }

    async fn inspect(&self, name: &ServiceName) -> Result<Option<ServiceStatus>> {
        self.real.inspect(name).await
    }

    async fn list(&self) -> Result<Vec<ServiceName>> {
        self.real.list().await
    }
}

/// Leaves no service behind, however the test ended.
struct CleanUp(u32);

impl Drop for CleanUp {
    fn drop(&mut self) {
        let uid = self.0;
        let _ = Command::new("/bin/launchctl")
            .args(["bootout", &format!("gui/{uid}/{LABEL}")])
            .output();
        let sessions = Path::new("/Library/Application Support/Fartlek/sessions");
        let _ = fs::remove_file(sessions.join(format!("{LABEL}.{uid}.plist")));
    }
}

async fn wait_until(what: &str, is_so: impl AsyncFn() -> bool) {
    let given_up = Instant::now() + Duration::from_secs(60);
    while !is_so().await {
        assert!(Instant::now() < given_up, "it never came to: {what}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Everybody can get to it, as on a real Mac.
fn open_up(path: &Path) {
    fs::set_permissions(path, Permissions::from_mode(0o755)).unwrap();
}

#[tokio::test]
#[ignore = "changes the machine"]
async fn destructive_gui_10_gui_12_a_runner_has_a_desktop_and_comes_back_after_its_job_removed_it()
{
    let allowed = std::env::var("FARTLEK_TEST_DESTRUCTIVE").is_ok_and(|value| value == "1");
    assert!(allowed, "this changes the machine it runs on");
    let native = native();
    let name = std::env::var("SUDO_USER").expect("whoever ran sudo");
    let user = native.accounts.user(&name).await.unwrap().unwrap();
    let _clean_up = CleanUp(user.uid);

    let machine = Machine {
        run: Run::Stopped,
        ..machine().await
    };
    let dir = machine.dir.path().canonicalize().unwrap();
    let mut users = machine.fake.users().into_iter();
    let ci = users.find(|user| user.name == "ci").unwrap();
    machine.fake.put_user(User {
        uid: user.uid,
        gid: user.gid,
        ..ci
    });
    let source = dir.join("window.swift");
    fs::write(&source, WINDOW).unwrap();
    let window = dir.join("window");
    let built = Command::new("/usr/bin/xcrun")
        .args(["swiftc", "-o"])
        .args([&window, &source])
        .output()
        .unwrap();
    assert!(built.status.success(), "{built:?}");
    // The first time, its job removes the service that it runs in.
    let program = dir.join("program");
    let script = format!(
        "#!/bin/sh\ncd \"${RUNNER_IN}\"\n'{}'\n/bin/launchctl managername\n/usr/bin/env\n\
         if [ ! -e removed ]; then touch removed; /bin/launchctl bootout gui/{}/{LABEL}; fi\n\
         echo still here\nsleep 300\n",
        window.display(),
        user.uid
    );
    fs::write(&program, script).unwrap();
    open_up(&dir);
    open_up(&program);
    open_up(&window);

    let mut platform = machine.fake.platform();
    platform.sessions = native.sessions.clone();
    platform.supervisor = Arc::new(Launchd {
        real: native.supervisor.clone(),
        user: user.clone(),
    });
    let daemon = machine.daemon_on(platform, program).await;
    let added = daemon.add_with_desktop(&machine).await;
    assert_eq!(added.state, OperationState::Succeeded, "{added:?}");
    for closed in ["data", "data/runners", "data/logs", "data/logs/web"] {
        let closed = dir.join(closed);
        if closed.exists() {
            open_up(&closed);
        }
    }
    daemon.start_again().await;

    let state = async || {
        let status = native.supervisor.inspect(&web()).await.unwrap();
        status.map(|status| status.state)
    };
    let log = dir.join("services/web.log");
    let printed = || fs::read_to_string(&log).unwrap_or_default();
    let removed = async || state().await == Some(ServiceState::Stopped);
    wait_until("its job removes its service", removed).await;
    let first = printed();
    assert!(first.contains("a window is on screen\nAqua\n"), "{first}");
    let home = format!("HOME={}", dir.join("homes/ci").display());
    assert!(
        first.contains(&home) || first.contains("/homes/ci\n"),
        "{first}"
    );
    assert!(!first.contains("still here"), "{first}");

    daemon.look().await;
    wait_until("it comes back", async || printed().contains("still here")).await;
    let second = printed();
    assert!(second.contains("a window is on screen\nAqua\n"), "{second}");
    assert_eq!(state().await, Some(ServiceState::Running));
    assert_eq!(super::state(&daemon), State::Starting);

    daemon.stop_now().await;
    assert_eq!(state().await, None);
}
