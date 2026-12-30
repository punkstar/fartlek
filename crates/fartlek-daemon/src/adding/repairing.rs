//! Registering a runner again that has failed, which is done by `adding.rs`, and noticing that one
//! has to be, which is done by `running.rs` and `listening.rs` (RUN-27 to RUN-29, RUN-42).

use std::fs;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use fartlek_core::Secret;
use fartlek_core::operation::{Operation, OperationState, Reason};
use fartlek_core::runner::{Failed, Run, State};
use fartlek_github::Listed;
use fartlek_github::fake::{Call as GitHubCall, Fault};
use fartlek_platform::RunAs;
use fartlek_platform::fake::When as At;

use crate::adding::tests::{Daemon, Machine, app, nick, web};
use crate::listening::tests::{heard, line};
use crate::problem::Problem;
use crate::programs::CONFIGURE;
use crate::removing::tests::machine_with_runner;
use crate::running::Change;

const GITHUB_LOST_IT: &str = "Failed to create a session. The runner registration has been deleted \
                              from the server, please re-configure. Runner registrations are \
                              automatically deleted for runners that have not connected to the \
                              service recently.\n";
const FILES_ARE_GONE: &str =
    "An error occurred: Not configured. Run config.(sh/cmd) to configure the runner.\n";

impl Daemon {
    /// Does what a client does without `--replace`, once.
    async fn repair(&self, machine: &Machine) -> Result<u64, Problem> {
        if let Some(Listed::Own(id)) = machine.listed(&self.runner()).await {
            machine.client().forget_runner(&app(), id).await.unwrap();
        }
        self.repair_without_looking(machine, false).await
    }

    async fn repair_without_looking(
        &self,
        machine: &Machine,
        replace: bool,
    ) -> Result<u64, Problem> {
        let token = machine.github.make_registration_token(&app());
        let token = Secret::new(token).unwrap();
        self.adder
            .repair(&self.operations, "web", replace, token, nick())
            .await
    }

    async fn repair_and_wait(&self, machine: &Machine) -> Operation {
        let id = self.repair(machine).await.unwrap();
        self.end(id).await
    }

    async fn fail_with(&self, reason: Failed) {
        let mut runner = self.runner();
        let why = "it broke".to_owned();
        runner.enter(State::Failed { reason, why }, SystemTime::now());
        self.put(runner).await;
    }
}

/// A runner that has failed, was meant to run, and has no service.
async fn failed_runner(reason: Failed) -> (Machine, Daemon) {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    let name = daemon.runner().name().clone();
    daemon.services.remove(&name).await.unwrap();
    daemon.fail_with(reason).await;
    (machine, daemon)
}

#[tokio::test]
async fn run_28_run_29_run_42_a_runner_that_failed_is_installed_and_registered_anew() {
    for reason in Failed::ALL {
        for run in [Run::Running, Run::Stopped] {
            let how = format!("{reason:?}, {run:?}");
            let (machine, daemon) = failed_runner(reason).await;
            let mut runner = daemon.runner();
            runner.settings.run = run;
            daemon.put(runner).await;
            // A job could have done this, to be given the next token.
            let script = machine.runner_dir().join(CONFIGURE);
            fs::write(&script, "a job wrote this").unwrap();
            fs::write(machine.runner_dir().join("left"), "").unwrap();

            let ended = daemon.repair_and_wait(&machine).await;

            assert_eq!(ended.state, OperationState::Succeeded, "{how}: {ended:?}");
            assert_eq!(ended.what, "repair the runner web");
            let runner = daemon.runner();
            let state = match run {
                Run::Running => State::Starting,
                Run::Stopped => State::Stopped,
            };
            assert_eq!((runner.state(), runner.registrations), (&state, 2), "{how}");
            assert_eq!(machine.runs().await, run == Run::Running, "{how}");
            assert!(machine.has_registration());
            assert!(!machine.runner_dir().join("left").exists(), "{how}");
            assert_ne!(fs::read(&script).unwrap(), b"a job wrote this", "{how}");
            // The earlier registration is gone, and there is the new one.
            assert_eq!(machine.github.runner_names(&app()), ["web"], "{how}");
            let ours = machine.listed(&daemon.runner()).await;
            assert!(matches!(ours, Some(Listed::Own(_))), "{how}");
        }
    }
}

#[tokio::test]
async fn run_42_only_a_runner_that_has_failed_is_repaired() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    let not_ready = |refused| matches!(refused, Err(Problem::NotReady { .. }));
    for state in [
        State::Starting,
        State::Idle,
        State::Stopped,
        State::Removing,
    ] {
        let mut runner = daemon.runner();
        runner.enter(state.clone(), SystemTime::now());
        daemon.put(runner).await;
        assert!(not_ready(daemon.repair(&machine).await), "{state:?}");
    }
    daemon.fail_with(Failed::RegistrationLost).await;
    machine.fake.remove_user("ci");
    let refused = daemon.repair(&machine).await;
    assert!(matches!(refused, Err(Problem::UserGone(_))));
    assert_eq!(daemon.failed().0, Failed::RegistrationLost);
    assert!(machine.has_registration());
}

