use std::fs::{self, Permissions};
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::time::SystemTime;

use fartlek_core::Target;
use fartlek_core::account::SearchPath;
use fartlek_core::operation::{OperationState, StepState};
use fartlek_core::runner::{Blocked, Identity, Mark, Run, Runner, RunnerName, Settings, State};
use fartlek_platform::RunAs;
use fartlek_platform::fake::{Call, When};
use fartlek_store::RunnerAdded;

use super::*;
use crate::accounts::Accounts;
use crate::adding::tests::{Daemon, Machine, machine, nick};
use crate::programs::{FIND, UNLOCK_ALL};
use crate::runners::Runners;

const USER: &str = "_fartlek-builds";

fn builds() -> AccountName {
    AccountName::parse("builds").unwrap()
}

impl Machine {
    fn home(&self) -> PathBuf {
        self.dir.path().join("data/homes/builds")
    }

    fn account_uid(&self) -> Option<u32> {
        self.fake.made_user(USER).map(|user| user.uid)
    }

    /// Puts a user in the place of the account's that is the same in everything but the mark.
    fn take_mark_off(&self) -> User {
        let mut users = self.fake.users().into_iter();
        let user = users.find(|user| user.name == USER).unwrap();
        self.fake.remove_user(USER);
        self.fake.put_user(user.clone());
        assert_eq!(self.fake.made_user(USER), None);
        user
    }

    /// Leaves what a job could leave: a file, a directory that not even its owner may change, and a
    /// link to something of somebody else's.
    fn use_home(&self) -> PathBuf {
        let home = self.home();
        fs::create_dir_all(home.join("go/mod")).unwrap();
        fs::write(home.join("go/mod/cache"), [0; 3000]).unwrap();
        fs::set_permissions(home.join("go/mod"), Permissions::from_mode(0o500)).unwrap();
        let precious = self.dir.path().join("precious");
        fs::create_dir_all(&precious).unwrap();
        fs::write(precious.join("file"), "precious").unwrap();
        symlink(&precious, home.join("link")).unwrap();
        precious.join("file")
    }

    /// What has to hold whenever nothing is being done, whatever went wrong before.
    fn check_known(&self, daemon: &Daemon, how: &str) {
        let account = daemon.account();
        let uid = account.as_ref().and_then(|(_, managed)| managed.uid);
        // Whatever there is has a record that leads to it.
        if self.fake.made_user(USER).is_some() {
            assert!(account.is_some(), "{how}: nobody knows the user");
        }
        if fs::symlink_metadata(self.home()).is_ok() {
            assert_eq!(self.fake.owner(&self.home()), uid, "{how}");
            assert!(uid.is_some(), "{how}: nobody knows whose the home is");
        }
        let claims = daemon.operations.claims();
        assert!(claims.is_free(&subject(&builds())), "{how}");
    }

    fn assert_account_whole(&self, daemon: &Daemon, how: &str) {
        self.check_known(daemon, how);
        let (_, managed) = daemon.account().expect(how);
        let user = self.fake.made_user(USER).expect(how);
        assert_eq!(managed.state, ManagedState::Ready, "{how}");
        assert_eq!(managed.uid, Some(user.uid), "{how}");
        assert_eq!(self.fake.owner(&self.home()), Some(user.uid), "{how}");
        assert!(self.home().is_dir(), "{how}");
    }

    fn assert_account_gone(&self, daemon: &Daemon, how: &str) {
        assert_eq!(daemon.account(), None, "{how}");
        assert_eq!(self.fake.made_user(USER), None, "{how}");
        assert!(fs::symlink_metadata(self.home()).is_err(), "{how}");
        assert_eq!(self.fake.owner(&self.home()), None, "{how}");
        self.check_known(daemon, how);
    }
}

impl Daemon {
    fn account(&self) -> Option<(UserStatus, Managed)> {
        let known = self.operations.hub().account(&builds())?;
        Some((known.status, known.account.managed()?.clone()))
    }

    async fn start(&self, how: How) -> Result<u64, Problem> {
        let (managed, operations) = (&self.managed, &self.operations);
        match how {
            How::Create => managed.create(operations, builds(), None, nick()).await,
            How::Delete | How::Leave => {
                let leave_data = how == How::Leave;
                managed
                    .delete(operations, builds(), leave_data, nick())
                    .await
            }
        }
    }

