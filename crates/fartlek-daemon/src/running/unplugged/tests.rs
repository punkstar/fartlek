use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use fartlek_core::operation::{Operation, OperationState};
use fartlek_core::runner::{EnvName, Failed, JobResult, Lost, Run, Runner, State};
use fartlek_platform::fake::{Call, When as At};
use fartlek_platform::{RESTART_DELAY, RunAs};

use super::super::tests::after_job;
use super::super::{Change, When};
use super::*;
use crate::adding::tests::{Daemon, Machine, web};
use crate::listening::tests::{Heard, busy, heard, line, started};
use crate::removing::tests::machine_with_runner;
use crate::storage::LOOK_EVERY;

const WAITS: State = State::Blocked(Blocked::StorageUnavailable);
const NOW: When = When::Now;

impl Machine {
    /// The paths of everything on the pretend machine, except what the daemon and the machine keep for
    /// themselves.
    pub fn everything(&self) -> Vec<PathBuf> {
        let mut found = vec![];
        let mut to_visit = vec![self.dir.path().to_owned()];
        while let Some(dir) = to_visit.pop() {
            for entry in fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                let name = entry.file_name().into_string().unwrap();
                if name.starts_with("store.db") || name == "owners" || name == "users.json" {
                    continue;
                }
                found.push(entry.path());
                if entry.file_type().unwrap().is_dir() {
                    to_visit.push(entry.path());
                }
            }
        }
        found.sort();
        found
    }

    async fn lose_the_service(&self) {
        let supervisor = self.fake.platform().supervisor;
        supervisor.remove(&web()).await.unwrap();
    }
}

/// Looks at the runner after the look has found the storage root still there.
async fn in_the_middle_of_a_look(daemon: &Daemon) {
    assert!(daemon.storage.is_available());
    let name = daemon.runner().name().clone();
    let looked = daemon.services.look_at(&daemon.operations, &name).await;
    assert_eq!(looked, Ok(()));
}

fn state(daemon: &Daemon) -> State {
    daemon.runner().state().clone()
}

fn succeeded(ended: &Operation) {
    assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
}

/// What the record says beside the state.
fn rest(mut runner: Runner) -> Runner {
    runner.enter(State::Stopped, SystemTime::UNIX_EPOCH);
    runner.output = Default::default();
    runner.storage_losses = 0;
    runner
}

async fn busy_runner() -> Heard {
    let mut web = heard().await;
    let state = web.hear(line("Listening for Jobs") + &started("a")).await;
    assert_eq!(state, busy("a"));
    web
}

fn lost(job: &str) -> [(String, Option<JobResult>); 1] {
    [(job.to_owned(), Some(JobResult::Unknown))]
}

/// The machine was started again, and its volume is late. What would be there in its place makes no
/// difference.
#[tokio::test]
async fn sto_22_sto_25_run_36_a_runner_whose_volume_is_late_is_blocked_and_then_starts() {
    for (run, something_there) in [
        (Run::Running, false),
        (Run::Running, true),
        (Run::Stopped, false),
    ] {
        let (machine, daemon) = machine_with_runner(run).await;
        let before = daemon.runner();
        daemon.die().await;
        if run == Run::Running {
            machine.lose_the_service().await;
        }
        machine.unplug();
        if something_there {
            fs::create_dir(machine.data()).unwrap();
        }
        let files = machine.everything();
        let daemon = machine.daemon().await;
        for _ in 0..3 {
            daemon.look().await;
        }
        let expected = match run {
            Run::Running => WAITS,
            Run::Stopped => State::Stopped,
        };
        assert_eq!(state(&daemon), expected);
        assert_eq!(rest(daemon.runner()), rest(before.clone()));
        assert_eq!(machine.fake.service(&web()), None);
        assert_eq!(machine.everything(), files);

        if something_there {
            fs::remove_dir(machine.data()).unwrap();
        }
        machine.plug_in();
        daemon.look().await;
        assert_eq!(machine.runs().await, run == Run::Running);
        let expected = match run {
            Run::Running => State::Starting,
            Run::Stopped => State::Stopped,
        };
        assert_eq!(state(&daemon), expected);
        assert_eq!(rest(daemon.runner()), rest(before));
    }
}

