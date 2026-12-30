//! What a simulated daemon does about a machine that was changed behind its back (RUN-40).

use std::fs;
use std::path::{Path, PathBuf};

use fartlek_api::runners::v1::RunnerState;
use fartlek_api::simulation::v1::simulation_service_client::SimulationServiceClient;
use fartlek_api::simulation::v1::tell_pretend_runner_request::Order;
use fartlek_api::simulation::v1::{RefuseToStop, RemovePretendServiceRequest};
use rustix::process::{Pid, Signal, kill_process_group};
use serde_json::Value;

use crate::harness::SimulatedDaemon;
use crate::running::{LISTENING, add_web, wait_for, wait_for_state, wait_until};

/// Nobody tells the daemon. It looks by itself, and the runner is a new process.
#[tokio::test]
async fn run_40_a_service_that_was_removed_behind_the_daemon_s_back_is_put_back() {
    let daemon = SimulatedDaemon::start_with_account();
    add_web(&daemon).await;
    wait_for_state(&daemon, RunnerState::Idle).await;
    daemon.remove_service("web").await;
    let log = daemon.runner_log("web");
    assert!(log.contains("Exiting runner...\n"), "{log}");
    wait_for(&daemon, LISTENING, 2).await;
    wait_for_state(&daemon, RunnerState::Idle).await;
    assert!(daemon.dir().join("services/web.json").exists());
}

/// As after a power cut and somebody's tidying: a runner without a service, a service without a
/// runner, and a directory without one.
#[tokio::test]
async fn dmn_7_run_40_run_43_run_46_a_daemon_that_starts_makes_the_machine_match_the_store() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = SimulatedDaemon::start_in(dir.path());
    daemon.adopt_ci();
    add_web(&daemon).await;
    wait_for_state(&daemon, RunnerState::Idle).await;
    daemon.end(Signal::KILL);

    let services = dir.path().join("services");
    let record = fs::read(services.join("web.json")).unwrap();
    let mut record: Value = serde_json::from_slice(&record).unwrap();
    let process = i32::try_from(record["process"].as_i64().unwrap()).unwrap();
    kill_process_group(Pid::from_raw(process).unwrap(), Signal::KILL).unwrap();
    fs::remove_file(services.join("web.json")).unwrap();
    record["process"] = Value::Null;
    let ghost = services.join("ghost.json");
    fs::write(&ghost, record.to_string()).unwrap();
    let left = dir.path().join("state/data/runners/left");
    fs::create_dir(&left).unwrap();
    fs::write(left.join("work"), "").unwrap();

    let daemon = SimulatedDaemon::start_in(dir.path());
    wait_for(&daemon, LISTENING, 2).await;
    wait_for_state(&daemon, RunnerState::Idle).await;
    wait_until("removing the service", async || !ghost.exists()).await;
    let said = async || daemon.log().contains("A directory belongs to no runner.");
    wait_until("the directory being said", said).await;
    assert!(left.join("work").exists());
}

