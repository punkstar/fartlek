//! A volume with runners' files that is not there (STO-20 to STO-26), on a simulated daemon in a
//! process of its own. The runners are real processes.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use fartlek_api::daemon::v1::daemon_service_client::DaemonServiceClient;
use fartlek_api::daemon::v1::{Reason, WatchRequest, watch_response::Event};
use fartlek_api::runners::v1::runners_service_client::RunnersServiceClient;
use fartlek_api::runners::v1::{RunnerState, StopRunnerRequest};
use fartlek_api::simulation::v1::GithubFault;
use fartlek_api::simulation::v1::tell_pretend_runner_request::Order;
use fartlek_api::storage::v1::MarkerState;
use insta::assert_snapshot;
use rustix::process::{Pid, Signal, kill_process};
use serde_json::Value;

use crate::adding::{error, runner};
use crate::harness::{Shown, SimulatedDaemon};
use crate::running::wait_until;

const APP: &str = "pretend-person/app";

fn add(daemon: &SimulatedDaemon, name: &str) {
    let shown = daemon.run(&["add", APP, "--name", name]);
    assert_eq!(shown.code, 0, "{shown}");
}

fn status(daemon: &SimulatedDaemon, name: &str) -> Value {
    let shown = daemon.run(&["status", name, "--json"]);
    assert_eq!(shown.code, 0, "{shown}");
    let mut status: Value = serde_json::from_str(&shown.stdout).expect("one JSON document");
    status["runners"][0].take()
}