/// The user was deleted and made again, and has another id. The old files go, and the new ones are
/// the new user's.
#[tokio::test]
async fn run_29_run_98_a_runner_whose_user_has_a_new_id_is_repaired_and_removed() {
    let (machine, daemon) = failed_runner(Failed::RegistrationLost).await;
    let old = machine.uid();
    machine.fake.remove_user("ci");
    machine.fake.add_user("desktop");
    let new = machine.fake.add_user("ci").uid;
    assert_ne!(old, new);
    let before = machine.fake.ran().len();
    let ended = daemon.repair_and_wait(&machine).await;
    assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
    assert_eq!(machine.fake.ran()[before].user, RunAs::Id(old));
    assert_eq!(machine.fake.owner(&machine.runner_dir()), Some(new));
    assert_eq!(daemon.runner().uid, Some(new));
    let ended = daemon.remove(&machine).await;
    assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
    assert!(!machine.runner_dir().exists());
}

/// Something else has the name by the time GitHub hears of this one: the model's `ForeignUntouched`
/// without RUN-28.
#[tokio::test]
async fn run_28_a_repair_takes_the_name_from_something_else_only_if_the_person_said_so() {
    for replace in [false, true] {
        let (machine, daemon) = failed_runner(Failed::RegistrationLost).await;
        machine.github.lose_runner(&app(), "web");
        machine
            .github
            .add_runner(&app(), "web", &["theirs"])
            .unwrap();
        let id = daemon.repair_without_looking(&machine, replace).await;
        let ended = daemon.end(id.unwrap()).await;
        let listed = machine.listed(&daemon.runner()).await;
        if replace {
            assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
            assert!(matches!(listed, Some(Listed::Own(_))));
            continue;
        }
        assert_eq!(daemon.failed().0, Failed::RegistrationRefused);
        let next = ended.failure.unwrap().next;
        assert!(next.contains("`fartlek repair web --replace`"), "{next}");
        assert_eq!(listed, Some(Listed::Another));
        let theirs = machine.client().runners(&app()).await.unwrap();
        assert!(theirs[0].labels.iter().any(|label| label.name == "theirs"));
    }
}

/// GitHub refuses the new registration. The old one may still be there, and is not forgotten.
#[tokio::test]
async fn run_95_a_refused_repair_does_not_forget_what_github_may_still_have() {
    for first in [Failed::RegistrationInterrupted, Failed::RegistrationLost] {
        let (machine, daemon) = failed_runner(first).await;
        let hide = Fault::Hide;
        machine.github.fault_next(GitHubCall::RegisterRunner, hide);
        let id = daemon.repair_without_looking(&machine, false).await;
        let ended = daemon.end(id.unwrap()).await;
        assert_eq!(ended.state, OperationState::Failed);
        assert_eq!(daemon.failed().0, Failed::RegistrationRefused);
        assert!(machine.is_on_github());
        assert!(daemon.look_at_removal(false).await.unwrap().on_github);
        // Whoever goes on trying to repair it succeeds, and so does whoever removes it.
        let ended = daemon.repair_and_wait(&machine).await;
        assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
        let ended = daemon.remove(&machine).await;
        assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
        assert!(!machine.is_on_github());
    }
}

/// Fails each call that a repair makes of the operating system, or kills the daemon there. Whatever
/// becomes of it, repairing it again works, and so does removing it.
#[tokio::test]
async fn run_27_run_28_run_44_dmn_42_wherever_a_repair_ends_the_next_one_works() {
    for (dies, when) in [
        (false, At::Before),
        (false, At::After),
        (true, At::Before),
        (true, At::After),
    ] {
        // The first two are made before anything is recorded.
        for calls in 2.. {
            let how = format!("dies: {dies}, {when:?} call {calls}");
            let (machine, mut daemon) = failed_runner(Failed::RegistrationLost).await;
            let mut worked = false;
            if dies {
                let reached = machine.fake.hang_after_calls(calls, when);
                let id = daemon.repair(&machine).await.unwrap();
                tokio::select! {
                    _ = reached => {
                        daemon.die().await;
                        daemon = machine.daemon().await;
                        daemon.end(id).await;
                    }
                    ended = daemon.end(id) => {
                        assert_eq!(ended.state, OperationState::Succeeded, "{how}");
                        worked = machine.fake.forget_countdown();
                    }
                }
            } else {
                machine.fake.fail_after_calls(calls, when);
                daemon.repair_and_wait(&machine).await;
                worked = machine.fake.forget_countdown();
            }
            // Every way to end is one that something can be done about.
            let runner = daemon.runner();
            let again = match runner.state() {
                State::Failed { .. } => true,
                State::Stopped | State::Starting => false,
                state => panic!("{how}: it is stuck in {state:?}"),
            };
            assert!(!machine.is_on_github() || runner.on_github, "{how}");
            if again {
                assert!(!machine.runs().await, "{how}");
                let ended = daemon.repair_and_wait(&machine).await;
                assert_eq!(ended.state, OperationState::Succeeded, "{how}: {ended:?}");
            }
            let ended = daemon.remove(&machine).await;
            assert_eq!(ended.state, OperationState::Succeeded, "{how}: {ended:?}");
            assert!(!machine.is_on_github(), "{how}");
            if worked {
                break;
            }
        }
    }
}

