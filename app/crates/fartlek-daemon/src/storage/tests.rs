use std::collections::BTreeSet;
use std::os::unix::fs::{MetadataExt, symlink};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use fartlek_core::account::AccountName;
use fartlek_core::operation::{Failure, OperationState};
use fartlek_core::runner::{Failed, Run, State};
use fartlek_core::storage::Unavailable;
use fartlek_platform::ProcessIds;
use fartlek_platform::fake::{Call, FakePlatform, When};
use tempfile::TempDir;

use super::*;
use crate::adding::tests::{Daemon, Machine, app, machine, nick, web};
use crate::packages;
use crate::problem::Problem;
use crate::removing::tests::machine_with_runner;
use crate::running::Change;

impl Machine {
    pub fn data(&self) -> PathBuf {
        self.dir.path().join("data")
    }
}

impl Daemon {
    /// Creates the account `builds`.
    pub async fn create_account(&self) -> Option<Failure> {
        let id = self
            .managed
            .create(&self.operations, builds(), None, nick());
        self.end(id.await.unwrap()).await.failure
    }
}

/// What there is where the storage root was.
fn made_at(data: &Path) -> Vec<PathBuf> {
    let there = data.exists().then(|| data.to_owned());
    let inside = fs::read_dir(data).into_iter().flatten();
    let inside = inside.map(|entry| entry.unwrap().path());
    there.into_iter().chain(inside).collect()
}

fn builds() -> AccountName {
    AccountName::parse("builds").unwrap()
}

async fn open(dir: &TempDir, fake: &FakePlatform) -> Result<Storage, Error> {
    let store = Store::open(dir.path()).await.unwrap();
    let volumes = fake.platform().volumes;
    Storage::open(&store, &volumes, &dir.path().join("data")).await
}

fn empty() -> (TempDir, FakePlatform) {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakePlatform::new(dir.path()).unwrap();
    (dir, fake)
}

fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().mode() & 0o7777
}

fn names(dir: &Path) -> BTreeSet<String> {
    let entries = fs::read_dir(dir).unwrap();
    let name = |entry: io::Result<fs::DirEntry>| entry.unwrap().file_name().into_string();
    entries.map(|entry| name(entry).unwrap()).collect()
}

#[tokio::test]
async fn sto_1_sto_11_a_machine_that_never_had_one_gets_the_default() {
    let (dir, fake) = empty();
    let storage = open(&dir, &fake).await.unwrap();
    let data = dir.path().join("data");
    assert_eq!(storage.root().path(), data);
    let expected = [".fartlek-storage", "cache", "homes", "logs", "runners"];
    assert_eq!(names(&data), expected.map(str::to_owned).into());
    let record = storage.record();
    assert_eq!(read_marker(&record.root), Marker::Id(record.id.clone()));
    assert_eq!(record.volume, "pretend-disk");
    // It is the same one for every daemon after that.
    let again = open(&dir, &fake).await.unwrap();
    assert_eq!(again.record(), record);
    // Two machines have two.
    let (dir, fake) = empty();
    let other = open(&dir, &fake).await.unwrap();
    assert_ne!(other.record().id, record.id);
}

#[tokio::test]
async fn sto_2_everything_directly_inside_is_root_s_and_what_is_an_account_s_is_closed() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    assert_eq!(daemon.create_account().await, None);
    let data = machine.data();
    for (dir, expected) in [
        ("", 0o755),
        ("runners", 0o755),
        ("homes", 0o711),
        ("logs", 0o711),
        ("cache", 0o755),
        ("cache/runner", 0o755),
        (".fartlek-storage", 0o644),
        ("runners/web", 0o700),
        ("homes/builds", 0o700),
    ] {
        let path = data.join(dir);
        assert_eq!(mode(&path), expected, "{dir}");
        // Really giving something away takes root. Otherwise the machine only writes down that it did.
        let uid = fs::symlink_metadata(&path).unwrap().uid();
        let given = machine.fake.owner(&path);
        let me = ProcessIds::current();
        let owner = given.filter(|_| me.is_root()).unwrap_or(me.uid);
        assert_eq!(uid, owner, "{dir}");
        assert_eq!(given.is_some(), expected == 0o700, "{dir}");
    }
    // One that was loosened is put right before it is used.
    fs::set_permissions(data.join("runners"), Permissions::from_mode(0o777)).unwrap();
    daemon.stop_now().await;
    daemon.start_again().await;
    assert_eq!(mode(&data.join("runners")), 0o755);
    // As GitHub's runner does before anything else, up to what is not Fartlek's.
    for above in data.join("runners/web").ancestors().skip(1).take(3) {
        assert_eq!(mode(above) & 0o005, 0o005, "{above:?} cannot be listed");
    }
}