/// The time passes by itself when nothing else is left to do, so this does not depend on how fast
/// anything is. The reconciler does not run, so what is seen here comes from looking at storage.
#[tokio::test(start_paused = true)]
async fn sto_23_sto_24_run_6_runners_stop_when_the_volume_goes_and_start_when_it_is_back() {
    for silently in [false, true] {
        let (machine, daemon) = machine_with_runner(Run::Running).await;
        daemon.services.keep_looking_at_storage(&daemon.operations);
        tokio::time::sleep(Duration::from_secs(1)).await;
        for there in [false, true, false, true] {
            match (silently, there) {
                (true, _) => machine.move_volume_silently(),
                (false, false) => machine.unplug(),
                (false, true) => machine.plug_in(),
            }
            let wait = match silently {
                true => LOOK_EVERY,
                false => Duration::ZERO,
            };
            tokio::time::sleep(wait + Duration::from_secs(1)).await;
            let expected = if there { State::Starting } else { WAITS };
            assert_eq!(state(&daemon), expected, "silently: {silently}");
            assert_eq!(machine.runs().await, there);
            assert_eq!(daemon.runner().settings.run, Run::Running);
        }
    }
}

#[tokio::test]
async fn sto_24_run_80_a_job_that_ran_is_lost_and_the_history_goes_on_afterwards() {
    for daemon_dies in [false, true] {
        let mut web = busy_runner().await;
        web.machine.unplug();
        if daemon_dies {
            web = web.meanwhile("").await;
        }
        web.daemon.look().await;
        assert_eq!(web.daemon.runner().state(), &WAITS);
        assert!(!web.machine.runs().await);
        assert_eq!(web.jobs().await, lost("a"));

        web.machine.plug_in();
        web.daemon.look().await;
        assert!(web.machine.runs().await);
        // Nothing that it printed before is heard again.
        assert_eq!(web.listen().await, State::Starting);
        assert_eq!(web.jobs().await, lost("a"));
        assert_eq!(web.hear(started("b")).await, busy("b"));
        assert_eq!(web.jobs().await.len(), 2);
    }
}

/// The daemon listens more often than it looks for the volume.
#[tokio::test]
async fn sto_24_run_80_a_log_that_has_gone_with_its_volume_is_not_taken_for_a_new_one() {
    let mut web = busy_runner().await;
    web.machine.move_volume_silently();
    for _ in 0..3 {
        assert_eq!(web.listen().await, busy("a"), "nobody has looked yet");
    }
    // That it is not there was seen on the way.
    assert!(!web.daemon.storage.is_available());
    // It comes back before anything was done about it.
    web.machine.move_volume_silently();
    web.daemon.storage.check().await.unwrap();
    assert_eq!(web.listen().await, busy("a"));
    assert_eq!(web.jobs().await, [("a".to_owned(), None)]);
    assert_eq!(web.hear(started("b")).await, busy("b"));
    assert_eq!(web.jobs().await.len(), 2);
}

/// Stopping what is left can take a while. Nobody is told meanwhile that the runner still runs.
#[tokio::test]
async fn sto_24_a_runner_says_that_it_is_blocked_before_its_service_is_stopped() {
    let web_ = busy_runner().await;
    let (machine, daemon) = (&web_.machine, &web_.daemon);
    machine.unplug();
    machine.fake.fail_always(Call::RemoveService);
    daemon.look().await;
    assert_eq!(state(daemon), WAITS);
    assert_eq!(web_.jobs().await, lost("a"));
    assert!(machine.runs().await);
    machine.fake.recover(Call::RemoveService);
    daemon.look().await;
    assert_eq!(machine.fake.service(&web()), None);

    // The same, and the volume is back first. The old process cannot go on with what it has open, so
    // it is stopped, whoever starts the runner.
    for by_a_person in [false, true] {
        machine.plug_in();
        daemon.look().await;
        assert!(machine.runs().await);
        machine.unplug();
        machine.fake.fail_always(Call::RemoveService);
        daemon.look().await;
        assert!(machine.runs().await);
        machine.plug_in();
        daemon.storage.check().await.unwrap();
        machine.fake.recover(Call::RemoveService);
        machine.fake.fail_always(Call::CreateService);
        match by_a_person {
            true => _ = daemon.change_and_wait(Change::Start).await,
            false => daemon.look().await,
        }
        assert_eq!(machine.fake.service(&web()), None, "{by_a_person}");
        machine.fake.recover(Call::CreateService);
        daemon.look().await;
        assert!(machine.runs().await);
        machine.unplug();
        daemon.look().await;
    }
}

