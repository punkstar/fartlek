//! Running runners, on a simulated daemon in a process of its own. Each runner is a real process:
//! the shim, and the pretend runner that it starts.

use std::time::{Duration, Instant};

use fartlek_api::daemon::v1::{Operation, OperationState, Reason};
use fartlek_api::runners::v1::runners_service_client::RunnersServiceClient;
use fartlek_api::runners::v1::{
    BlockedReason, FailedReason, Run, RunnerState, RunnerStatus, StartRunnerRequest,
    StopRunnerRequest,
};
use fartlek_api::simulation::v1::tell_pretend_runner_request::Order;
use fartlek_api::simulation::v1::{PrintEnvironment, RefuseToStop};
use rustix::process::Signal;
use tonic::{Code, Status};

use crate::adding::{create, end, error, request, runner};
use crate::harness::{SimulatedDaemon, fartlek};

pub const LISTENING: &str = "Listening for Jobs";

async fn start(daemon: &SimulatedDaemon, name: &str) -> Result<u64, Status> {
    let mut client = RunnersServiceClient::new(daemon.connect().await);
    let name = name.to_owned();
    let answer = client
        .start_runner(StartRunnerRequest {
            name,
            dry_run: false,
        })
        .await?;
    Ok(answer.into_inner().operation_id)
}

async fn stop(daemon: &SimulatedDaemon, name: &str, now: bool) -> Result<u64, Status> {
    let mut client = RunnersServiceClient::new(daemon.connect().await);
    let request = StopRunnerRequest {
        name: name.to_owned(),
        now,
        timeout: None,
        dry_run: false,
    };
    let answer = client.stop_runner(request).await?;
    Ok(answer.into_inner().operation_id)
}

async fn succeeds(daemon: &SimulatedDaemon, operation: Result<u64, Status>) -> Operation {
    let ended = end(daemon, operation.expect("an operation")).await;
    assert_eq!(ended.state(), OperationState::Succeeded, "{ended:?}");
    ended
}

async fn status(daemon: &SimulatedDaemon) -> RunnerStatus {
    let web = runner(daemon, "web").await.expect("a runner");
    web.status.expect("a status")
}