/// A daemon that stops before it could write down what it made is followed by one that goes on.
#[tokio::test]
async fn sto_11_a_storage_root_that_was_half_made_is_finished() {
    let (dir, fake) = empty();
    fake.fail_next(Call::HoldingVolume);
    assert!(open(&dir, &fake).await.is_err());
    let root = dir.path().join("data");
    let root = StorageRoot::parse(root.to_str().unwrap()).unwrap();
    let Marker::Id(id) = read_marker(&root) else {
        panic!("it was marked");
    };
    // And one that was there before there were markers.
    let storage = open(&dir, &fake).await.unwrap();
    assert_eq!(storage.record().id, id);

    let (dir, fake) = empty();
    fs::create_dir_all(dir.path().join("data/runners/left")).unwrap();
    open(&dir, &fake).await.unwrap().prepare().unwrap();
    assert!(dir.path().join("data/runners/left").exists());
}

/// Everything that needs runners' files is asked for, and nothing on the machine is touched by it. It is
/// refused before it has begun, so there is nothing to put right afterwards.
#[tokio::test]
async fn sto_21_sto_22_what_needs_the_storage_root_is_refused_and_nothing_is_made() {
    // Its volume is gone, or what is left is where that was mounted.
    for something_there in [false, true] {
        let (machine, daemon) = machine_with_runner(Run::Running).await;
        assert_eq!(daemon.create_account().await, None);
        machine.unplug();
        if something_there {
            fs::create_dir(machine.data()).unwrap();
        }
        daemon.look().await;
        let before = (daemon.runner(), machine.everything(), machine.fake.ran());
        let accounts = daemon.operations.hub().accounts();
        let unchanged = |what: &str| {
            let after = (daemon.runner(), machine.everything(), machine.fake.ran());
            assert_eq!(after, before, "{what}");
            assert_eq!(daemon.operations.hub().accounts(), accounts, "{what}");
            assert_eq!(daemon.operations.hub().runners().len(), 1, "{what}");
        };
        let name = |name: &str| AccountName::parse(name).unwrap();
        let (managed, operations) = (&daemon.managed, &daemon.operations);
        let checked = managed.check_creation(&name("more")).await.map(drop);
        let checked_deletion = managed
            .check_deletion(operations, &name("builds"), false)
            .await;
        for (what, refused) in [
            ("add", daemon.add_another(&machine).await.map(drop)),
            ("check rm", daemon.look_at_removal(true).await.map(drop)),
            ("rm", daemon.ask_to_remove(false).await.map(drop)),
            ("rm --local", daemon.ask_to_remove(true).await.map(drop)),
            ("check account create", checked),
            ("check account rm", checked_deletion.map(drop)),
            (
                "account create",
                managed
                    .create(operations, name("more"), None, nick())
                    .await
                    .map(drop),
            ),
            (
                "account create, to finish it",
                managed
                    .create(operations, name("builds"), None, nick())
                    .await
                    .map(drop),
            ),
            (
                "account rm",
                managed
                    .delete(operations, name("builds"), false, nick())
                    .await
                    .map(drop),
            ),
        ] {
            let Err(Problem::StorageUnavailable(Unavailable { why, next })) = refused else {
                panic!("{what}: {refused:?}");
            };
            assert!(why.contains("not there now"), "{what}: {why}");
            assert!(next.contains("connect that volume"), "{what}: {next}");
            unchanged(what);
        }
        // Nobody asked GitHub for the package either.
        let package = daemon.adder.packages().get(None).await;
        assert!(matches!(package, Err(packages::Error::Storage(_))));
        unchanged("a download");

        if something_there {
            fs::remove_dir(machine.data()).unwrap();
        }
        machine.plug_in();
        daemon.look().await;
        assert!(machine.runs().await);
        let removed = daemon.remove(&machine).await;
        assert_eq!(removed.state, OperationState::Succeeded, "{removed:?}");
    }
}