#[tokio::test]
async fn run_36_run_5_run_6_starting_and_stopping_work_while_the_volume_is_not_there() {
    let (machine, daemon) = machine_with_runner(Run::Stopped).await;
    machine.unplug();
    let files = machine.everything();
    for change in [Change::Start, Change::Restart(NOW)] {
        succeeded(&daemon.change_and_wait(change).await);
        assert_eq!(state(&daemon), WAITS, "{change:?}");
        assert_eq!(daemon.runner().settings.run, Run::Running);
        assert_eq!(machine.fake.service(&web()), None);
        assert_eq!(daemon.runner().way_out().command, "fartlek stop web");
        daemon.stop_now().await;
        assert_eq!(state(&daemon), State::Stopped);
    }
    assert_eq!(machine.everything(), files);
    // It was told to stop, so it does not come back.
    machine.plug_in();
    daemon.look().await;
    assert_eq!(state(&daemon), State::Stopped);
    daemon.start_again().await;
    assert!(machine.runs().await);
}

/// Nobody waits for hours for a job that is lost.
#[tokio::test]
async fn sto_24_run_50_a_stop_that_waits_for_a_job_ends_with_the_storage() {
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
        web.machine.unplug();
        web.daemon.look().await;
        succeeded(&web.daemon.end(id).await);
        assert_eq!(web.daemon.runner().state(), &expected);
        assert_eq!(web.jobs().await, lost("a"));
        assert!(!web.machine.runs().await);
    }
}

/// Each of these would be the runner's own fault if its volume were there. Nobody has seen yet that it
/// is not.
#[tokio::test(start_paused = true)]
async fn sto_22_a_runner_is_never_taken_for_broken_because_its_volume_is_gone() {
    // It dies because its files are gone, again and again.
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    for _ in 0..4 {
        assert!(machine.fake.kill_service(&web()));
        daemon.look().await;
        tokio::time::advance(RESTART_DELAY).await;
    }
    assert!(machine.fake.kill_service(&web()));
    machine.move_volume_silently();
    in_the_middle_of_a_look(&daemon).await;
    assert_eq!(state(&daemon), WAITS);
    machine.move_volume_silently();
    daemon.look().await;
    assert_eq!(state(&daemon), State::Starting);

    // It says that its registration is not there, which is true.
    let mut web_ = heard().await;
    web_.hear("An error occurred: Not configured. Run config.(sh/cmd) to configure the runner.\n")
        .await;
    assert!(web_.machine.fake.kill_service(&web()));
    assert_eq!(
        web_.daemon.services.need(web_.daemon.runner().name()).await,
        Ok(Need::Repair(Lost::Here))
    );
    web_.machine.move_volume_silently();
    in_the_middle_of_a_look(&web_.daemon).await;
    assert_eq!(web_.daemon.runner().state(), &WAITS);

    // It has no service, and starting it finds no directory.
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    machine.lose_the_service().await;
    machine.move_volume_silently();
    in_the_middle_of_a_look(&daemon).await;
    assert_eq!(state(&daemon), WAITS);

    // The volume is there, and the runner's files are not. That is its own fault still.
    machine.move_volume_silently();
    fs::remove_dir_all(machine.runner_dir()).unwrap();
    daemon.look().await;
    assert_eq!(daemon.failed().0, Failed::RegistrationLost);
}

/// The user is only looked for once there is something to run.
#[tokio::test]
async fn run_36_a_runner_without_storage_and_without_a_user_waits_for_one_and_then_for_the_other() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    let missing = State::Blocked(Blocked::AccountMissing);
    let mut changes = daemon.operations.hub().subscribe().changes;
    machine.fake.remove_user("ci");
    daemon.look_at_accounts(&machine).await;
    assert_eq!(state(&daemon), missing);
    machine.unplug();
    for _ in 0..3 {
        daemon.look().await;
        daemon.look_at_accounts(&machine).await;
        assert_eq!(state(&daemon), WAITS);
    }
    machine.plug_in();
    daemon.look().await;
    assert_eq!(state(&daemon), missing);
    machine.fake.add_user("ci");
    daemon.look_at_accounts(&machine).await;
    daemon.look().await;
    assert_eq!(state(&daemon), State::Starting);
    let mut states = vec![];
    while let Ok(change) = changes.try_recv() {
        if let crate::hub::Change::Runner(runner) = change {
            states.push(runner.state().clone());
        }
    }
    states.dedup();
    let starting = State::Starting;
    let expected = [missing.clone(), WAITS, missing, starting];
    assert_eq!(states, expected, "it does not go back and forth");
}