    async fn does(&self, how: How) -> Operation {
        let id = self.start(how).await.unwrap();
        self.end(id).await
    }

    async fn succeeds(&self, how: How) -> Operation {
        let ended = self.does(how).await;
        assert_eq!(ended.state, OperationState::Succeeded, "{ended:?}");
        ended
    }

    /// Records an idle runner that uses the account.
    async fn use_account(&self) -> RunnerAdded {
        let identity = Identity::new(
            RunnerName::parse("web").unwrap(),
            Target::parse("acme/web").unwrap(),
            builds(),
            None,
            None,
        );
        let settings = Settings::new([], [], Run::Running).unwrap();
        let now = SystemTime::now();
        let runner = Runner::new(
            identity.unwrap(),
            Mark::new(1),
            settings,
            State::Idle,
            now,
            1,
        );
        let hub = self.operations.hub().clone();
        let runners = Runners::new(self.managed.store.clone(), hub);
        runners.record(runner).await.unwrap()
    }
}

async fn machine_with_account() -> (Machine, Daemon) {
    let machine = machine().await;
    let daemon = machine.daemon().await;
    daemon.succeeds(How::Create).await;
    (machine, daemon)
}

fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().mode() & 0o7777
}

#[tokio::test]
async fn acc_1_acc_20_acc_21_acc_22_acc_23_an_account_is_created() {
    let machine = machine().await;
    let daemon = machine.daemon().await;
    let ended = daemon.succeeds(How::Create).await;
    let steps: Vec<_> = ended.steps.iter().map(|step| &*step.name).collect();
    assert_eq!(steps, [CREATE_USER, CREATE_HOME]);

    machine.assert_account_whole(&daemon, "created");
    let user = machine.fake.made_user(USER).unwrap();
    assert!(user.hidden && !user.has_password && !user.can_sign_in);
    assert_eq!(user.other_groups, [] as [u32; 0]);
    assert_eq!(user.home, machine.home());
    let present = UserStatus::Present(Default::default());
    assert_eq!(daemon.account().unwrap().0, present);
    // Only the account can look into its home, and nobody sees whose others there are.
    assert_eq!(mode(&machine.home()), 0o700);
    assert_eq!(mode(machine.home().parent().unwrap()), 0o711);
    // Nothing had to run for that.
    assert_eq!(machine.fake.ran(), []);
}

#[tokio::test]
async fn acc_24_run_64_an_account_is_deleted_with_all_that_is_in_its_home() {
    let (machine, daemon) = machine_with_account().await;
    let precious = machine.use_home();
    let uid = machine.account_uid().unwrap();

    let ended = daemon.succeeds(How::Delete).await;

    let steps: Vec<_> = ended.steps.iter().map(|step| &*step.name).collect();
    assert_eq!(steps, [DELETE_HOME, DELETE_USER, DELETE_RECORD]);
    machine.assert_account_gone(&daemon, "deleted");
    assert_eq!(fs::read_to_string(precious).unwrap(), "precious");
    // What still runs is ended first, and nobody but the account does any of it.
    let ran = machine.fake.ran();
    assert!(ran.iter().all(|ran| ran.user == RunAs::Id(uid)), "{ran:?}");
    let programs: Vec<_> = ran.iter().map(|ran| ran.program.as_path()).collect();
    assert_eq!(programs, [KILL, FIND, FIND].map(Path::new));
    assert_eq!(ran[0].args, KILL_ALL);
    assert_eq!(ran[1].args, UNLOCK_ALL);
}

