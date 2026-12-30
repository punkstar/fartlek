//! A runner of whose output the daemon missed a part (RUN-99), as a person meets it.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use fartlek_api::runners::v1::RunnerState;
use fartlek_core::pretend::Order;
use fartlek_core::runner::log::{FILES, file_name, header};
use insta::assert_snapshot;
use serde_json::Value;

use crate::harness::{Shown, SimulatedDaemon, give_order, read_log};
use crate::running::{LISTENING, wait_for, wait_for_state, wait_until};

const APP: &str = "pretend-person/app";

/// Leaves a log as the shim leaves it when its runner has printed five full files more, but with next
/// to nothing in them. A file is used again for the fifth one after it, so the shim goes on in the
/// newest of these, as it does after it has really printed that much. That the shim's own writer
/// leaves such a gap is tested in `fartlek-daemon`, with its files made small.
fn rotate_away(log: &Path) {
    let newest = 1 + FILES;
    for number in 2..=newest {
        let text = format!("{}1 F something else\n", header(number));
        fs::write(log.join(file_name(number)), text).expect("a log rotated");
    }
}

struct Machine {
    dir: tempfile::TempDir,
    daemon: SimulatedDaemon,
}

impl Machine {
    /// One whose runner `web` listens for jobs.
    async fn new() -> Self {
        let dir = tempfile::tempdir().expect("a directory");
        let daemon = SimulatedDaemon::start_in(dir.path());
        daemon.adopt_ci();
        let added = daemon.run(&["add", APP, "--name", "web"]);
        assert_eq!(added.code, 0, "{added}");
        wait_for(&daemon, LISTENING, 1).await;
        wait_for_state(&daemon, RunnerState::Idle).await;
        Self { dir, daemon }
    }

    fn log(&self) -> PathBuf {
        self.dir.path().join("state/data/logs/web")
    }

    /// Kills the daemon, has the runner start a job, loses the line that says so, and starts the next
    /// daemon.
    async fn miss_a_job(self) -> Self {
        let log = self.log();
        let Self { dir, daemon } = self;
        daemon.kill();
        let order = Order::StartJob("missed".to_owned());
        give_order(&dir.path().join("state/data/runners/web"), &order);
        let has_begun = async || read_log(&log).contains("Running job: missed");
        wait_until("running the job", has_begun).await;
        rotate_away(&log);
        let daemon = SimulatedDaemon::start_in(dir.path());
        wait_for_state(&daemon, RunnerState::Busy).await;
        Self { dir, daemon }
    }

    /// Keeps the log from being read: a link in the place of its file is not followed. Returns that
    /// place, and where the file is now.
    async fn hide_log(&self) -> [PathBuf; 2] {
        let (file, aside) = (self.log().join(file_name(1)), self.dir.path().join("aside"));
        fs::rename(&file, &aside).expect("a file moved");
        std::os::unix::fs::symlink(&aside, &file).expect("a link");
        wait_for_state(&self.daemon, RunnerState::Busy).await;
        [file, aside]
    }

    fn web(&self) -> Value {
        let shown = self.daemon.run(&["status", "web", "--json"]).stdout;
        let shown: Value = serde_json::from_str(&shown).expect("one JSON document");
        shown["runners"][0].clone()
    }

    fn jobs(&self) -> usize {
        let shown = self.daemon.run(&["jobs", "--json"]).stdout;
        let shown: Value = serde_json::from_str(&shown).expect("one JSON document");
        shown["jobs"].as_array().expect("jobs").len()
    }
}

/// How long ago something was depends on how quick this is.
fn without_times(shown: &Shown) -> String {
    let lines = shown.to_string();
    let lines = lines.lines().map(|line| {
        let line = match line.split_once(" for ") {
            Some((before, _)) if line.starts_with("State ") => format!("{before} for [TIME]"),
            _ => line.to_owned(),
        };
        match line.rsplit_once(", ") {
            Some((before, _)) if line.starts_with("Output ") => format!("{before}, [TIME] ago"),
            _ => line,
        }
    });
    lines.collect::<Vec<_>>().join("\n")
}

#[tokio::test]
async fn run_99_run_50_run_65_a_job_that_nobody_heard_start_is_not_cancelled() {
    let machine = Machine::new().await.miss_a_job().await;
    let daemon = &machine.daemon;
    let web = machine.web();
    assert_eq!((&web["state"], &web["job"]), (&"busy".into(), &Value::Null));
    assert_eq!(web["unsure_since"], web["since"]);
    assert!(web["unsure_since"].is_string(), "{web}");
    let status = daemon.run(&["status", "web"]);
    assert_snapshot!("status", without_times(&status));

    assert_snapshot!("rm", daemon.run(&["rm", "web", "--yes"]));
    let dry_run = |args: &[&str]| daemon.run(&[args, &["--dry-run"]].concat());
    assert_snapshot!("rm_now", dry_run(&["rm", "web", "--now"]));
    assert_snapshot!("stop", dry_run(&["stop", "web"]));

    let stopping = daemon.command(&["stop", "web"]).start();
    wait_for_state(daemon, RunnerState::Draining).await;
    assert_eq!(machine.web()["unsure_since"], web["unsure_since"]);
    let status = daemon.run(&["status", "web"]);
    assert_snapshot!("status_draining", without_times(&status));
    // Longer than a stop takes that waits for nothing.
    tokio::time::sleep(Duration::from_millis(500)).await;
    wait_for_state(daemon, RunnerState::Draining).await;

    let finish = fartlek_api::simulation::v1::tell_pretend_runner_request::Order::FinishJob(
        "Succeeded".to_owned(),
    );
    daemon.tell("web", finish).await;
    let stopped = stopping.finish();
    assert_eq!(stopped.code, 0, "{stopped}");
    assert_eq!(machine.web()["state"], "stopped");
    assert_eq!(machine.web()["unsure_since"], Value::Null);
    let log = daemon.runner_log("web");
    assert!(
        log.contains("Job missed completed with result: Succeeded"),
        "{log}"
    );
    assert_eq!(machine.jobs(), 0);
}

/// The fake GitHub forgets its runners with the daemon, so here the daemon goes on and the log cannot be
/// read.
#[tokio::test]
async fn run_99_run_65_run_94_with_now_it_is_stopped_before_github_forgets_it() {
    let machine = Machine::new().await;
    machine.hide_log().await;
    let removed = machine.daemon.run(&["rm", "web", "--now", "--yes"]);
    assert_eq!(removed.code, 0, "{removed}");
    assert!(removed.stderr.contains("stop the runner web"), "{removed}");
    assert_eq!(machine.jobs(), 0);
}

#[tokio::test]
async fn run_99_a_runner_whose_log_cannot_be_read_is_busy_until_it_can() {
    let machine = Machine::new().await;
    let daemon = &machine.daemon;
    let [file, aside] = machine.hide_log().await;
    assert!(machine.web()["unsure_since"].is_string());
    assert_eq!(daemon.run(&["rm", "web", "--yes"]).code, 7);
    let timed_out = daemon.run(&["stop", "web", "--timeout", "0s"]);
    assert_eq!(timed_out.code, 7, "{timed_out}");
    fs::rename(&aside, &file).unwrap();
    wait_for_state(daemon, RunnerState::Idle).await;
    assert_eq!(machine.web()["unsure_since"], Value::Null);
    assert_eq!(daemon.run(&["stop", "web"]).code, 0);
}