/// The daemon has lost its database, and somebody has put work in what was a runner's directory. It
/// is still there after everything that a person can do with the runner's name.
#[tokio::test]
async fn run_46_run_48_what_is_in_a_directory_of_no_runner_outlives_its_name() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = SimulatedDaemon::start_in(dir.path());
    daemon.adopt_ci();
    let add = [
        "add",
        "pretend-person/app",
        "--name",
        "web",
        "--stopped",
        "--replace",
        "--yes",
    ];
    let added = daemon.run(&add);
    assert_eq!(added.code, 0, "{added}");
    daemon.kill();
    let state = dir.path().join("state");
    for file in ["store.db", "store.db-wal", "store.db-shm"] {
        // The last two are there only sometimes.
        let _ = fs::remove_file(state.join(file));
    }
    assert!(!state.join("store.db").exists());
    let runners = state.join("data/runners");
    let web = runners.join("web");
    fs::write(web.join("work"), "a week of it").unwrap();
    fs::create_dir(runners.join("Not a runner")).unwrap();
    let before = files_in(&runners);

    // Each time the daemon starts, it says so once, and only of the one that could be a runner's.
    for _ in 0..2 {
        let daemon = SimulatedDaemon::start_in(dir.path());
        const SAID: &str = "A directory belongs to no runner.";
        let once = async || daemon.log().contains(SAID);
        wait_until("the directory being said", once).await;
        // This makes it look again, and answers when it has.
        for _ in 0..2 {
            daemon.set_user("somebody", false, false).await;
        }
        let log = daemon.log();
        let said: Vec<_> = log.lines().filter(|line| line.contains(SAID)).collect();
        assert_eq!(said.len(), 1, "{log}");
        assert!(said[0].contains("data/runners/web"), "{log}");
        daemon.end(Signal::TERM);
    }

    let daemon = SimulatedDaemon::start_in(dir.path());
    daemon.adopt_ci();
    let refused = daemon.run(&add);
    assert_eq!(refused.code, 2, "{refused}");
    assert!(refused.stderr.contains(web.to_str().unwrap()), "{refused}");
    assert!(
        refused.stderr.contains("Move or delete it first"),
        "{refused}"
    );
    for command in [
        &["repair", "web", "--yes"][..],
        &["rm", "web", "--yes"],
        &["rm", "web", "--local", "--yes"],
    ] {
        let shown = daemon.run(command);
        assert_eq!(shown.code, 6, "there is no such runner: {shown}");
    }
    let shown = daemon.run(&["ls", "--json"]);
    let shown: Value = serde_json::from_str(&shown.stdout).unwrap();
    assert_eq!(shown["runners"], serde_json::json!([]));
    assert_eq!(files_in(&runners), before);
    assert!(runners.join("Not a runner").exists());

    fs::rename(&web, dir.path().join("moved")).unwrap();
    let added = daemon.run(&add);
    assert_eq!(added.code, 0, "{added}");
}

fn files_in(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut found = vec![];
    for entry in fs::read_dir(dir).expect("a directory") {
        let path = entry.expect("a file").path();
        match path.is_dir() {
            true => found.extend(files_in(&path)),
            false => found.push((path.clone(), fs::read(&path).expect("its content"))),
        }
    }
    found.sort();
    found
}

/// The first look has to stop a service that no runner has, and whose process does not want to end.
/// It gets 30 seconds. The daemon answers meanwhile.
#[tokio::test]
async fn dmn_7_a_daemon_that_starts_answers_while_it_reconciles() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = SimulatedDaemon::start_in(dir.path());
    daemon.adopt_ci();
    add_web(&daemon).await;
    daemon
        .tell("web", Order::RefuseToStop(RefuseToStop {}))
        .await;
    daemon.end(Signal::KILL);
    let services = dir.path().join("services");
    let ghost = services.join("ghost.json");
    fs::rename(services.join("web.json"), &ghost).unwrap();
    fs::rename(services.join("web.lock"), services.join("ghost.lock")).unwrap();

    let daemon = SimulatedDaemon::start_in(dir.path());
    let asked_to_stop = "It was told to refuse to stop.";
    wait_for(&daemon, asked_to_stop, 1).await;
    let shown = daemon.run(&["ls"]);
    assert_eq!(shown.code, 0, "{shown}");
    assert!(ghost.exists(), "it had finished before it was asked");
    // Then it goes on with the rest.
    daemon.tell("web", Order::End(0)).await;
    wait_for(&daemon, LISTENING, 2).await;
    assert!(!ghost.exists());
}

#[tokio::test]
async fn dmn_31_only_a_service_that_is_there_can_be_removed() {
    let daemon = SimulatedDaemon::start_with_runners();
    let mut client = SimulationServiceClient::new(daemon.connect().await);
    // The second one is only a record.
    for name in ["absent", "web"] {
        let name = name.to_owned();
        let request = RemovePretendServiceRequest { name };
        client.remove_pretend_service(request).await.unwrap_err();
    }
}