/// Whichever call of the platform fails, there is a record of what is there, and either command
/// finishes from there.
#[tokio::test]
async fn acc_25_run_44_whichever_call_fails_either_command_goes_on_from_there() {
    for first in [How::Create, How::Delete] {
        for then in [How::Create, How::Delete] {
            for when in [When::Before, When::After] {
                for calls in 0.. {
                    let machine = machine().await;
                    let daemon = machine.daemon().await;
                    if first == How::Delete {
                        daemon.succeeds(How::Create).await;
                        machine.use_home();
                    }
                    machine.fake.fail_after_calls(calls, when);
                    let started = daemon.start(first).await;
                    if let Ok(id) = started {
                        daemon.end(id).await;
                    }
                    let failed = !machine.fake.forget_countdown();
                    let how = format!("{calls} calls, {when:?}");
                    machine.check_known(&daemon, &how);
                    match then {
                        How::Create => {
                            daemon.succeeds(then).await;
                            machine.assert_account_whole(&daemon, &how);
                            // One that was to be deleted does not come back with what it had.
                            let left = machine.home().read_dir().unwrap().count();
                            assert_eq!(left, 0, "{how}");
                        }
                        // It never began, or was finished.
                        How::Delete if daemon.account().is_none() => {}
                        How::Delete | How::Leave => {
                            daemon.succeeds(then).await;
                        }
                    }
                    if then == How::Delete {
                        machine.assert_account_gone(&daemon, &how);
                    }
                    if !failed {
                        break;
                    }
                }
            }
        }
    }
}

#[tokio::test]
async fn acc_25_dmn_42_wherever_the_daemon_dies_the_next_one_finishes_the_job() {
    for how in [How::Create, How::Delete] {
        for when in [When::Before, When::After] {
            for calls in 0.. {
                let machine = machine().await;
                let daemon = machine.daemon().await;
                if how == How::Delete {
                    daemon.succeeds(How::Create).await;
                    machine.use_home();
                }
                // Before it is accepted, there is nothing to finish. To accept a new account, the daemon
                // first looks whether there is such a user.
                let accepting = usize::from(how == How::Create);
                let reached = machine.fake.hang_after_calls(accepting + calls, when);
                let id = daemon.start(how).await.unwrap();
                let died = tokio::select! {
                    reached = reached => reached.is_ok(),
                    _ = daemon.end(id) => false,
                };
                daemon.die().await;
                machine.fake.forget_countdown();

                let next = machine.daemon().await;
                let ended = next.end(id).await;
                assert_eq!(ended.state, OperationState::Succeeded, "{calls} {when:?}");
                let what = format!("{calls} calls, {when:?}");
                match how {
                    How::Create => machine.assert_account_whole(&next, &what),
                    How::Delete | How::Leave => machine.assert_account_gone(&next, &what),
                }
                if !died {
                    break;
                }
            }
        }
    }
}

#[tokio::test]
async fn run_44_a_step_that_took_effect_does_nothing_the_second_time() {
    let (machine, daemon) = machine_with_account().await;
    let twice = async |how, steps: &[&str]| {
        let work = daemon.managed.work(builds(), how, None);
        for step in steps {
            work.run(step, None).await.unwrap();
            let before = (machine.fake.users(), daemon.account());
            work.run(step, None).await.unwrap();
            assert_eq!((machine.fake.users(), daemon.account()), before, "{step}");
        }
    };
    fs::write(machine.home().join("kept"), "").unwrap();
    twice(How::Create, &[CREATE_USER, CREATE_HOME]).await;
    assert!(machine.home().join("kept").exists());
    // Creating it once more is as harmless.
    let before = machine.fake.users();
    daemon.succeeds(How::Create).await;
    assert_eq!(machine.fake.users(), before);
    assert!(machine.home().join("kept").exists());

    twice(How::Delete, &[DELETE_HOME, DELETE_USER]).await;
    let work = daemon.managed.work(builds(), How::Delete, None);
    work.run(DELETE_RECORD, None).await.unwrap();
    work.run(DELETE_RECORD, None).await.unwrap();
    machine.assert_account_gone(&daemon, "deleted twice");
}