/// A repair is refused too, after a look at whether there is anything to repair.
#[tokio::test]
async fn sto_22_a_repair_waits_for_the_volume_and_the_runner_stays_as_it_was() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    let refused = daemon.look_at_repair().await;
    assert!(matches!(refused, Err(Problem::NotReady { .. })));
    let mut runner = daemon.runner();
    let state = State::Failed {
        reason: Failed::RegistrationLost,
        why: "GitHub forgot it".to_owned(),
    };
    runner.enter(state, SystemTime::now());
    daemon.put(runner).await;
    daemon.look().await;
    machine.unplug();
    let before = (daemon.runner(), machine.everything());
    let refused = daemon.look_at_repair().await;
    assert!(matches!(refused, Err(Problem::StorageUnavailable(_))));
    let refused = daemon.repair_with_a_new_token(&machine).await;
    assert!(matches!(refused, Err(Problem::StorageUnavailable(_))));
    daemon.look().await;
    assert_eq!((daemon.runner(), machine.everything()), before);
    machine.plug_in();
    let repaired = daemon.repair_with_a_new_token(&machine).await.unwrap();
    let repaired = daemon.end(repaired).await;
    assert_eq!(repaired.state, OperationState::Succeeded, "{repaired:?}");
}

/// What can be going on when the volume goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Doing {
    Adding,
    Starting,
    Repairing,
    Removing,
    CreatingAccount,
    DeletingAccount,
}

/// The volume goes at every moment at which any of this asks the operating system for something, and
/// comes back later. Nothing is made where it was, nothing that needs it says that it worked, and a
/// person can finish it with the command that the message or the runner's state names (RUN-5).
#[tokio::test]
async fn sto_21_sto_22_run_5_whenever_the_volume_goes_there_is_a_way_on_once_it_is_back() {
    use Doing::*;
    for doing in [
        Adding,
        Starting,
        Repairing,
        Removing,
        CreatingAccount,
        DeletingAccount,
    ] {
        for when in [When::Before, When::After] {
            for calls in 0.. {
                let how = format!("{doing:?}, {when:?} call {calls}");
                let machine = Machine {
                    run: Run::Running,
                    ..machine().await
                };
                let daemon = machine.daemon().await;
                match doing {
                    Adding | CreatingAccount => {}
                    DeletingAccount => assert_eq!(daemon.create_account().await, None),
                    Starting | Repairing | Removing => {
                        daemon.add_and_wait(&machine, false).await;
                        daemon.stop_now().await;
                    }
                }
                if doing == Repairing {
                    let mut runner = daemon.runner();
                    let state = State::Failed {
                        reason: Failed::RegistrationLost,
                        why: "GitHub forgot it".to_owned(),
                    };
                    runner.enter(state, SystemTime::now());
                    runner.settings.run = Run::Running;
                    daemon.put(runner).await;
                }
                if doing == Removing {
                    machine.github.lose_runner(&app(), "web");
                }
                let data = machine.data();
                let went = Arc::new(AtomicBool::new(false));
                let goes = went.clone();
                machine.fake.act_after_calls(calls, when, move |machine| {
                    machine.take_volume_away(&data).unwrap();
                    goes.store(true, Ordering::Relaxed);
                });
                let started = match doing {
                    Adding => daemon.add_web(&machine).await,
                    Starting => daemon.change(Change::Start).await,
                    Repairing => daemon.repair_with_a_new_token(&machine).await,
                    Removing => daemon.ask_to_remove(false).await,
                    CreatingAccount => {
                        daemon
                            .managed
                            .create(&daemon.operations, builds(), None, nick())
                            .await
                    }
                    DeletingAccount => {
                        daemon
                            .managed
                            .delete(&daemon.operations, builds(), false, nick())
                            .await
                    }
                };
                let failure = match started {
                    Ok(id) => daemon.end(id).await.failure,
                    Err(Problem::StorageUnavailable(_)) => None,
                    Err(problem) => panic!("{how}: {problem:?}"),
                };
                if machine.fake.forget_countdown() {
                    // It was done before the volume went.
                    assert_eq!(failure, None, "{how}");
                    break;
                }
                if !went.load(Ordering::Relaxed) {
                    // That call says no by itself, as when there is no service to remove.
                    assert_eq!(when, When::After, "{how}");
                    continue;
                }
                assert_eq!(made_at(&machine.data()), [] as [PathBuf; 0], "{how}");
                if let Some(failure) = &failure {
                    assert!(failure.why.contains("not there now"), "{how}: {failure:?}");
                    assert!(failure.next.contains("connect that volume"), "{how}");
                }
                daemon.look().await;
                assert_eq!(machine.fake.service(&web()), None, "{how}");
                assert_eq!(made_at(&machine.data()), [] as [PathBuf; 0], "{how}");

                machine.plug_in();
                daemon.look().await;
                let hub = daemon.operations.hub();
                match doing {
                    CreatingAccount => {
                        assert_eq!(daemon.create_account().await, None, "{how}");
                        assert!(machine.data().join("homes/builds").is_dir(), "{how}");
                    }
                    DeletingAccount => {
                        let deleted =
                            daemon
                                .managed
                                .delete(&daemon.operations, builds(), false, nick());
                        if let Ok(id) = deleted.await {
                            assert_eq!(daemon.end(id).await.failure, None, "{how}");
                        }
                        assert!(hub.account(&builds()).is_none(), "{how}");
                        assert!(!machine.data().join("homes/builds").exists(), "{how}");
                    }
                    Removing => {
                        if hub.runner("web").is_some() {
                            assert_eq!(daemon.remove(&machine).await.failure, None, "{how}");
                        }
                        assert!(hub.runner("web").is_none(), "{how}");
                        assert!(!machine.runner_dir().exists(), "{how}");
                        assert!(!machine.log_dir().exists(), "{how}");
                    }
                    Adding | Starting | Repairing => {
                        if hub.runner("web").is_none() {
                            // It was refused before it had begun.
                            daemon.add_and_wait(&machine, false).await;
                        }
                        match daemon.runner().state() {
                            State::Failed { .. } => {
                                let repaired = daemon.repair_with_a_new_token(&machine).await;
                                let repaired = daemon.end(repaired.unwrap()).await;
                                assert_eq!(repaired.failure, None, "{how}");
                            }
                            // It was refused, and is as it was.
                            State::Stopped => daemon.start_again().await,
                            state => assert_eq!(*state, State::Starting, "{how}"),
                        }
                        assert!(machine.runs().await, "{how}");
                        assert!(machine.runner_dir().is_dir(), "{how}");
                    }
                }
            }
        }
    }
}

