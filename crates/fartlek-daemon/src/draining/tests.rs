//! What a drain does is in `running.rs`, beside the other steps. The runner here has a log and a
//! service, and no process.

use fartlek_core::operation::{Failure, Operation, OperationState, Reason, StepState};
use fartlek_core::runner::{EnvName, JobResult, Run, State};
use fartlek_platform::fake::When as At;

use super::*;
use crate::adding::tests::web;
use crate::listening::tests::{Heard, busy, ended, heard, line, started};
use crate::problem::Problem;
use crate::running::tests::after_job;
use crate::running::{Change, When};

const HOUR: Duration = Duration::from_secs(3600);

fn draining(job: &str) -> State {
    State::Draining {
        job: Some(job.to_owned()),
    }
}

/// A runner that runs the job `a`.
async fn busy_runner() -> Heard {
    let mut web = heard().await;
    let state = web.hear(line("Listening for Jobs") + &started("a")).await;
    assert_eq!(state, busy("a"));
    web
}

impl Heard {
    async fn begin(&self, change: Change) -> u64 {
        self.daemon.change(change).await.unwrap()
    }

    fn state(&self) -> State {
        self.daemon.runner().state().clone()
    }

    async fn wait_for(&self, state: State) {
        let reached = async {
            while self.state() != state {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let reached = tokio::time::timeout(Duration::from_secs(20), reached).await;
        assert!(reached.is_ok(), "{:?} never became {state:?}", self.state());
    }

    fn operation(&self, id: u64) -> Operation {
        let operations = self.daemon.operations.hub().subscribe().operations;
        let operation = operations.iter().find(|operation| operation.id == id);
        Operation::clone(operation.unwrap())
    }

    /// Whether the service has a process still, and is meant to.
    async fn runs(&self) -> bool {
        let runs = self.machine.runs().await;
        let wanted = self.daemon.runner().settings.run == Run::Running;
        assert_eq!(runs, wanted);
        runs
    }
}

fn failure(ended: Operation) -> Failure {
    assert_eq!(ended.state, OperationState::Failed);
    ended.failure.unwrap()
}

#[tokio::test]
async fn run_50_a_runner_is_stopped_when_its_job_ends_and_drains_until_then() {
    let mut web = busy_runner().await;
    let id = web.begin(Change::Stop(after_job(HOUR))).await;
    web.wait_for(draining("a")).await;
    tokio::time::sleep(DRAIN_LOOKS_EVERY * 2).await;
    assert!(web.runs().await);
    assert_eq!(web.state(), draining("a"));

    web.print(ended("a"));
    let ended = web.daemon.end(id).await;
    assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
    let steps: Vec<_> = ended.steps.iter().map(|step| &*step.name).collect();
    assert_eq!(steps, ["drain", "stop"]);
    assert_eq!(web.state(), State::Stopped);
    assert!(!web.runs().await);
    let succeeded = ("a".to_owned(), Some(JobResult::Succeeded));
    assert_eq!(web.jobs().await, [succeeded]);
}

/// Whatever nobody could read may have been the start of a job.
#[tokio::test]
async fn run_99_run_50_a_runner_that_may_run_a_job_is_waited_for() {
    let hidden = |web: &Heard| {
        let file = web.machine.log_dir().join("runner.1.log");
        (file.clone(), file.with_extension("aside"))
    };
    let mut web = heard().await;
    web.hear(line("Listening for Jobs")).await;
    let (file, aside) = hidden(&web);
    std::fs::rename(&file, &aside).unwrap();
    std::os::unix::fs::symlink("/dev/zero", &file).unwrap();
    let id = web.begin(Change::Stop(after_job(HOUR))).await;
    let unsure = State::Draining { job: None };
    web.wait_for(unsure.clone()).await;
    tokio::time::sleep(DRAIN_LOOKS_EVERY * 2).await;
    assert!(web.runs().await);
    assert_eq!(web.state(), unsure);

    // The next daemon goes on with that.
    let mut web = web.meanwhile("").await;
    web.wait_for(unsure).await;
    assert!(web.runs().await);
    std::fs::remove_file(&file).unwrap();
    std::fs::rename(&aside, &file).unwrap();
    // The end of a job that nobody heard start.
    web.print(ended("b"));
    assert_eq!(web.daemon.end(id).await.state, OperationState::Succeeded);
    assert_eq!(web.state(), State::Stopped);
    assert_eq!(web.jobs().await, []);
}

#[tokio::test]
async fn run_50_a_runner_without_a_job_is_not_waited_for() {
    let mut web = heard().await;
    // It is starting, then idle, then stopped.
    for _ in 0..2 {
        let stopped = web
            .daemon
            .change_and_wait(Change::Stop(after_job(Duration::ZERO)))
            .await;
        assert_eq!(stopped.state, OperationState::Succeeded);
        assert_eq!(web.state(), State::Stopped);
        web.daemon.start_again().await;
        assert_eq!(web.hear(line("Listening for Jobs")).await, State::Idle);
    }
}

#[tokio::test]
async fn run_52_a_job_that_comes_before_the_runner_is_stopped_is_waited_for_too() {
    let mut web = busy_runner().await;
    let id = web.begin(Change::Stop(after_job(HOUR))).await;
    web.wait_for(draining("a")).await;
    web.print(ended("a") + &started("b"));
    web.wait_for(draining("b")).await;
    assert!(web.runs().await);

    // It comes after the drain was over, and before the service was told to stop.
    let reached = web.machine.fake.hang_after_calls(0, At::Before);
    web.print(ended("b"));
    reached.await.unwrap();
    assert_eq!(web.operation(id).steps[0].state, StepState::Done);
    let mut web = web.meanwhile(started("c")).await;
    web.wait_for(draining("c")).await;
    assert!(web.runs().await);
    web.print(ended("c"));
    assert_eq!(web.daemon.end(id).await.state, OperationState::Succeeded);
    assert_eq!(web.state(), State::Stopped);
    let jobs = web.jobs().await.into_iter();
    let jobs: Vec<_> = jobs.map(|(name, result)| (name, result.unwrap())).collect();
    let succeeded = |name: &str| (name.to_owned(), JobResult::Succeeded);
    assert_eq!(jobs, ["a", "b", "c"].map(succeeded));
}

#[tokio::test]
async fn run_51_a_drain_that_takes_too_long_leaves_the_runner_running() {
    for change in [Change::Stop, Change::Restart] {
        let mut web = busy_runner().await;
        let id = web
            .begin(change(after_job(Duration::from_millis(400))))
            .await;
        web.wait_for(draining("a")).await;
        let failure = failure(web.daemon.end(id).await);
        assert_eq!(failure.reason, Reason::TimedOut);
        assert!(failure.next.contains("--now"), "{failure:?}");
        assert_eq!(web.state(), busy("a"));
        assert!(web.runs().await);
        // A job that comes later has nothing to do with it.
        assert_eq!(web.hear(ended("a") + &started("b")).await, busy("b"));
    }
}

#[tokio::test]
async fn run_50_run_51_a_drain_goes_on_with_the_next_daemon_and_not_from_the_start() {
    // The job ends while no daemon runs.
    let web = busy_runner().await;
    let id = web.begin(Change::Stop(after_job(HOUR))).await;
    web.wait_for(draining("a")).await;
    let web = web.meanwhile(ended("a")).await;
    assert_eq!(web.daemon.end(id).await.state, OperationState::Succeeded);
    assert_eq!(web.state(), State::Stopped);

    // It does not, and the time is not up.
    let web = busy_runner().await;
    let id = web.begin(Change::Stop(after_job(HOUR))).await;
    web.wait_for(draining("a")).await;
    let mut web = web.meanwhile("nothing new\n").await;
    tokio::time::sleep(DRAIN_LOOKS_EVERY).await;
    assert_eq!(web.state(), draining("a"));
    assert!(web.runs().await);
    web.print(ended("a"));
    assert_eq!(web.daemon.end(id).await.state, OperationState::Succeeded);

    // The time is up while no daemon runs.
    let limit = Duration::from_millis(500);
    let web = busy_runner().await;
    let id = web.begin(Change::Stop(after_job(limit))).await;
    web.wait_for(draining("a")).await;
    web.machine.fake.forget_countdown();
    let Heard {
        machine,
        daemon,
        writer,
    } = web;
    daemon.die().await;
    tokio::time::sleep(limit).await;
    let daemon = machine.daemon().await;
    let web = Heard {
        machine,
        daemon,
        writer,
    };
    let failure = failure(web.daemon.end(id).await);
    assert_eq!(failure.reason, Reason::TimedOut);
    assert_eq!(web.state(), busy("a"));
    assert!(web.runs().await);
}

#[tokio::test]
async fn dmn_41_dmn_45_run_51_only_what_cannot_wait_takes_the_place_of_a_drain() {
    for waiting in [Change::Stop, Change::Restart] {
        for urgent in [Change::Stop, Change::Restart] {
            let web = busy_runner().await;
            let first = web.begin(waiting(after_job(HOUR))).await;
            web.wait_for(draining("a")).await;
            for polite in [
                Change::Start,
                Change::Stop(after_job(HOUR)),
                Change::Restart(after_job(HOUR)),
            ] {
                let refused = web.daemon.change(polite).await;
                let is_first = matches!(refused, Err(Problem::Busy(Some(id))) if id == first);
                assert!(is_first, "{refused:?}");
            }
            assert_eq!(web.state(), draining("a"));

            let done = web.daemon.change_and_wait(urgent(When::Now)).await;
            assert_eq!(done.state, OperationState::Succeeded, "{done:?}");
            assert_eq!(failure(web.operation(first)).reason, Reason::Replaced);
            let runs = urgent(When::Now) == Change::Restart(When::Now);
            assert_eq!(web.runs().await, runs);
            // Nothing said how the job ended.
            let unknown = ("a".to_owned(), Some(JobResult::Unknown));
            assert_eq!(web.jobs().await, [unknown]);
        }
    }
}

#[tokio::test]
async fn run_54_run_3_a_restart_waits_for_the_job_and_starts_with_what_has_changed() {
    let mut web = busy_runner().await;
    let mut changed = web.daemon.runner();
    let name = EnvName::parse("A").unwrap();
    changed.settings.env.insert(name, "2".to_owned());
    web.daemon.put(changed).await;
    let value = |web: &Heard| {
        let service = web.machine.fake.service(&self::web()).unwrap();
        service.env.get("A").unwrap().to_owned()
    };
    let id = web.begin(Change::Restart(after_job(HOUR))).await;
    web.wait_for(draining("a")).await;
    assert_eq!(value(&web), "1");
    web.print(ended("a"));
    let ended = web.daemon.end(id).await;
    assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
    let steps: Vec<_> = ended.steps.iter().map(|step| &*step.name).collect();
    assert_eq!(steps, ["drain", "stop", "start"]);
    assert_eq!(web.state(), State::Starting);
    assert_eq!(value(&web), "2");
    assert!(web.runs().await);
}

/// Without a process there is no job, whatever the runner said last.
#[tokio::test]
async fn run_50_a_job_whose_runner_is_gone_is_not_waited_for() {
    let web = busy_runner().await;
    // Behind the daemon's back.
    let supervisor = web.machine.fake.platform().supervisor;
    supervisor.remove(&self::web()).await.unwrap();
    let stopped = web.daemon.change_and_wait(Change::Stop(after_job(HOUR)));
    assert_eq!(stopped.await.state, OperationState::Succeeded);
    assert_eq!(web.state(), State::Stopped);

    // It dies while it is drained.
    let web = busy_runner().await;
    let id = web.begin(Change::Stop(after_job(HOUR))).await;
    web.wait_for(draining("a")).await;
    assert!(web.machine.fake.kill_service(&self::web()));
    web.daemon.services.look(&web.daemon.operations).await;
    assert_eq!(web.daemon.end(id).await.state, OperationState::Succeeded);
    assert_eq!(web.state(), State::Stopped);
}

/// A step that cannot be done gives the runner back as it was.
#[tokio::test]
async fn run_50_a_runner_that_could_not_be_stopped_does_not_drain_any_more() {
    let mut web = busy_runner().await;
    let id = web.begin(Change::Stop(after_job(HOUR))).await;
    web.wait_for(draining("a")).await;
    web.machine.fake.fail_after_calls(0, At::Before);
    web.print(ended("a"));
    assert_eq!(failure(web.daemon.end(id).await).reason, Reason::StepFailed);
    assert!(web.runs().await);
    assert_eq!(web.hear(started("b")).await, busy("b"));
}