#[tokio::test]
async fn acc_21_a_user_that_fartlek_did_not_make_is_left_alone() {
    let machine = machine().await;
    let daemon = machine.daemon().await;
    machine.fake.add_user(USER);
    let refused = daemon.start(How::Create).await;
    assert!(
        matches!(refused, Err(Problem::UserExists(_))),
        "{refused:?}"
    );
    assert_eq!(daemon.account(), None);

    // One that comes at the last moment, when the account is recorded already.
    machine.fake.remove_user(USER);
    machine.fake.fail_next(Call::EnsureUser);
    assert_eq!(daemon.does(How::Create).await.state, OperationState::Failed);
    machine.fake.add_user(USER);
    let before = machine.fake.users();
    let failure = daemon.does(How::Create).await.failure.unwrap();
    assert!(failure.why.contains("did not make"), "{failure:?}");
    assert!(failure.next.contains("`fartlek account rm builds`"));
    assert!(!machine.home().exists());

    // The way out leaves that user alone too.
    daemon.succeeds(How::Delete).await;
    assert_eq!(daemon.account(), None);
    assert_eq!(machine.fake.users(), before);
}

#[tokio::test]
async fn acc_23_a_home_that_is_there_already_is_not_taken_over() {
    let machine = machine().await;
    let daemon = machine.daemon().await;
    fs::create_dir_all(machine.home()).unwrap();
    fs::write(machine.home().join("thesis"), "words").unwrap();
    let refused = daemon.start(How::Create).await;
    assert!(
        matches!(&refused, Err(Problem::Invalid(invalid)) if invalid.field == "name"),
        "{refused:?}"
    );
    assert_eq!(machine.fake.made_user(USER), None);
    assert!(machine.home().join("thesis").exists());
}

/// Whatever the system does by itself, nobody gets an account that ACC-10 to ACC-12 rule out.
#[tokio::test]
async fn acc_10_acc_11_acc_12_acc_22_a_user_that_got_rights_is_no_account() {
    let machine = machine().await;
    let daemon = machine.daemon().await;
    for (administrator, in_control_group) in [(true, false), (false, true), (true, true)] {
        machine
            .fake
            .give_rights_to_made_users(administrator, in_control_group);
        let failure = daemon.does(How::Create).await.failure;
        assert!(failure.is_some(), "{administrator} {in_control_group}");
        assert_eq!(daemon.account().unwrap().1.state, ManagedState::Creating);
        assert!(!machine.home().exists());
        assert_eq!(daemon.use_account().await, RunnerAdded::AccountNotReady);
        machine.check_known(&daemon, "it got rights");
    }
    daemon.succeeds(How::Delete).await;
    machine.assert_account_gone(&daemon, "it had rights");
}

#[tokio::test]
async fn acc_14_an_account_that_a_runner_uses_is_not_deleted() {
    let (machine, daemon) = machine_with_account().await;
    assert_eq!(daemon.use_account().await, RunnerAdded::Added);
    let name = builds();
    let checked = daemon
        .managed
        .check_deletion(&daemon.operations, &name, false);
    assert!(matches!(
        checked.await.err(),
        Some(Problem::AccountInUse(_))
    ));
    let refused = daemon.start(How::Delete).await;
    assert!(matches!(refused, Err(Problem::AccountInUse(_))));
    machine.assert_account_whole(&daemon, "it is in use");
}

/// Once it is accepted that an account goes, no runner can come in between.
#[tokio::test]
async fn acc_14_acc_25_no_runner_is_added_to_an_account_that_is_not_whole() {
    let (machine, daemon) = machine_with_account().await;
    machine.fake.fail_next(Call::RemoveDirectory);
    assert_eq!(daemon.does(How::Delete).await.state, OperationState::Failed);
    let (_, managed) = daemon.account().unwrap();
    assert_eq!(managed.state, ManagedState::Deleting);
    assert_eq!(daemon.use_account().await, RunnerAdded::AccountNotReady);
    let users = machine.fake.platform().accounts;
    let hub = daemon.operations.hub();
    let user = crate::accounts::usable_user(&*users, hub, &builds()).await;
    assert!(user.is_err());
}

