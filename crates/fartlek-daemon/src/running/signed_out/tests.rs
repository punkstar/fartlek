use std::time::Duration;

use fartlek_core::operation::OperationState;
use fartlek_core::runner::{Blocked, JobResult, Run, State};
use fartlek_platform::RESTART_DELAY;
use fartlek_platform::fake::Call;

use super::super::tests::after_job;
use super::super::{Change, When};
use crate::adding::tests::{Daemon, Machine, machine, web};
use crate::listening::tests::{Heard, busy, hearing, line, started};

const WAITS: State = State::Blocked(Blocked::SessionRequired);

impl Machine {
    fn sign(&self, is_in: bool) {
        self.fake.set_signed_in(self.uid(), is_in);
    }
}

fn state(daemon: &Daemon) -> State {
    daemon.runner().state().clone()
}

/// The runner has a desktop, and its user is signed in or not from the start.
async fn machine_with_desktop(run: Run, signed_in: bool) -> (Machine, Daemon) {
    let machine = Machine {
        run,
        ..machine().await
    };
    machine.sign(signed_in);
    let daemon = machine.daemon().await;
    let added = daemon.add_with_desktop(&machine).await;
    assert_eq!(added.state, OperationState::Succeeded, "{added:?}");
    (machine, daemon)
}

async fn busy_runner() -> Heard {
    let (machine, daemon) = machine_with_desktop(Run::Running, true).await;
    let mut web = hearing(machine, daemon);
    let state = web.hear(line("Listening for Jobs") + &started("a")).await;
    assert_eq!(state, busy("a"));
    web
}

fn lost(job: &str) -> [(String, Option<JobResult>); 1] {
    [(job.to_owned(), Some(JobResult::Unknown))]
}

#[tokio::test]
async fn gui_4_gui_10_gui_16_a_runner_waits_for_its_user_to_sign_in_and_then_starts_by_itself() {
    let (machine, daemon) = machine_with_desktop(Run::Running, false).await;
    for _ in 0..3 {
        assert_eq!(state(&daemon), WAITS);
        assert_eq!(machine.fake.service(&web()), None);
        assert_eq!(daemon.runner().settings.run, Run::Running);
        daemon.look().await;
    }
    for _ in 0..2 {
        machine.sign(true);
        daemon.look().await;
        assert_eq!(state(&daemon), State::Starting);
        assert!(machine.runs().await);
        let service = machine.fake.service(&web()).unwrap();
        assert_eq!(service.session, Some(machine.uid()));
        machine.sign(false);
        daemon.look().await;
        assert_eq!(state(&daemon), WAITS);
        assert_eq!(machine.fake.service(&web()), None);
    }
}

/// The time passes by itself when nothing else is left to do.
#[tokio::test(start_paused = true)]
async fn gui_4_it_starts_within_ten_seconds_of_the_user_signing_in() {
    let (machine, daemon) = machine_with_desktop(Run::Running, false).await;
    daemon.services.keep_looking(&daemon.operations);
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert_eq!(state(&daemon), WAITS);
    machine.sign(true);
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert!(machine.runs().await);
}

#[tokio::test]
async fn gui_2_a_headless_runner_does_not_care_who_is_signed_in() {
    let machine = Machine {
        run: Run::Running,
        ..machine().await
    };
    let daemon = machine.daemon().await;
    daemon.add_and_wait(&machine, false).await;
    for signed_in in [false, true, false] {
        machine.sign(signed_in);
        daemon.look().await;
        assert_eq!(state(&daemon), State::Starting);
        assert!(machine.runs().await);
        assert_eq!(machine.fake.service(&web()).unwrap().session, None);
    }
}

#[tokio::test]
async fn gui_4_gui_11_signing_in_and_out_is_seen_across_a_restart_of_the_daemon() {
    for after in [false, true] {
        let (machine, daemon) = machine_with_desktop(Run::Running, !after).await;
        daemon.die().await;
        machine.sign(after);
        let daemon = machine.daemon().await;
        daemon.look().await;
        assert_eq!(state(&daemon), if after { State::Starting } else { WAITS });
        assert_eq!(machine.runs().await, after);
    }
}