/// The volume is gone when the next daemon starts, whatever the last one was in the middle of.
#[tokio::test]
async fn sto_22_dmn_42_wherever_a_daemon_dies_the_next_one_waits_for_the_volume() {
    for change in [Change::Start, Change::Stop(NOW), Change::Restart(NOW)] {
        for when in [At::Before, At::After] {
            for calls in 0.. {
                let how = format!("{change:?}, {when:?} call {calls}");
                let before = match change {
                    Change::Start => Run::Stopped,
                    _ => Run::Running,
                };
                let (machine, daemon) = machine_with_runner(before).await;
                let reached = machine.fake.hang_after_calls(calls, when);
                let id = daemon.change(change).await.unwrap();
                tokio::select! {
                    _ = reached => {}
                    _ = daemon.end(id) => break,
                }
                daemon.die().await;
                machine.unplug();
                let files = machine.everything();
                let daemon = machine.daemon().await;
                succeeded(&daemon.end(id).await);
                daemon.look().await;
                let runs = !matches!(change, Change::Stop(_));
                let expected = if runs { WAITS } else { State::Stopped };
                assert_eq!(state(&daemon), expected, "{how}");
                assert_eq!(machine.fake.service(&web()), None, "{how}");
                assert_eq!(machine.everything(), files, "{how}");
                machine.plug_in();
                daemon.look().await;
                assert_eq!(machine.runs().await, runs, "{how}");
            }
        }
    }
}

/// It has no way to ask GitHub anything, and it looks into no runner's directory.
#[tokio::test]
async fn run_41_run_47_waiting_for_storage_runs_no_program() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    let ran = machine.fake.ran().len();
    machine.unplug();
    daemon.look().await;
    machine.plug_in();
    daemon.look().await;
    assert!(machine.runs().await);
    let ran = machine.fake.ran().split_off(ran);
    assert!(ran.iter().all(|ran| ran.user != RunAs::Id(0)));
    assert_eq!(ran.len(), 0, "{ran:?}");
}

impl Machine {
    /// Has every service that is made from now on have this value, so that it can be told from an
    /// earlier one.
    async fn mark_next_service(&self, daemon: &Daemon, value: &str) {
        let mut runner = daemon.runner();
        let name = EnvName::parse("A").unwrap();
        runner.settings.env.insert(name, value.to_owned());
        daemon.put(runner).await;
    }

    fn service_mark(&self) -> String {
        let service = self.fake.service(&web()).unwrap();
        service.env.get("A").unwrap().to_owned()
    }
}

/// What it had open is gone, so it cannot go on, wherever the daemon was when the storage came back.
#[tokio::test]
async fn sto_24_a_process_that_ran_when_the_storage_went_is_stopped_also_if_it_is_back_first() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Next {
        TheSameDaemon,
        /// It stops after it has seen that the storage was gone.
        AnotherDaemon,
        /// The one before had not seen that, and it saw it when it started.
        ADaemonThatSawIt,
    }
    for next in [
        Next::TheSameDaemon,
        Next::AnotherDaemon,
        Next::ADaemonThatSawIt,
    ] {
        let Heard {
            machine,
            mut daemon,
            writer,
        } = busy_runner().await;
        machine.mark_next_service(&daemon, "2").await;
        machine.unplug();
        if next != Next::ADaemonThatSawIt {
            daemon.storage.check().await.unwrap_err();
        } else {
            daemon.die().await;
            daemon = machine.daemon().await;
        }
        if next == Next::AnotherDaemon {
            daemon.die().await;
            machine.plug_in();
            daemon = machine.daemon().await;
        } else {
            machine.plug_in();
            daemon.storage.check().await.unwrap();
        }
        assert_eq!(state(&daemon), busy("a"), "nobody has looked: {next:?}");
        assert_eq!(machine.service_mark(), "1");
        let mut changes = daemon.operations.hub().subscribe().changes;

        daemon.look().await;
        assert_eq!(machine.service_mark(), "2", "{next:?}");
        assert!(machine.runs().await);
        assert_eq!(state(&daemon), State::Starting);
        let mut states = vec![];
        while let Ok(change) = changes.try_recv() {
            if let crate::hub::Change::Runner(runner) = change {
                states.push(runner.state().clone());
            }
        }
        // Each is a change, and none is told twice (DMN-50).
        assert_eq!(states, [WAITS, State::Starting], "{next:?}");

        // Whatever was started after the storage came back is left alone, by the next daemon too.
        machine.mark_next_service(&daemon, "3").await;
        daemon.look().await;
        daemon.die().await;
        let daemon = machine.daemon().await;
        daemon.look().await;
        assert_eq!(machine.service_mark(), "2", "{next:?}");
        let web = Heard {
            machine,
            daemon,
            writer,
        };
        assert_eq!(web.jobs().await, lost("a"));
    }
}