/// One that is finished keeps its `PATH`. One that was half deleted is a new one.
#[tokio::test]
async fn acc_25_acc_30_a_new_account_has_no_path_from_the_one_that_was_deleted() {
    let (machine, daemon) = machine_with_account().await;
    let users = machine.fake.platform().accounts;
    let accounts = Accounts::new(users, daemon.managed.store.clone(), &daemon.operations);
    let path = SearchPath::parse("/opt/tools").unwrap();
    let set = accounts.set_path(&builds(), Some(path.clone())).await;
    assert_eq!(set.unwrap().account.path, Some(path.clone()));
    let path_now = async || {
        let stored = daemon.managed.store.accounts().await.unwrap();
        let known = daemon.operations.hub().account(&builds()).unwrap();
        let mut stored = stored.into_iter();
        let stored = stored.find(|account| account.name == builds()).unwrap();
        assert_eq!(stored, known.account);
        stored.path
    };
    daemon.succeeds(How::Create).await;
    assert_eq!(path_now().await, Some(path));
    machine.fake.fail_next(Call::RemoveDirectory);
    assert_eq!(daemon.does(How::Delete).await.state, OperationState::Failed);
    daemon.succeeds(How::Create).await;
    assert_eq!(path_now().await, None);
}

/// What was done stays, and the record says that there is more to do.
#[tokio::test]
async fn acc_25_nothing_is_undone_when_a_step_fails() {
    let machine = machine().await;
    let daemon = machine.daemon().await;
    let states =
        |ended: &Operation| -> Vec<_> { ended.steps.iter().map(|step| step.state).collect() };
    machine.fake.fail_next(Call::GiveDirectory);
    let failed = daemon.does(How::Create).await;
    assert_eq!(states(&failed), [StepState::Done, StepState::Failed]);
    assert!(machine.fake.made_user(USER).is_some());
    let (_, managed) = daemon.account().unwrap();
    assert_eq!(
        (managed.state, managed.uid),
        (ManagedState::Creating, machine.account_uid())
    );
    daemon.succeeds(How::Create).await;
    machine.assert_account_whole(&daemon, "finished");

    machine.fake.fail_next(Call::DeleteUser);
    let failed = daemon.does(How::Delete).await;
    let (done, not_begun) = (StepState::Done, StepState::Pending);
    assert_eq!(states(&failed), [done, StepState::Failed, not_begun]);
    assert!(!machine.home().exists());
    assert_eq!(daemon.account().unwrap().1.state, ManagedState::Deleting);
    daemon.succeeds(How::Delete).await;
    machine.assert_account_gone(&daemon, "deleted");
}

/// The specs say that Fartlek knows its users by the mark. That is so where it makes and deletes one.
/// Where something is run as one, it goes by the name.
#[tokio::test]
async fn acc_21_a_user_with_the_name_and_without_the_mark_is_used_for_programs() {
    let (machine, daemon) = machine_with_account().await;
    machine.fake.remove_user(USER);
    let stranger = machine.fake.add_user(USER);
    let users = machine.fake.platform().accounts;
    let hub = daemon.operations.hub();
    let used = crate::accounts::usable_user(&*users, hub, &builds()).await;
    assert_eq!(used.unwrap(), stranger);
    let ended = daemon.does(How::Create).await;
    assert_eq!(ended.state, OperationState::Failed, "it is not taken over");
    daemon.succeeds(How::Delete).await;
    let users = machine.fake.users();
    assert!(users.contains(&stranger), "nor deleted");
}

/// The specs say that whatever runs under the account's id is ended. If somebody else deleted the
/// user, nothing is, although what a job left goes on under the id.
#[tokio::test]
async fn acc_24_nothing_is_ended_once_the_user_is_gone() {
    let (machine, daemon) = machine_with_account().await;
    machine.use_home();
    machine.fake.remove_user(USER);
    daemon.succeeds(How::Delete).await;
    machine.assert_account_gone(&daemon, "its user was gone");
    assert_eq!(machine.times(KILL), 0);
}

/// Somebody deleted the account's user and made one with the same name and the same id. That is not
/// Fartlek's, so it stays, and so does all that it runs.
#[tokio::test]
async fn acc_21_acc_24_what_a_user_without_the_mark_runs_goes_on() {
    for how in [How::Delete, How::Leave] {
        let (machine, daemon) = machine_with_account().await;
        let user = machine.take_mark_off();
        if how == How::Leave {
            machine.unplug();
        }
        daemon.succeeds(how).await;
        assert_eq!(machine.times(KILL), 0, "{how:?}");
        assert!(machine.fake.users().contains(&user), "{how:?}");
        assert_eq!(daemon.account(), None, "{how:?}");
    }
}