#[tokio::test]
async fn run_42_dmn_35_a_repair_that_lost_its_token_says_to_run_it_again() {
    let (machine, daemon) = failed_runner(Failed::RegistrationLost).await;
    let slow = Fault::Slow(Duration::from_secs(60));
    machine.github.fault_next(GitHubCall::RegisterRunner, slow);
    let id = daemon.repair(&machine).await.unwrap();
    while *daemon.runner().state() != State::Registering {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    daemon.die().await;
    let daemon = machine.daemon().await;
    let failure = daemon.end(id).await.failure.unwrap();
    assert_eq!(failure.reason, Reason::SecretLost);
    assert!(failure.next.contains("`fartlek repair web`"), "{failure:?}");
    assert_eq!(daemon.failed().0, Failed::RegistrationInterrupted);
}

/// The model's `RecLost`: the runner says it, and ends.
#[tokio::test]
async fn run_42_a_runner_that_ends_without_its_registration_is_not_started_again() {
    for (said, why) in [
        (
            GITHUB_LOST_IT,
            "GitHub does not know its registration any more",
        ),
        (FILES_ARE_GONE, "its registration is gone from this machine"),
    ] {
        // Right after it was started, and after it was listening for a while.
        for before in [String::new(), line("Listening for Jobs")] {
            let mut lost = heard().await;
            lost.hear(before + said).await;
            // A job can print the same. It counts once the runner has ended.
            lost.daemon.look().await;
            assert!(lost.machine.runs().await);

            assert!(lost.machine.fake.kill_service(&web()));
            lost.daemon.look().await;
            let (reason, because) = lost.daemon.failed();
            assert_eq!((reason, &*because), (Failed::RegistrationLost, why));
            assert_eq!(lost.machine.fake.service(&web()), None);
            assert_eq!(lost.daemon.runner().settings.run, Run::Running);
            let way_out = lost.daemon.runner().way_out().command;
            assert_eq!(way_out, "fartlek repair web");

            // What it said is forgotten with the registration that it was about.
            let ended = lost.daemon.repair_and_wait(&lost.machine).await;
            assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
            assert!(lost.machine.fake.kill_service(&web()));
            lost.daemon.look().await;
            assert_eq!(*lost.daemon.runner().state(), State::Starting);
        }
    }
}

/// Starting it says to repair it, so repairing it has to be possible.
#[tokio::test]
async fn run_5_run_42_a_runner_without_any_files_has_lost_its_registration() {
    let (machine, daemon) = machine_with_runner(Run::Stopped).await;
    fs::remove_dir_all(machine.runner_dir()).unwrap();
    let ended = daemon.change_and_wait(Change::Start).await;
    let failure = ended.failure.unwrap();
    assert!(failure.next.contains("`fartlek repair web`"), "{failure:?}");
    assert_eq!(daemon.failed().0, Failed::RegistrationLost);
    assert_eq!(machine.fake.service(&web()), None);
    let ended = daemon.repair_and_wait(&machine).await;
    assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
    assert_eq!(*daemon.runner().state(), State::Stopped);
}

/// One that died for another reason after it had worked again.
#[tokio::test]
async fn run_35_run_42_a_runner_that_listens_after_all_has_not_lost_its_registration() {
    let mut web_ = heard().await;
    web_.hear(GITHUB_LOST_IT.to_owned() + &line("Listening for Jobs"))
        .await;
    assert!(web_.machine.fake.kill_service(&web()));
    web_.daemon.look().await;
    assert_eq!(*web_.daemon.runner().state(), State::Starting);
}

/// Another daemon reads the log from where the last one stopped.
#[tokio::test]
async fn run_42_a_daemon_that_starts_later_finds_out_too() {
    let web_ = heard().await;
    let web_ = web_.meanwhile(GITHUB_LOST_IT).await;
    assert!(web_.machine.fake.kill_service(&web()));
    web_.daemon.look().await;
    assert_eq!(web_.daemon.failed().0, Failed::RegistrationLost);
}

/// Nothing of a runner that is being repaired is believed, least of all what runs with the token.
#[tokio::test]
async fn run_29_the_new_token_is_not_given_to_a_script_that_a_job_may_have_changed() {
    let (machine, daemon) = failed_runner(Failed::RegistrationLost).await;
    let planted = b"a job wrote this";
    fs::write(machine.runner_dir().join(CONFIGURE), planted).unwrap();
    let clean = Arc::new(std::sync::Mutex::new(false));
    let saw = clean.clone();
    machine.fake.add_script(CONFIGURE, move |_, command| {
        *saw.lock().unwrap() = fs::read(&command.program).unwrap() != planted;
        async {
            fartlek_platform::Output {
                code: Some(1),
                stdout: vec![],
                stderr: vec![],
            }
        }
    });
    daemon.repair_and_wait(&machine).await;
    assert!(*clean.lock().unwrap());
}