/// Waits until a runner is in this state.
fn wait_for(daemon: &SimulatedDaemon, name: &str, state: &str) {
    let given_up = Instant::now() + Duration::from_secs(30);
    while status(daemon, name)["state"] != state {
        assert!(Instant::now() < given_up, "{}", status(daemon, name));
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Waits until a runner is in this state and the daemon is done with it, so that nothing it still
/// does for the runner is in the way of what the test does next. Every test here waits for this after
/// it has unplugged the volume or plugged it in, before it does or expects anything with a runner.
///
/// The command that moves the volume has the daemon look at every runner before it returns. But the
/// daemon also looks by itself when mounts change, and a look leaves out a runner that another look is
/// busy with (RUN-45). So the runner may still have its old state then, or be on its way to the new
/// one.
async fn settled(daemon: &SimulatedDaemon, name: &str, state: RunnerState) {
    let is_so = async || {
        let runner = runner(daemon, name).await.expect("a runner");
        if runner.status.expect("a status").state() != state {
            return false;
        }
        // It says that it is blocked before its service has stopped (STO-24), and in between nothing
        // may be holding it.
        let service = daemon.dir().join(format!("services/{name}.json"));
        (state != RunnerState::Blocked || !service.exists()) && is_left_alone(daemon, name).await
    };
    wait_until(state.as_str_name(), is_so).await;
}

/// Whether nothing is changing a runner, as the daemon says when it is asked what it would do if it
/// were to stop it.
async fn is_left_alone(daemon: &SimulatedDaemon, name: &str) -> bool {
    let request = StopRunnerRequest {
        name: name.to_owned(),
        now: false,
        timeout: None,
        dry_run: true,
    };
    let mut client = RunnersServiceClient::new(daemon.connect().await);
    let Err(status) = client.stop_runner(request).await else {
        return true;
    };
    assert_eq!(error(&status).reason(), Reason::OperationInProgress);
    false
}

fn named(daemon: &SimulatedDaemon, shown: &Shown) -> String {
    let text = shown.to_string();
    let text = text.replace(&*daemon.dir().to_string_lossy(), "[DIR]");
    let lines = text.lines().map(|line| match line.split_once(" for ") {
        Some((state, _)) if line.starts_with("State ") => format!("{state} for [TIME]"),
        _ => line.to_owned(),
    });
    lines.collect::<Vec<_>>().join("\n") + "\n"
}

/// Everything in the state directory but the daemon's own files, and what services print, which is never
/// on the volume (STO-27).
fn in_state(dir: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(dir.join("state")).expect("the state directory");
    let paths = entries.map(|entry| entry.expect("an entry").path());
    let own = |path: &PathBuf| {
        let name = path.file_name().expect("a name").to_string_lossy();
        name.starts_with("store.db") || name == "daemon.lock" || name == "services"
    };
    paths.filter(|path| !own(path)).collect()
}

/// As a person sees it: each command that needs runners' files says that the volume is not there and
/// what happens when it is, and the rest works.
#[tokio::test]
async fn sto_22_run_6_run_36_what_a_person_reads_while_the_volume_is_not_there() {
    let daemon = SimulatedDaemon::start_with_account();
    for name in ["busy", "failed", "idle"] {
        add(&daemon, name);
    }
    daemon
        .tell("failed", Order::LoseRegistration(Default::default()))
        .await;
    wait_for(&daemon, "failed", "failed");
    daemon.tell("busy", Order::StartJob("a".to_owned())).await;
    wait_for(&daemon, "busy", "busy");
    let shown = daemon.run(&["account", "create", "builds"]);
    assert_eq!(shown.code, 0, "{shown}");

    let away = daemon.run(&["pretend-volume", "away"]);
    for name in ["busy", "idle"] {
        settled(&daemon, name, RunnerState::Blocked).await;
    }
    let mut story = named(&daemon, &away);
    let mut tell = |args: &[&str], code: i32| {
        let shown = daemon.run(args);
        assert_eq!(shown.code, code, "{shown}");
        story += "\n";
        story += &named(&daemon, &shown);
    };
    for (args, code) in [
        (&["status", "busy"][..], 0),
        (&["add", APP, "--account", "ci"], 1),
        (&["add", APP, "--account", "ci", "--dry-run"], 1),
        (&["repair", "failed", "--yes"], 1),
        (&["rm", "idle", "--yes"], 1),
        (&["rm", "idle", "--local", "--yes"], 1),
        (&["account", "create", "more"], 1),
        (&["account", "rm", "builds", "--yes"], 1),
        (&["logs", "idle"], 1),
        (&["pretend-volume", "away"], 2),
    ] {
        tell(args, code);
    }
    // The way out of being blocked, and back.
    assert_eq!(daemon.run(&["stop", "idle"]).code, 0);
    assert_eq!(status(&daemon, "idle")["state"], "stopped");
    let started = daemon.run(&["start", "idle"]);
    assert_eq!(started.code, 0, "{started}");
    assert!(started.stderr.contains("warning: idle is blocked"));
    assert_eq!(in_state(daemon.dir()), [] as [PathBuf; 0]);
    let states = daemon.run(&["ls", "--json"]).stdout;
    let states: Value = serde_json::from_str(&states).unwrap();
    let states: Vec<_> = states["runners"].as_array().unwrap().iter().collect();
    let states: Vec<_> = states.iter().map(|runner| &runner["state"]).collect();
    assert_eq!(states, ["blocked", "failed", "blocked"]);

    let back = daemon.run(&["pretend-volume", "back"]);
    story += "\n";
    story += &named(&daemon, &back);
    assert_snapshot!(story);
    // Nobody has to repair anything that was not broken before.
    for name in ["busy", "idle"] {
        settled(&daemon, name, RunnerState::Idle).await;
    }
    assert_eq!(status(&daemon, "failed")["reason"], "registration-lost");
    assert_eq!(daemon.run(&["repair", "failed", "--yes"]).code, 0);
    assert_eq!(daemon.run(&["rm", "idle", "--yes"]).code, 0);
    let shown = daemon.run(&["account", "rm", "builds", "--yes"]);
    assert_eq!(shown.code, 0, "{shown}");

    // The job is lost, and the log says which.
    let jobs = daemon.run(&["jobs", "busy", "--json"]).stdout;
    let jobs: Value = serde_json::from_str(&jobs).unwrap();
    assert_eq!(jobs["jobs"].as_array().unwrap().len(), 1, "{jobs}");
    assert_eq!(jobs["jobs"][0]["result"], "unknown");
    let log = daemon.log();
    let line = log.lines().find(|line| line.contains("A job is lost"));
    let line = line.expect(&log);
    assert!(
        line.contains("busy") && line.contains("job=\"a\""),
        "{line}"
    );
}

/// The machine starts, and its volume is not there yet. Nothing about that is an error.
#[tokio::test]
async fn sto_25_dmn_7_a_daemon_that_starts_before_its_volume_waits_for_it() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = SimulatedDaemon::start_in(dir.path());
    daemon.adopt_ci();
    add(&daemon, "web");
    wait_for(&daemon, "web", "idle");
    daemon.plug("away");
    settled(&daemon, "web", RunnerState::Blocked).await;
    daemon.end(Signal::TERM);

    let daemon = SimulatedDaemon::start_in(dir.path());
    let web = status(&daemon, "web");
    assert_eq!(
        (&web["state"], &web["reason"]),
        (&"blocked".into(), &"storage-unavailable".into())
    );
    assert_eq!(in_state(dir.path()), [] as [PathBuf; 0]);
    let log = daemon.log();
    assert!(log.contains("Waiting for the storage root."), "{log}");
    for bad in ["ERROR", "WARN"] {
        assert!(!log.contains(bad), "{log}");
    }
    daemon.plug("back");
    settled(&daemon, "web", RunnerState::Idle).await;
    assert_eq!(status(&daemon, "web")["registrations"], 1);
}

#[tokio::test]
async fn dmn_50_whoever_watches_sees_the_storage_root_go_and_the_runners_with_it() {
    let daemon = SimulatedDaemon::start_with_account();
    add(&daemon, "web");
    wait_for(&daemon, "web", "idle");
    let mut client = DaemonServiceClient::new(daemon.connect().await);
    let stream = client.watch(WatchRequest {}).await.unwrap();
    let mut stream = stream.into_inner();
    let mut next = async || stream.message().await.unwrap().unwrap().event.unwrap();
    while !matches!(next().await, Event::SnapshotComplete(_)) {}
    for (to, marker, state) in [
        ("away", MarkerState::Missing, RunnerState::Blocked),
        ("back", MarkerState::Matches, RunnerState::Starting),
    ] {
        daemon.plug(to);
        let Event::Storage(storage) = next().await else {
            panic!("the storage root comes first");
        };
        assert_eq!(storage.marker(), marker);
        let available = marker == MarkerState::Matches;
        assert_eq!(storage.unavailable_why.is_empty(), available);
        let Event::Runner(runner) = next().await else {
            panic!("then the runner");
        };
        assert_eq!(runner.status.unwrap().state(), state);
        if state == RunnerState::Blocked {
            settled(&daemon, "web", RunnerState::Blocked).await;
        }
    }
}

/// What touches no runner data goes on.
#[tokio::test]
async fn sto_22_an_existing_account_comes_and_goes_and_a_restart_waits_without_the_volume() {
    let daemon = SimulatedDaemon::start_with_account();
    add(&daemon, "web");
    wait_for(&daemon, "web", "idle");
    daemon.plug("away");
    settled(&daemon, "web", RunnerState::Blocked).await;
    for args in [
        &["account", "adopt", "gui", "--user", "desktop"][..],
        &["account", "rm", "gui", "--yes"],
        &["restart", "web"],
    ] {
        let shown = daemon.run(args);
        assert_eq!(shown.code, 0, "{shown}");
        assert_eq!(in_state(daemon.dir()), [] as [PathBuf; 0], "{shown}");
    }
    assert_eq!(status(&daemon, "web")["state"], "blocked");
}

/// The volume never comes back. Everything on it is given up, and the machine goes on with another
/// storage root. The commands that lead there are the ones that the messages name.
#[tokio::test]
async fn sto_26_sto_14_a_machine_whose_volume_is_lost_for_good_goes_on_with_another() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = SimulatedDaemon::start_in(dir.path());
    let created = daemon.run(&["account", "create", "builds"]);
    assert_eq!(created.code, 0, "{created}");
    for name in ["api", "web"] {
        add(&daemon, name);
        wait_for(&daemon, name, "idle");
    }
    let mut story = String::new();
    let mut tell = |shown: Shown, code: i32| {
        assert_eq!(shown.code, code, "{shown}");
        story += &named(&daemon, &shown.without_starts());
        story += "\n";
    };
    // Nothing has to be left behind yet.
    tell(daemon.run(&["rm", "web", "--leave-data", "--yes"]), 1);
    let account = ["account", "rm", "builds", "--leave-data"];
    let refused = daemon.run(&["account", "rm", "builds", "--leave-data", "--yes"]);
    // A runner uses it, and it says so only once the volume is gone.
    tell(refused, 1);

    daemon.plug("away");
    for name in ["api", "web"] {
        settled(&daemon, name, RunnerState::Blocked).await;
    }
    // For good.
    fs::remove_dir_all(dir.path().join("unplugged")).unwrap();
    let other = dir.path().join("Other");
    fs::create_dir(&other).unwrap();
    let init = ["storage", "init", other.to_str().unwrap(), "--yes"];
    let refused = daemon.run(&init);
    assert!(refused.stderr.contains("`fartlek rm api web`"), "{refused}");
    let refused = daemon.run(&["rm", "api", "web", "--yes"]);
    assert!(refused.stderr.contains("--leave-data`"), "{refused}");
    // The one that is still somebody's cannot go.
    assert_eq!(daemon.run(&account).code, 1);

    let leave = ["rm", "web", "--leave-data"];
    tell(daemon.run(&[&leave[..], &["--dry-run"]].concat()), 0);
    let no = daemon.command(&leave).typed("n\n").run();
    assert_eq!(no.code, 7, "{no}");
    assert_eq!(status(&daemon, "web")["state"], "blocked");
    tell(daemon.command(&leave).typed("y\n").run(), 0);
    let local = ["rm", "api", "--leave-data", "--local", "--yes"];
    tell(daemon.run(&local), 0);
    let listed = daemon.github().runners(&crate::adding::app()).await;
    let listed: Vec<_> = listed.unwrap().into_iter().map(|one| one.name).collect();
    assert_eq!(listed, ["api"], "only what was to stay there");

    tell(daemon.run(&account), 7);
    tell(daemon.command(&account).typed("y\n").run(), 0);
    assert_eq!(in_state(dir.path()), [] as [PathBuf; 0]);
    let chosen = daemon.run(&init);
    assert_eq!(chosen.code, 0, "{chosen}");
    insta::assert_snapshot!(story);

    let created = daemon.run(&["account", "create", "builds"]);
    assert_eq!(created.code, 0, "{created}");
    add(&daemon, "web");
    wait_for(&daemon, "web", "idle");
    assert!(other.join("runners/web").is_dir());
    daemon.end(Signal::TERM);
    let daemon = SimulatedDaemon::start_in(dir.path());
    wait_for(&daemon, "web", "idle");
    assert_eq!(in_state(dir.path()), [] as [PathBuf; 0]);
}