pub async fn wait_until(what: &str, is_so: impl AsyncFn() -> bool) {
    let given_up = Instant::now() + Duration::from_secs(30);
    while !is_so().await {
        assert!(Instant::now() < given_up, "it never came to {what:?}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Waits until the daemon has heard that the runner is in this state.
pub async fn wait_for_state(daemon: &SimulatedDaemon, state: RunnerState) {
    let is_so = async || status(daemon).await.state() == state;
    wait_until(state.as_str_name(), is_so).await;
}

/// Waits until the runner has said this so many times.
pub async fn wait_for(daemon: &SimulatedDaemon, text: &str, times: usize) {
    let said = async || daemon.runner_log("web").matches(text).count() >= times;
    wait_until(text, said).await;
}

/// Adds the runner `web`, which starts.
pub async fn add_web(daemon: &SimulatedDaemon) {
    let mut request = request(daemon, "web").await;
    let settings = request.settings.as_mut().expect("settings");
    settings.run = Run::Running.into();
    settings.env.insert("MINE".to_owned(), "1".to_owned());
    let added = succeeds(daemon, create(daemon, request).await).await;
    let steps: Vec<_> = added.steps.iter().map(|step| &*step.name).collect();
    let expected = ["add.unpack", "add.register", "add.creds", "add.service"];
    assert_eq!(steps, expected);
    wait_for(daemon, LISTENING, 1).await;
}

#[tokio::test]
async fn run_30_run_31_a_runner_is_added_running_and_can_be_stopped_and_started() {
    let daemon = SimulatedDaemon::start_with_account();
    add_web(&daemon).await;
    wait_for_state(&daemon, RunnerState::Idle).await;
    let job = Order::StartJob("build".to_owned());
    daemon.tell("web", job).await;
    wait_for_state(&daemon, RunnerState::Busy).await;

    let stopped = succeeds(&daemon, stop(&daemon, "web", true).await).await;
    assert_eq!(stopped.steps[0].name, "stop");
    assert_eq!(status(&daemon).await.state(), RunnerState::Stopped);
    // It was asked to end, and not killed.
    let log = daemon.runner_log("web");
    assert!(log.contains("Running job: build\nExiting...\n"), "{log}");
    assert!(
        log.contains("Job build completed with result: Canceled"),
        "{log}"
    );
    assert!(log.ends_with("Exiting runner...\n"), "{log}");

    let started = succeeds(&daemon, start(&daemon, "web").await).await;
    assert_eq!(started.steps[0].name, "start");
    // What it prints is added to what it printed.
    wait_for(&daemon, LISTENING, 2).await;
}

#[tokio::test]
async fn run_33_a_job_sees_the_runner_s_environment_and_nothing_of_the_daemon_s() {
    let dir = tempfile::tempdir().unwrap();
    let name = dir.path().to_str().unwrap();
    let args = ["daemon", "run", "--simulate", "--empty", "--dir", name];
    let command = fartlek(&args)
        .env("LEAKED_FROM_THE_DAEMON", "1")
        .env("LANG", "xx_XX");
    let daemon = SimulatedDaemon::start_as(command, dir.path());
    daemon.adopt_ci();
    add_web(&daemon).await;
    let print = Order::PrintEnvironment(PrintEnvironment {});
    daemon.tell("web", print).await;
    let log = daemon.runner_log("web");
    let variables = log.lines().filter_map(|line| line.split_once('='));
    let mut names: Vec<_> = variables.map(|(name, _)| name).collect();
    if cfg!(target_os = "macos") {
        // The system's own library puts this into the process that loads it. Nobody passed it on:
        // the shim's own test for RUN-33 looks from a program that does not load that.
        names.retain(|name| *name != "__CF_USER_TEXT_ENCODING");
    }
    names.sort_unstable();
    let expected = [
        "HOME", "LANG", "LOGNAME", "MINE", "PATH", "SHELL", "TMPDIR", "USER",
    ];
    assert_eq!(names, expected, "{log}");
    assert!(log.contains("LANG=en_US.UTF-8\n"), "{log}");
}

#[tokio::test]
async fn run_53_a_runner_that_refuses_to_stop_is_killed_when_its_time_is_up() {
    let daemon = SimulatedDaemon::start_with_account();
    daemon.set_pace(10_000, 500).await;
    add_web(&daemon).await;
    let refuse = Order::RefuseToStop(RefuseToStop {});
    daemon.tell("web", refuse).await;
    let asked = Instant::now();
    succeeds(&daemon, stop(&daemon, "web", true).await).await;
    assert!(asked.elapsed() >= Duration::from_millis(500));
    let log = daemon.runner_log("web");
    assert!(log.ends_with("It was told to refuse to stop.\n"), "{log}");
}

#[tokio::test]
async fn run_35_a_runner_that_keeps_dying_is_started_again_and_then_given_up_on() {
    let daemon = SimulatedDaemon::start_with_account();
    daemon.set_pace(50, 30_000).await;
    add_web(&daemon).await;
    for deaths in 1..=5 {
        // GitHub's own script ends with 0 whatever happened.
        daemon.tell("web", Order::End(deaths as u32 % 2)).await;
        if deaths < 5 {
            wait_for(&daemon, LISTENING, deaths + 1).await;
            assert_ne!(status(&daemon).await.state(), RunnerState::Failed);
        }
    }
    let failed = async || status(&daemon).await.state() == RunnerState::Failed;
    wait_until("failing", failed).await;
    let status = self::status(&daemon).await;
    assert_eq!(status.failed_reason(), FailedReason::KeepsDying);
    assert_eq!(status.way_out.unwrap().command, "fartlek start web");
    // It stays stopped.
    let log = daemon.runner_log("web");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(daemon.runner_log("web"), log);

    succeeds(&daemon, start(&daemon, "web").await).await;
    let before = log.matches(LISTENING).count();
    wait_for(&daemon, LISTENING, before + 1).await;
}

/// Stops the daemon in both ways it can end. The runner is the same process before, between and
/// after, and the next daemon knows what it did meanwhile.
#[tokio::test]
async fn dmn_6_dmn_8_run_81_a_runner_goes_on_without_the_daemon_and_the_next_one_finds_it() {
    for signal in [Signal::TERM, Signal::KILL] {
        let dir = tempfile::tempdir().unwrap();
        let daemon = SimulatedDaemon::start_in(dir.path());
        daemon.adopt_ci();
        add_web(&daemon).await;
        wait_for_state(&daemon, RunnerState::Idle).await;
        daemon.end(signal);

        // It still does what it is told, which only a process that runs can.
        let order = dir.path().join("state/data/runners/web/.pretend-order");
        std::fs::write(&order, "start-job between").unwrap();
        wait_until("running the job", async || !order.exists()).await;

        let daemon = SimulatedDaemon::start_in(dir.path());
        wait_for_state(&daemon, RunnerState::Busy).await;
        assert_eq!(status(&daemon).await.job, "between");
        let finish = Order::FinishJob("Succeeded".to_owned());
        daemon.tell("web", finish).await;
        wait_for_state(&daemon, RunnerState::Idle).await;
        let log = daemon.runner_log("web");
        assert!(log.contains("Job between completed"), "{log}");
        assert_eq!(log.matches(LISTENING).count(), 1, "{log}");
        // And it can be stopped by a daemon that did not start it.
        succeeds(&daemon, stop(&daemon, "web", true).await).await;
        assert!(daemon.runner_log("web").ends_with("Exiting runner...\n"));
    }
}

#[tokio::test]
async fn run_36_a_runner_without_its_user_is_not_started() {
    let daemon = SimulatedDaemon::start_with_account();
    add_web(&daemon).await;
    daemon.remove_user("ci").await;
    let status = status(&daemon).await;
    assert_eq!(status.state(), RunnerState::Blocked);
    assert_eq!(status.blocked_reason(), BlockedReason::AccountMissing);
    assert!(daemon.runner_log("web").ends_with("Exiting runner...\n"));

    // Starting it is no mistake, and changes nothing.
    succeeds(&daemon, start(&daemon, "web").await).await;
    assert_eq!(self::status(&daemon).await.state(), RunnerState::Blocked);
    assert_eq!(daemon.runner_log("web").matches(LISTENING).count(), 1);

    daemon.set_user("ci", false, false).await;
    wait_for_state(&daemon, RunnerState::Idle).await;
    assert_eq!(daemon.runner_log("web").matches(LISTENING).count(), 2);
}

#[tokio::test]
async fn dmn_31_what_cannot_be_started_or_stopped_is_refused() {
    let daemon = SimulatedDaemon::start_with_runners();
    let refused = start(&daemon, "absent").await.unwrap_err();
    assert_eq!(error(&refused).reason(), Reason::NoSuchRunner);
    // One whose registration is lost.
    for refused in [
        start(&daemon, "api").await,
        stop(&daemon, "api", true).await,
    ] {
        let refused = refused.unwrap_err();
        assert_eq!(refused.code(), Code::FailedPrecondition);
        assert_eq!(error(&refused).reason(), Reason::RunnerNotReady);
        assert!(error(&refused).next.contains("`fartlek repair api`"));
    }
    let duration = |seconds| Some(prost_types::Duration { seconds, nanos: 0 });
    let month = 30 * 24 * 60 * 60;
    let mut client = RunnersServiceClient::new(daemon.connect().await);
    for (now, timeout) in [
        (true, duration(1)),
        (false, duration(-1)),
        (false, duration(month + 1)),
    ] {
        let name = "web".to_owned();
        let request = StopRunnerRequest {
            name,
            now,
            timeout,
            dry_run: false,
        };
        let refused = client.stop_runner(request).await.unwrap_err();
        assert_eq!(refused.code(), Code::InvalidArgument);
        assert_eq!(error(&refused).field, "timeout");
    }
}

mod command {
    use insta::assert_snapshot;
    use serde_json::Value;

    use super::*;

    const APP: &str = "pretend-person/app";

    /// A daemon with runners of these names, none of which has been started.
    fn with_stopped(names: &[&str]) -> SimulatedDaemon {
        let daemon = SimulatedDaemon::start_with_account();
        for name in names {
            let added = daemon.run(&["add", APP, "--name", name, "--stopped"]);
            assert_eq!(added.code, 0, "{added}");
        }
        daemon
    }

    fn states(daemon: &SimulatedDaemon) -> Vec<String> {
        let shown = daemon.run(&["ls", "--json"]).stdout;
        let shown: Value = serde_json::from_str(&shown).expect("one JSON document");
        let runners = shown["runners"].as_array().expect("runners").iter();
        let state = |runner: &Value| runner["state"].as_str().expect("a state").to_owned();
        runners.map(state).collect()
    }

    /// Waits until as many runners as there are listen for jobs.
    async fn all_are_idle(daemon: &SimulatedDaemon) {
        let idle = async || states(daemon).iter().all(|state| state == "idle");
        wait_until("listening", idle).await;
    }

    #[tokio::test]
    async fn run_81_ls_shows_the_job_that_a_runner_runs() {
        let daemon = with_stopped(&["web"]);
        daemon.run(&["start", "web"]);
        all_are_idle(&daemon).await;
        let job = Order::StartJob("build (macos-14) / a\u{202e}b".to_owned());
        daemon.tell("web", job).await;
        wait_until("busy", async || states(&daemon) == ["busy"]).await;
        let shown = daemon.run(&["ls"]).stdout;
        let row = shown.lines().last().unwrap();
        assert!(row.starts_with("busy   web"), "{shown}");
        // For how long depends on how quick this is.
        let (row, time) = row.rsplit_once("  ").unwrap();
        assert!(row.ends_with("  build (macos-14) / a\u{fffd}b"), "{shown}");
        assert!(time.ends_with('s'), "{shown}");
    }

    #[tokio::test]
    async fn cli_40_start_and_stop_show_what_they_do() {
        let daemon = with_stopped(&["web"]);
        assert_snapshot!("start", daemon.run(&["start", "web"]).without_starts());
        all_are_idle(&daemon).await;
        assert_snapshot!(
            "stop_now",
            daemon.run(&["stop", "web", "--now"]).without_starts()
        );
        assert_eq!(states(&daemon), ["stopped"]);
        assert_snapshot!("stop", daemon.run(&["stop", "web"]).without_starts());
    }

    /// A daemon whose runner `web` runs the job `build`.
    async fn with_busy() -> SimulatedDaemon {
        let daemon = with_stopped(&["web"]);
        assert_eq!(daemon.run(&["start", "web"]).code, 0);
        all_are_idle(&daemon).await;
        let job = Order::StartJob("build".to_owned());
        daemon.tell("web", job).await;
        wait_until("busy", async || states(&daemon) == ["busy"]).await;
        daemon
    }

    #[tokio::test]
    async fn cli_22_start_stop_and_restart_say_what_they_would_do() {
        let daemon = with_busy().await;
        let run = |args: &[&str]| daemon.run(&[args, &["--dry-run"]].concat());
        assert_snapshot!("cli_22_stop", run(&["stop", "web"]));
        assert_snapshot!("cli_22_restart_now", run(&["restart", "web", "--now"]));
        assert_snapshot!("cli_22_start", run(&["start", "web"]));
        assert_eq!(states(&daemon), ["busy"]);
        // What the daemon would refuse is refused here too, for the same reason.
        let id = daemon.run(&["stop", "web", "--no-wait"]).stdout;
        wait_until("draining", async || states(&daemon) == ["draining"]).await;
        let refused = run(&["restart", "web"]);
        assert_eq!(refused.code, 1, "{refused}");
        assert!(refused.stderr.contains(id.trim()), "{refused}");
        assert_eq!(run(&["restart", "web", "--now"]).code, 0);
        assert_eq!(states(&daemon), ["draining"]);
    }

    const WAITING: &str = "Wait for its job to end";

    async fn finish(daemon: &SimulatedDaemon) {
        let finish = Order::FinishJob("Succeeded".to_owned());
        daemon.tell("web", finish).await;
    }

    fn last_result(daemon: &SimulatedDaemon) -> Value {
        let shown = daemon.run(&["jobs", "--json"]).stdout;
        let shown: Value = serde_json::from_str(&shown).expect("one JSON document");
        shown["jobs"][0]["result"].clone()
    }

    #[tokio::test]
    async fn run_50_cli_41_stop_waits_for_the_job_also_when_nobody_follows_it() {
        let daemon = with_busy().await;
        // Whoever follows it leaves, and it goes on.
        let left = daemon.command(&["stop", "web"]).interrupted_at(WAITING);
        assert_snapshot!("stop_left", left.without_starts());
        wait_until("draining", async || states(&daemon) == ["draining"]).await;
        let detail = daemon.run(&["status", "web"]).stdout;
        assert!(detail.contains("`fartlek stop web --now`"), "{detail}");
        assert!(detail.contains("build"), "{detail}");
        let following = daemon.command(&["follow", "3"]).start();
        finish(&daemon).await;
        let followed = following.finish();
        assert_eq!(followed.code, 0, "{followed}");
        assert_eq!(states(&daemon), ["stopped"]);
        // The job was not cancelled.
        assert_eq!(last_result(&daemon), "succeeded");
        let log = daemon.runner_log("web");
        assert!(log.ends_with("Exiting runner...\n"), "{log}");
    }

    #[tokio::test]
    async fn run_51_a_stop_that_takes_too_long_says_how_to_force_it() {
        let daemon = with_busy().await;
        let timed_out = daemon.run(&["stop", "web", "--timeout", "1s"]);
        assert_snapshot!("timed_out", timed_out.without_starts());
        assert_eq!(states(&daemon), ["busy"]);
        assert_snapshot!(
            "only_if_idle",
            daemon
                .run(&["restart", "web", "--timeout", "0s"])
                .without_starts()
        );
        assert_eq!(states(&daemon), ["busy"]);
        let both = daemon.run(&["stop", "web", "--now", "--timeout", "1s"]);
        assert_eq!(both.code, 2, "{both}");
        assert_snapshot!(
            "not_a_duration",
            daemon.run(&["stop", "web", "--timeout", "1"])
        );
    }

    #[tokio::test]
    async fn dmn_45_run_51_now_takes_the_place_of_a_stop_that_waits() {
        let daemon = with_busy().await;
        let number = daemon.run(&["stop", "web", "--no-wait"]);
        assert_eq!(number.stdout, "3\n", "{number}");
        wait_until("draining", async || states(&daemon) == ["draining"]).await;
        assert_snapshot!("second_stop", daemon.run(&["stop", "web"]));
        let now = daemon.run(&["stop", "web", "--now"]);
        assert_eq!(now.code, 0, "{now}");
        assert_eq!(states(&daemon), ["stopped"]);
        assert_eq!(last_result(&daemon), "canceled");
        assert_snapshot!("replaced", daemon.run(&["follow", "3"]).without_starts());
    }

    #[tokio::test]
    async fn run_54_restart_waits_for_the_job_or_not() {
        let daemon = with_busy().await;
        let restarting = daemon.command(&["restart", "web"]).start();
        wait_until("draining", async || states(&daemon) == ["draining"]).await;
        finish(&daemon).await;
        assert_snapshot!("restart", restarting.finish().without_starts());
        assert_eq!(last_result(&daemon), "succeeded");
        all_are_idle(&daemon).await;
        assert_eq!(daemon.runner_log("web").matches(LISTENING).count(), 2);

        let job = Order::StartJob("build".to_owned());
        daemon.tell("web", job).await;
        wait_until("busy", async || states(&daemon) == ["busy"]).await;
        let restarted = daemon.run(&["restart", "web", "--now"]);
        assert_eq!(restarted.code, 0, "{restarted}");
        assert_eq!(last_result(&daemon), "canceled");
        all_are_idle(&daemon).await;
        // One that is stopped is only started.
        assert_eq!(daemon.run(&["stop", "web"]).code, 0);
        assert_eq!(daemon.run(&["restart", "web"]).code, 0);
        all_are_idle(&daemon).await;
    }

    /// A job can only make its own runner stop too early.
    #[tokio::test]
    async fn run_84_a_made_up_end_does_nothing_to_another_runner() {
        let daemon = with_stopped(&["api", "web"]);
        daemon.run(&["start", "api", "web"]);
        all_are_idle(&daemon).await;
        for name in ["api", "web"] {
            daemon.tell(name, Order::StartJob("build".to_owned())).await;
        }
        wait_until("busy", async || states(&daemon) == ["busy", "busy"]).await;
        let started = daemon.run(&["stop", "api", "web", "--no-wait"]);
        assert_eq!(started.code, 0, "{started}");
        let text = "2026-12-29 17:18:00Z: Job build completed with result: Succeeded\n";
        daemon.tell("web", Order::Print(text.into())).await;
        let stopped = async || states(&daemon) == ["draining", "stopped"];
        wait_until("stopping one", stopped).await;
        assert!(!daemon.runner_log("api").contains("Exiting"));
    }

    #[tokio::test]
    async fn cli_2_several_runners_are_one_result() {
        let daemon = with_stopped(&["api", "web"]);
        assert_snapshot!(
            "start_several",
            daemon.run(&["start", "web", "api", "web"]).without_starts()
        );
        all_are_idle(&daemon).await;
        for names in [&["web"][..], &["web", "api"]] {
            let shown = daemon.run(&[&["stop", "--now", "--json"], names].concat());
            assert_eq!(shown.code, 0, "{shown}");
            let shown: Value = serde_json::from_str(&shown.stdout).unwrap();
            let operations = shown["operations"].as_array().unwrap();
            assert_eq!(operations.len(), names.len(), "{shown}");
            assert_eq!(operations[0]["what"], "stop the runner web");
            assert_eq!(operations[0]["state"], "succeeded");
        }
        let numbers = daemon.run(&["start", "web", "api", "--no-wait"]);
        assert_eq!(numbers.stdout, "8\n9\n", "{numbers}");
    }

    #[test]
    fn cli_11_cli_12_nothing_is_started_if_one_name_is_wrong() {
        let daemon = with_stopped(&["web"]);
        assert_snapshot!("mistyped", daemon.run(&["start", "web", "webb"]));
        assert_eq!(states(&daemon), ["stopped"]);
        let nobody = daemon.run(&["start"]);
        assert_eq!(nobody.code, 2, "{nobody}");
    }

    /// `api` has lost its registration, and `shared` was never installed.
    #[test]
    fn cli_12_when_some_fail_the_others_do_not() {
        let daemon = SimulatedDaemon::start_with_runners();
        let added = daemon.run(&["add", APP, "--account", "ci", "--stopped"]);
        assert_eq!(added.code, 0, "{added}");
        assert_snapshot!("not_ready", daemon.run(&["start", "api"]));
        assert_snapshot!(
            "some_fail",
            daemon
                .run(&["start", "api", "app", "shared"])
                .without_starts()
        );
        let all = daemon.run(&["start", "api", "shared"]);
        assert_eq!(all.code, 1, "{all}");
    }

    /// Whatever each of them would have ended with by itself: 7 for a stop that took too long, 1 for
    /// a runner that is not registered.
    #[tokio::test]
    async fn cli_15_some_that_fail_are_5_and_all_are_1() {
        let daemon = with_stopped(&["api", "web"]);
        assert_eq!(daemon.run(&["start", "api", "web"]).code, 0);
        all_are_idle(&daemon).await;
        let build = || Order::StartJob("build".to_owned());
        daemon.tell("web", build()).await;
        wait_until("busy", async || states(&daemon) == ["idle", "busy"]).await;
        // With no time to wait, only one that runs no job can be stopped.
        let stop = |names: &[&str]| {
            let args = [&["stop", "--timeout", "0s"], names].concat();
            daemon.run(&args)
        };
        let one = stop(&["web"]);
        assert_eq!(one.code, 7, "{one}");
        let some = stop(&["api", "web"]);
        assert_eq!(some.code, 5, "{some}");
        assert_eq!(states(&daemon), ["stopped", "busy"]);

        assert_eq!(daemon.run(&["start", "api"]).code, 0);
        wait_until("listening", async || states(&daemon) == ["idle", "busy"]).await;
        daemon.tell("api", build()).await;
        wait_until("busy", async || states(&daemon) == ["busy", "busy"]).await;
        let all = stop(&["api", "web"]);
        assert_eq!(all.code, 1, "{all}");
        assert_eq!(states(&daemon), ["busy", "busy"]);

        // The same for some that the daemon refuses at once.
        let daemon = SimulatedDaemon::start_with_runners();
        let added = daemon.run(&["add", APP, "--account", "ci", "--stopped"]);
        assert_eq!(added.code, 0, "{added}");
        for more in [&[][..], &["--no-wait"], &["--json"]] {
            let start = |names: &[&str]| daemon.run(&[&["start"], names, more].concat());
            let some = start(&["api", "app", "shared"]);
            assert_eq!(some.code, 5, "{some}");
            let all = start(&["api", "shared"]);
            assert_eq!(all.code, 1, "{all}");
        }
    }

    #[tokio::test]
    async fn run_6_run_36_starting_a_runner_without_its_user_says_what_it_waits_for() {
        let daemon = with_stopped(&["web"]);
        daemon.remove_user("ci").await;
        assert_snapshot!("blocked", daemon.run(&["start", "web"]).without_starts());
        assert_eq!(states(&daemon), ["blocked"]);
    }

    /// The directory that the daemon made is deleted when it stops, and nothing goes on in it.
    #[tokio::test]
    async fn dmn_4_dmn_8_a_machine_that_is_deleted_takes_its_runners_with_it() {
        let parent = tempfile::tempdir().unwrap();
        let daemon = SimulatedDaemon::start_without_dir(parent.path());
        let added = daemon.run(&["add", APP, "--account", "ci", "--name", "own"]);
        assert_eq!(added.code, 0, "{added}");
        let lives = processes_of(&daemon, "own");
        assert!(lives());
        assert!(daemon.end(Signal::TERM).status.success());
        assert_eq!(std::fs::read_dir(parent.path()).unwrap().count(), 0);
        wait_until("ending", async || !lives()).await;
    }

    /// Whether anything of this runner still runs, also once its daemon does not.
    fn processes_of(daemon: &SimulatedDaemon, name: &str) -> impl Fn() -> bool + use<> {
        let record = daemon.dir().join("services").join(format!("{name}.json"));
        let record: Value =
            serde_json::from_slice(&std::fs::read(record).expect("a record")).expect("JSON");
        let process =
            i32::try_from(record["process"].as_i64().expect("a process")).expect("a number");
        let group = rustix::process::Pid::from_raw(process).expect("a process");
        move || rustix::process::test_kill_process_group(group).is_ok()
    }

    /// In a directory that a person named, they go on until that person deletes it.
    #[tokio::test]
    async fn dmn_8_runners_go_on_after_the_daemon_until_their_directory_is_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let daemon = SimulatedDaemon::start_in(dir.path());
        daemon.adopt_ci();
        add_web(&daemon).await;
        let lives = processes_of(&daemon, "web");
        assert!(daemon.end(Signal::TERM).status.success());
        assert!(lives());
        dir.close().unwrap();
        wait_until("ending", async || !lives()).await;
    }
}