/// If nobody can tell whose user it is, nothing is ended and nothing is deleted.
#[tokio::test]
async fn acc_24_a_doubt_about_whose_user_it_is_ends_nothing() {
    let (machine, daemon) = machine_with_account().await;
    machine.fake.fail_next(Call::FindMadeUser);
    let ended = daemon.does(How::Delete).await;
    assert_eq!(ended.failed_step.as_deref(), Some(DELETE_HOME));
    assert_eq!(machine.times(KILL), 0);
    assert!(machine.home().exists());
    daemon.succeeds(How::Delete).await;
    machine.assert_account_gone(&daemon, "the system answers again");
}

#[tokio::test]
async fn sto_26_sto_21_without_its_volume_an_account_goes_and_its_home_stays() {
    for something_there in [false, true] {
        let (machine, daemon) = machine_with_account().await;
        machine.use_home();
        let uid = machine.account_uid().unwrap();
        machine.unplug();
        if something_there {
            fs::create_dir_all(machine.home()).unwrap();
            fs::write(machine.home().join("theirs"), "").unwrap();
        }
        let files = machine.everything();
        let (managed, name) = (&daemon.managed, builds());
        let checked = managed.check_deletion(&daemon.operations, &name, true);
        let checked = checked.await.unwrap();
        assert_eq!((checked.home, checked.home_bytes), (machine.home(), None));

        let ended = daemon.succeeds(How::Leave).await;

        let steps: Vec<_> = ended.steps.iter().map(|step| &*step.name).collect();
        assert_eq!(steps, [DELETE_USER, DELETE_RECORD]);
        assert_eq!(daemon.account(), None);
        assert_eq!(machine.fake.made_user(USER), None);
        assert_eq!(machine.everything(), files);
        // What jobs left running is ended, in a directory that is always there. Nothing else runs.
        let ran = machine.fake.ran();
        assert_eq!(ran.len(), 1, "{ran:?}");
        assert_eq!(
            (&ran[0].user, &ran[0].args[..]),
            (&RunAs::Id(uid), &KILL_ALL.map(Into::into)[..])
        );
        assert_eq!(ran[0].working_dir, Path::new("/"));
    }
}

#[tokio::test]
async fn sto_26_a_home_is_left_only_while_the_storage_root_is_not_there() {
    let (machine, daemon) = machine_with_account().await;
    let check = async |leave_data| {
        let (managed, name) = (&daemon.managed, builds());
        let checked = managed.check_deletion(&daemon.operations, &name, leave_data);
        checked.await.map(drop)
    };
    for refused in [check(true).await, daemon.start(How::Leave).await.map(drop)] {
        let Err(Problem::StorageAvailable(command)) = refused else {
            panic!("{refused:?}");
        };
        assert_eq!(command, "fartlek account rm builds");
    }
    machine.assert_account_whole(&daemon, "refused");
    machine.unplug();
    for refused in [
        check(false).await,
        daemon.start(How::Delete).await.map(drop),
    ] {
        let Err(Problem::StorageUnavailable(unavailable)) = refused else {
            panic!("{refused:?}");
        };
        let next = unavailable.next;
        let command = "`fartlek account rm builds --leave-data`";
        assert!(next.contains(command), "{next}");
    }
}