/// Whoever watches is told of what changes, and that the storage went once more is nothing to them.
#[tokio::test]
async fn sto_24_dmn_50_a_runner_whose_storage_goes_and_comes_back_is_told_of_twice() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    for _ in 0..2 {
        let mut changes = daemon.operations.hub().subscribe().changes;
        machine.unplug();
        daemon.look().await;
        machine.plug_in();
        daemon.look().await;
        let mut states = vec![];
        while let Ok(change) = changes.try_recv() {
            if let crate::hub::Change::Runner(runner) = change {
                states.push(runner.state().clone());
            }
        }
        assert_eq!(states, [WAITS, State::Starting]);
    }
}

/// The spec says so: nothing told the daemon.
#[tokio::test]
async fn sto_24_an_absence_that_nobody_has_seen_changes_nothing() {
    let web = busy_runner().await;
    web.machine.mark_next_service(&web.daemon, "2").await;
    web.machine.unplug();
    web.machine.plug_in();
    web.daemon.storage.check().await.unwrap();
    web.daemon.look().await;
    assert_eq!(web.daemon.runner().state(), &busy("a"));
    assert_eq!(web.machine.service_mark(), "1");
}

/// The service manager fails in the middle, and the next look goes on from there.
#[tokio::test]
async fn sto_24_a_process_that_could_not_be_stopped_is_stopped_at_the_next_look() {
    let web = busy_runner().await;
    let (machine, daemon) = (&web.machine, &web.daemon);
    machine.mark_next_service(daemon, "2").await;
    machine.unplug();
    daemon.storage.check().await.unwrap_err();
    machine.plug_in();
    machine.fake.fail_always(Call::RemoveService);
    daemon.look().await;
    assert_eq!(state(daemon), WAITS);
    assert_eq!(machine.service_mark(), "1");
    machine.fake.recover(Call::RemoveService);
    daemon.look().await;
    assert_eq!(state(daemon), State::Starting);
    assert_eq!(machine.service_mark(), "2");
}

/// A person is quicker than the look.
#[tokio::test]
async fn sto_24_nobody_starts_or_waits_for_a_process_that_has_lost_its_files() {
    let wait = after_job(Duration::from_secs(3600));
    for (change, expected) in [
        (Change::Start, State::Starting),
        (Change::Stop(wait), State::Stopped),
        (Change::Restart(wait), State::Starting),
    ] {
        let web = busy_runner().await;
        let (machine, daemon) = (&web.machine, &web.daemon);
        machine.mark_next_service(daemon, "2").await;
        machine.unplug();
        daemon.storage.check().await.unwrap_err();
        machine.plug_in();
        daemon.storage.check().await.unwrap();
        succeeded(&daemon.change_and_wait(change).await);
        assert_eq!(state(daemon), expected, "{change:?}");
        assert_eq!(web.jobs().await, lost("a"));
        match expected {
            State::Stopped => assert_eq!(machine.fake.service(&self::web()), None),
            _ => assert_eq!(machine.service_mark(), "2"),
        }
    }
}

/// It misses its registration because its files had gone, and they are back.
#[tokio::test]
async fn sto_24_run_42_what_a_process_said_without_its_files_does_not_count() {
    let mut web = heard().await;
    web.machine.unplug();
    web.daemon.storage.check().await.unwrap_err();
    web.machine.plug_in();
    web.hear("An error occurred: Not configured. Run config.(sh/cmd) to configure the runner.\n")
        .await;
    assert!(web.machine.fake.kill_service(&self::web()));
    web.daemon.look().await;
    assert_eq!(web.daemon.runner().state(), &State::Starting);
    assert!(web.machine.runs().await);
}

/// P-12 says that a runner shows `blocked` before its service has stopped. One that is being restarted
/// is left to the operation that does it, which stops the service first.
#[tokio::test]
async fn sto_24_a_runner_that_is_being_restarted_is_blocked_after_its_service_has_stopped() {
    let web = busy_runner().await;
    let wait = after_job(Duration::from_secs(3600));
    let id = web.daemon.change(Change::Restart(wait)).await.unwrap();
    while !matches!(web.daemon.runner().state(), State::Draining { .. }) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let mut changes = web.daemon.operations.hub().subscribe().changes;
    web.machine.unplug();
    web.daemon.look().await;
    succeeded(&web.daemon.end(id).await);
    let mut states = vec![];
    while let Ok(change) = changes.try_recv() {
        if let crate::hub::Change::Runner(runner) = change {
            states.push(runner.state().clone());
        }
    }
    states.dedup_by_key(|state| state.name());
    let at = |wanted: &State| states.iter().position(|state| state == wanted);
    // It shows this once it has no service.
    let stopped = at(&State::Stopped).expect("it is stopped first");
    assert!(stopped < at(&WAITS).expect("then it waits"), "{states:?}");
}