#[tokio::test]
async fn sto_26_what_goes_wrong_with_leave_data_says_so_with_the_same_option() {
    let daemon = SimulatedDaemon::start_with_account();
    add(&daemon, "web");
    wait_for(&daemon, "web", "idle");
    daemon.plug("away");
    settled(&daemon, "web", RunnerState::Blocked).await;
    let list = "GET /repos/{owner}/{repo}/actions/runners";
    daemon.break_github(list, GithubFault::Fail).await;
    let refused = daemon.run(&["rm", "web", "--leave-data", "--yes"]);
    assert_ne!(refused.code, 0, "{refused}");
    let command = "`fartlek rm web --local --leave-data`";
    assert!(refused.stderr.contains(command), "{refused}");
    // Fartlek did not make its user, so there is no home of Fartlek's to leave.
    let refused = daemon.run(&["account", "rm", "ci", "--leave-data", "--yes"]);
    assert_eq!(refused.code, 1, "{refused}");
    assert!(
        refused.stderr.contains("`fartlek account rm ci`"),
        "{refused}"
    );
}

/// How the daemon puts a runner in order when its volume goes, held still in the middle: the runner
/// does not end until this test kills it.
#[tokio::test]
async fn dmn_41_run_45_sto_24_a_blocked_runner_is_left_to_the_daemon_until_it_has_stopped() {
    let daemon = SimulatedDaemon::start_with_account();
    daemon.set_pace(10_000, 3_600_000).await;
    add(&daemon, "web");
    wait_for(&daemon, "web", "idle");
    let service = fs::read(daemon.dir().join("services/web.json")).unwrap();
    let service: Value = serde_json::from_slice(&service).unwrap();
    let process = service["process"].as_i64().expect("a process");
    let process = Pid::from_raw(process.try_into().unwrap()).unwrap();
    // It does nothing from now on, and does not end when it is asked to.
    kill_process(process, Signal::STOP).unwrap();

    // It may or may not wait for the runner, and that is the reason for `settled`.
    let away = daemon.command(&["pretend-volume", "away"]).start();
    wait_for(&daemon, "web", "blocked");
    wait_until("stopping", async || !is_left_alone(&daemon, "web").await).await;
    let rm = ["rm", "web", "--leave-data", "--yes"];
    let refused = daemon.run(&rm);
    assert_eq!(refused.code, 1, "{refused}");
    let why = "the daemon is putting the same thing in order";
    assert!(refused.stderr.contains(why), "{refused}");
    {
        let mut settled = std::pin::pin!(settled(&daemon, "web", RunnerState::Blocked));
        let early = tokio::time::timeout(Duration::from_millis(300), &mut settled).await;
        assert!(early.is_err(), "it has not stopped yet");
        kill_process(process, Signal::KILL).unwrap();
        settled.await;
    }
    let away = away.finish();
    assert_eq!(away.code, 0, "{away}");
    let removed = daemon.run(&rm);
    assert_eq!(removed.code, 0, "{removed}");
}