/// Fails each call that it makes, and kills the daemon at each. The same command finishes it, also
/// when it was an ordinary one that had begun.
#[tokio::test]
async fn sto_26_acc_25_wherever_it_stops_the_same_command_finishes_it() {
    for dies in [false, true] {
        for when in [When::Before, When::After] {
            for calls in 0.. {
                let how = format!("dies: {dies}, {when:?} call {calls}");
                let (machine, daemon) = machine_with_account().await;
                machine.use_home();
                machine.fake.fail_next(Call::RemoveDirectory);
                assert_eq!(daemon.does(How::Delete).await.state, OperationState::Failed);
                machine.unplug();
                let files = machine.everything();
                daemon.managed.storage.check().await.unwrap_err();
                let mut reached = None;
                let untouched;
                match dies {
                    true => reached = Some(machine.fake.hang_after_calls(calls, when)),
                    false => machine.fake.fail_after_calls(calls, when),
                }
                let id = daemon.start(How::Leave).await.unwrap();
                let daemon = match reached {
                    None => {
                        daemon.end(id).await;
                        untouched = machine.fake.forget_countdown();
                        daemon
                    }
                    Some(reached) => {
                        tokio::select! {
                            _ = reached => {}
                            _ = daemon.end(id) => {}
                        }
                        daemon.die().await;
                        untouched = machine.fake.forget_countdown();
                        let next = machine.daemon().await;
                        let ended = next.end(id).await;
                        assert_eq!(ended.state, OperationState::Succeeded, "{how}");
                        next
                    }
                };
                if daemon.account().is_some() {
                    daemon.succeeds(How::Leave).await;
                }
                assert_eq!(daemon.account(), None, "{how}");
                assert_eq!(machine.fake.made_user(USER), None, "{how}");
                assert_eq!(machine.everything(), files, "{how}");
                if untouched {
                    break;
                }
            }
        }
    }
}

/// P-12 says that `doctor` reports a user that took the place of the account's (ACC-45). It does so by
/// the id alone, so it does not notice one that has the same id. Such a runner works, as somebody whom
/// Fartlek did not make.
#[tokio::test]
async fn acc_21_acc_45_a_user_that_took_the_name_is_reported_only_if_its_id_is_another() {
    for same_id in [false, true] {
        let (machine, daemon) = machine_with_account().await;
        assert_eq!(daemon.use_account().await, RunnerAdded::Added);
        let mut runner = daemon.runner();
        runner.uid = machine.account_uid();
        daemon.put(runner).await;
        let mut stranger = machine.take_mark_off();
        if !same_id {
            stranger.uid += 100;
            machine.fake.put_user(stranger.clone());
        }
        let users = machine.fake.platform().accounts;
        let hub = daemon.operations.hub();
        let used = crate::accounts::usable_user(&*users, hub, &builds()).await;
        assert_eq!(used.unwrap(), stranger, "runners start as that one");
        let reported: &[&str] = if same_id { &[] } else { &["ACC-45"] };
        let found = machine.look(&daemon).await.findings;
        let rules: Vec<_> = found.iter().map(|finding| finding.rule).collect();
        assert_eq!(rules, reported);
    }
}

/// P-12 says that only `rm` can finish if somebody else has the id by now. That is so for an account
/// that was half created. For one that was half deleted, `create` can too, because the new account gets
/// an id of its own.
#[tokio::test]
async fn acc_25_whether_create_can_finish_once_the_id_is_somebody_else_s() {
    for first in [How::Create, How::Delete] {
        let machine = machine().await;
        let daemon = machine.daemon().await;
        match first {
            How::Create => machine.fake.fail_next(Call::GiveDirectory),
            _ => {
                daemon.succeeds(How::Create).await;
                machine.fake.fail_next(Call::RemoveDirectory);
            }
        }
        assert_eq!(daemon.does(first).await.state, OperationState::Failed);
        let before = daemon.account().unwrap().1;
        let mut user = machine.take_mark_off();
        machine.fake.remove_user(USER);
        user.name = "somebody".to_owned();
        machine.fake.put_user(user.clone());

        let ended_before = machine.times(KILL);
        let created = daemon.does(How::Create).await.state;
        if first == How::Create {
            assert_eq!(created, OperationState::Failed);
            daemon.succeeds(How::Delete).await;
            machine.assert_account_gone(&daemon, "half created");
        } else {
            assert_eq!(created, OperationState::Succeeded);
            machine.assert_account_whole(&daemon, "half deleted");
            assert_ne!(machine.account_uid(), Some(user.uid));
            // It does have one thing of the old one, which nobody sees: its user's mark.
            assert_eq!(daemon.account().unwrap().1.mark, before.mark);
        }
        assert!(machine.fake.users().contains(&user), "it is left alone");
        assert_eq!(machine.times(KILL), ended_before);
    }
}