#[tokio::test]
async fn gui_11_a_job_is_lost_when_its_user_signs_out_and_the_history_goes_on_afterwards() {
    let mut web = busy_runner().await;
    web.machine.sign(false);
    web.daemon.look().await;
    assert_eq!(state(&web.daemon), WAITS);
    assert_eq!(web.jobs().await, lost("a"));
    web.machine.sign(true);
    web.daemon.look().await;
    assert_eq!(web.listen().await, State::Starting);
    assert_eq!(web.hear(started("b")).await, busy("b"));
    assert_eq!(web.jobs().await.len(), 2);
}

/// Its process ends with the session, so it looks like a runner that keeps dying.
#[tokio::test(start_paused = true)]
async fn gui_11_run_35_signing_out_is_never_a_death() {
    let (machine, daemon) = machine_with_desktop(Run::Running, true).await;
    for _ in 0..4 {
        assert!(machine.fake.kill_service(&web()));
        daemon.look().await;
        tokio::time::advance(RESTART_DELAY).await;
    }
    for _ in 0..10 {
        assert!(machine.fake.kill_service(&web()));
        machine.sign(false);
        daemon.look().await;
        assert_eq!(state(&daemon), WAITS);
        machine.sign(true);
        daemon.look().await;
        assert_eq!(state(&daemon), State::Starting);
        assert!(machine.runs().await);
    }
}

/// Nobody waits for hours for a job that is lost.
#[tokio::test(start_paused = true)]
async fn gui_11_gui_14_a_stop_that_waits_for_a_job_ends_when_the_user_signs_out() {
    let wait = after_job(Duration::from_secs(3600));
    for (change, expected) in [
        (Change::Stop(wait), State::Stopped),
        (Change::Restart(wait), WAITS),
    ] {
        let web = busy_runner().await;
        let id = web.daemon.change(change).await.unwrap();
        while !matches!(web.daemon.runner().state(), State::Draining { .. }) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        web.machine.sign(false);
        let ended = web.daemon.end(id).await;
        assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
        assert_eq!(state(&web.daemon), expected);
        assert_eq!(web.jobs().await, lost("a"));
        assert!(!web.machine.runs().await);
    }
}

#[tokio::test]
async fn gui_14_starting_and_stopping_work_while_the_user_is_signed_out() {
    let (machine, daemon) = machine_with_desktop(Run::Stopped, false).await;
    for change in [Change::Start, Change::Restart(When::Now)] {
        let ended = daemon.change_and_wait(change).await;
        assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
        assert_eq!(state(&daemon), WAITS, "{change:?}");
        assert_eq!(daemon.runner().way_out().command, "fartlek stop web");
        daemon.stop_now().await;
        assert_eq!(state(&daemon), State::Stopped);
    }
    // It was told to stop, so it does not come back.
    machine.sign(true);
    daemon.look().await;
    assert_eq!(state(&daemon), State::Stopped);
}

/// It waits for one thing after the other.
#[tokio::test]
async fn gui_4_run_36_a_runner_without_storage_or_user_waits_for_the_session_last() {
    let (machine, daemon) = machine_with_desktop(Run::Running, false).await;
    machine.unplug();
    daemon.look().await;
    assert_eq!(state(&daemon), State::Blocked(Blocked::StorageUnavailable));
    machine.plug_in();
    daemon.look().await;
    assert_eq!(state(&daemon), WAITS);
    machine.fake.remove_user("ci");
    daemon.look_at_accounts(&machine).await;
    daemon.look().await;
    assert_eq!(state(&daemon), State::Blocked(Blocked::AccountMissing));
    machine.fake.add_user("ci");
    daemon.look_at_accounts(&machine).await;
    daemon.look().await;
    assert_eq!(state(&daemon), WAITS);
    machine.sign(true);
    daemon.look().await;
    assert!(machine.runs().await);
}

/// Not knowing is no reason to end a job.
#[tokio::test]
async fn gui_4_a_runner_is_left_alone_while_nobody_can_tell_who_is_signed_in() {
    let web = busy_runner().await;
    web.machine.fake.fail_always(Call::SignedIn);
    web.daemon.look().await;
    assert_eq!(state(&web.daemon), busy("a"));
    assert!(web.machine.runs().await);
    web.machine.fake.recover(Call::SignedIn);
    web.daemon.look().await;
    assert_eq!(state(&web.daemon), busy("a"));
}

#[cfg(target_os = "macos")]
mod on_a_mac;