/// The machine is started again in the middle of a removal, and there is another volume at the place of
/// the one that is late. What is on that is not deleted in place of what was meant.
#[tokio::test]
async fn sto_22_dmn_42_a_removal_that_goes_on_without_its_volume_deletes_nothing_else() {
    for account in [false, true] {
        let (machine, daemon) = machine_with_runner(Run::Stopped).await;
        assert_eq!(daemon.create_account().await, None);
        machine.github.lose_runner(&app(), "web");
        machine.fake.fail_always(Call::RemoveDirectory);
        let ask = async |daemon: &Daemon| match account {
            false => daemon.ask_to_remove(false).await.unwrap(),
            true => {
                let deleting = daemon
                    .managed
                    .delete(&daemon.operations, builds(), false, nick());
                deleting.await.unwrap()
            }
        };
        let id = ask(&daemon).await;
        daemon.end(id).await.failure.expect("it could not go on");
        machine.fake.recover(Call::RemoveDirectory);
        // The next one gets as far as to be accepted.
        let reached = machine.fake.hang_after_calls(0, When::Before);
        let id = ask(&daemon).await;
        reached.await.unwrap();
        daemon.die().await;
        machine.unplug();
        let theirs =
            ["runners/web", "homes/builds", "logs/web"].map(|dir| machine.data().join(dir));
        for dir in &theirs {
            fs::create_dir_all(dir).unwrap();
        }
        let files = machine.everything();

        let daemon = machine.daemon().await;
        let failure = daemon.end(id).await.failure.expect("it cannot go on");
        assert!(failure.why.contains("not there now"), "{failure:?}");
        assert_eq!(machine.everything(), files);

        fs::remove_dir_all(machine.data()).unwrap();
        machine.plug_in();
        daemon.storage.check().await.unwrap();
        let id = ask(&daemon).await;
        assert_eq!(daemon.end(id).await.failure, None);
        let gone = if account { &theirs[1] } else { &theirs[0] };
        assert!(!gone.exists());
    }
}

/// A volume with another storage root is mounted there.
/// As macOS answers when nobody has allowed Fartlek to use an external disk (spike S-2).
#[test]
fn sto_33_a_marker_that_the_privacy_protection_hides_is_told_from_one_without_rights() {
    let read = |errno: Errno| read_marker_from(Path::new("/Volumes/Data/m"), || Err(errno.into()));
    assert_eq!(read(Errno::PERM), Marker::RefusedByPrivacy);
    assert!(matches!(read(Errno::ACCESS), Marker::Wrong(_)));
    assert_eq!(read(Errno::NOENT), Marker::Absent);
}