/// Its runners' directories and its home belong to the id that it had.
#[tokio::test]
async fn acc_13_acc_25_an_account_whose_user_has_gone_gets_it_back() {
    let machine = machine().await;
    let daemon = machine.daemon().await;
    // Another user has the first id for as long as this account's is made. After that, it is free.
    let first = ManagedUser {
        name: "_first".to_owned(),
        mark: Mark::new(2),
        home: machine.dir.path().join("first"),
        uid: None,
    };
    machine.fake.half_make_user(&first).unwrap();
    daemon.succeeds(How::Create).await;
    machine.fake.remove_user("_first");
    let accounts = Accounts::new(
        machine.fake.platform().accounts,
        daemon.managed.store.clone(),
        &daemon.operations,
    );
    assert_eq!(daemon.use_account().await, RunnerAdded::Added);
    let uid = machine.account_uid();
    machine.fake.remove_user(USER);
    accounts.look().await;
    let missing = State::Blocked(Blocked::AccountMissing);
    assert_eq!(*daemon.runner().state(), missing);

    daemon.succeeds(How::Create).await;
    machine.assert_account_whole(&daemon, "it is back");
    assert_eq!(machine.account_uid(), uid);
    accounts.look().await;
    assert_ne!(*daemon.runner().state(), missing);
}

/// Then the id is somebody else's, and only what is in the home is still the account's.
#[tokio::test]
async fn acc_24_run_98_nothing_of_whoever_has_the_id_now_is_ended() {
    let (machine, daemon) = machine_with_account().await;
    machine.use_home();
    let user = machine.fake.users().into_iter().find(|u| u.name == USER);
    machine.fake.remove_user(USER);
    machine.fake.put_user(User {
        name: "somebody".to_owned(),
        ..user.unwrap()
    });
    let failure = daemon.does(How::Create).await.failure;
    assert!(failure.is_some(), "the id is taken");

    daemon.succeeds(How::Delete).await;
    machine.assert_account_gone(&daemon, "the id is somebody else's");
    assert_eq!(machine.times(KILL), 0);
    let mut users = machine.fake.users().into_iter();
    assert!(users.any(|user| user.name == "somebody"));
}

#[tokio::test]
async fn acc_24_it_is_known_how_much_would_go() {
    let (machine, daemon) = machine_with_account().await;
    let name = builds();
    let count = async || {
        let checked = daemon
            .managed
            .check_deletion(&daemon.operations, &name, false);
        checked.await.unwrap().home_bytes
    };
    assert_eq!(count().await, Some(0));
    machine.use_home();
    // The link is not followed, and is as long as the path in it.
    assert!(count().await.unwrap() >= 3 * 1024);
    let uid = machine.account_uid().unwrap();
    let ran = machine.fake.ran();
    assert!(ran.iter().all(|ran| ran.user == RunAs::Id(uid)), "{ran:?}");
    // A person can still decide without it.
    machine.fake.fail_next(Call::Run);
    assert_eq!(count().await, None);
    machine.assert_account_whole(&daemon, "looking changes nothing");
}

#[tokio::test]
async fn acc_2_acc_27_an_account_that_was_adopted_is_none_of_this() {
    let machine = machine().await;
    let daemon = machine.daemon().await;
    let ci = AccountName::parse("ci").unwrap();
    let before = machine.fake.users();
    let (managed, operations) = (&daemon.managed, &daemon.operations);
    let created = managed.create(operations, ci.clone(), None, nick()).await;
    assert!(matches!(created, Err(Problem::Invalid(_))), "{created:?}");
    let deleted = managed.delete(operations, ci, false, nick()).await;
    assert!(matches!(deleted, Err(Problem::OtherAccountKind { .. })));
    assert_eq!(machine.fake.users(), before);
}

#[tokio::test]
async fn dmn_41_one_operation_at_a_time_changes_an_account() {
    let (machine, daemon) = machine_with_account().await;
    let _reached = machine.fake.hang_after_calls(0, When::Before);
    let id = daemon.start(How::Delete).await.unwrap();
    for how in [How::Create, How::Delete] {
        let refused = daemon.start(how).await;
        assert!(matches!(refused, Err(Problem::Busy(Some(holder))) if holder == id));
    }
    let name = builds();
    let checked = daemon
        .managed
        .check_deletion(&daemon.operations, &name, false);
    assert!(matches!(checked.await.err(), Some(Problem::Busy(_))));
}
