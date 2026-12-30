//! What a simulated daemon does about a machine that was changed behind its back (RUN-40).

use std::fs;

use fartlek_api::runners::v1::RunnerState;
use fartlek_api::simulation::v1::RemovePretendServiceRequest;
use fartlek_api::simulation::v1::simulation_service_client::SimulationServiceClient;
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
async fn dmn_7_run_40_run_43_a_daemon_that_starts_makes_the_machine_match_the_store() {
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