#[tokio::test]
async fn sto_21_nothing_is_put_into_another_storage_root() {
    let (dir, fake) = empty();
    let storage = open(&dir, &fake).await.unwrap();
    let root = storage.root();
    let inside = [
        root.runners(),
        root.homes(),
        root.logs(),
        root.packages(),
        root.cache(),
    ];
    for dir in inside {
        fs::remove_dir(dir).unwrap();
    }
    let marked = |text: &str| fs::write(root.marker(), text).unwrap();
    for wrong in [&*StorageId::new(1).marker(), "", "hello"] {
        marked(wrong);
        storage.prepare().unwrap_err();
        assert_eq!(names(root.path()).len(), 1, "{wrong:?}");
    }
    // A link in the marker's place is not followed.
    let elsewhere = dir.path().join("elsewhere");
    fs::rename(root.marker(), &elsewhere).unwrap();
    fs::write(&elsewhere, storage.record().id.marker()).unwrap();
    symlink(&elsewhere, root.marker()).unwrap();
    storage.prepare().unwrap_err();
    fs::remove_file(root.marker()).unwrap();
    marked(&storage.record().id.marker());
    storage.prepare().unwrap();
    assert_eq!(names(root.path()).len(), 5);
}

#[tokio::test]
async fn sto_2_a_link_in_place_of_a_directory_is_not_followed() {
    let (dir, fake) = empty();
    let storage = open(&dir, &fake).await.unwrap();
    let elsewhere = dir.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    fs::set_permissions(&elsewhere, Permissions::from_mode(0o700)).unwrap();
    let homes = storage.root().homes();
    fs::remove_dir(&homes).unwrap();
    symlink(&elsewhere, &homes).unwrap();
    let refused = storage.prepare().unwrap_err().to_string();
    assert!(refused.contains("it is not a directory"), "{refused}");
    assert_eq!(mode(&elsewhere), 0o700);
}

#[tokio::test]
async fn sto_4_runner_data_goes_nowhere_else() {
    let empty = machine().await;
    let daemon = empty.daemon().await;
    let before = names(empty.dir.path());
    let machine = Machine {
        run: Run::Running,
        ..empty
    };
    let added = daemon.add_and_wait(&machine, false).await;
    assert_eq!(added.state, OperationState::Succeeded, "{added:?}");
    assert_eq!(daemon.create_account().await, None);
    daemon.look().await;
    let mut after = names(machine.dir.path());
    // Where the pretend machine writes down whose a directory is, and which users there are.
    after.retain(|name| !["owners", "users.json"].contains(&&**name) && !before.contains(name));
    // STO-27: what the service manager catches is no runner's data, and may not be there.
    assert_eq!(after, ["services".to_owned()].into());
    let caught = names(&machine.dir.path().join("services"));
    assert_eq!(caught, ["web.log".to_owned()].into());
    let data = machine.data();
    for (dir, inside) in [("runners", "web"), ("logs", "web"), ("homes", "builds")] {
        assert_eq!(names(&data.join(dir)), [inside.to_owned()].into());
    }
    assert_eq!(names(&data.join("cache/runner")).len(), 1);
}

/// P-12 says that running the command again finishes an operation that the storage was taken from. For
/// `add` it is another command: the runner is recorded already, so its name is taken, and the message
/// names `fartlek repair`.
#[tokio::test]
async fn sto_22_an_add_that_lost_its_volume_is_finished_by_repair_and_not_by_add() {
    let machine = machine().await;
    let daemon = machine.daemon().await;
    let data = machine.data();
    machine
        .fake
        .act_after_calls(3, When::After, move |machine| {
            machine.take_volume_away(&data).unwrap();
        });
    let id = daemon.add_web(&machine).await.unwrap();
    let failure = daemon.end(id).await.failure.expect("its volume is gone");
    assert!(failure.why.contains("not there now"), "{failure:?}");
    assert!(failure.next.contains("`fartlek repair web`"), "{failure:?}");
    machine.plug_in();
    daemon.look().await;
    let again = daemon.add_web(&machine).await;
    assert!(
        matches!(&again, Err(Problem::Invalid(invalid)) if invalid.field == "name"),
        "{again:?}"
    );
    let repaired = daemon.repair_with_a_new_token(&machine).await.unwrap();
    assert_eq!(daemon.end(repaired).await.failure, None);
}
