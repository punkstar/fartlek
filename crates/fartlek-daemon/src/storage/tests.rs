use std::collections::BTreeSet;
use std::os::unix::fs::{MetadataExt, symlink};

use fartlek_core::account::AccountName;
use fartlek_core::operation::{Failure, OperationState};
use fartlek_core::runner::Run;
use fartlek_platform::ProcessIds;
use fartlek_platform::fake::{Call, FakePlatform};
use tempfile::TempDir;

use super::*;
use crate::adding::tests::{Daemon, Machine, machine, nick};
use crate::removing::tests::machine_with_runner;

impl Machine {
    pub fn data(&self) -> PathBuf {
        self.dir.path().join("data")
    }
}

impl Daemon {
    /// Creates the account `builds`.
    pub async fn create_account(&self) -> Option<Failure> {
        let name = AccountName::parse("builds").unwrap();
        let id = self.managed.create(&self.operations, name, nick());
        self.end(id.await.unwrap()).await.failure
    }
}

async fn open(dir: &TempDir, fake: &FakePlatform) -> Result<Storage, Error> {
    let store = Store::open(dir.path()).await.unwrap();
    let volumes = fake.platform().volumes;
    Storage::open(&store, &*volumes, &dir.path().join("data")).await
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
        ("runners", 0o711),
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
        // Really giving something away takes root, so the machine only writes down that it did.
        let uid = fs::symlink_metadata(&path).unwrap().uid();
        assert_eq!(uid, ProcessIds::current().uid, "{dir}");
        let given = machine.fake.owner(&path);
        assert_eq!(given.is_some(), expected == 0o700, "{dir}");
    }
    // One that was loosened is put right before it is used.
    fs::set_permissions(data.join("runners"), Permissions::from_mode(0o777)).unwrap();
    daemon.stop_now().await;
    daemon.start_again().await;
    assert_eq!(mode(&data.join("runners")), 0o711);
}

/// A daemon that stops before it could write down what it made is followed by one that goes on.
#[tokio::test]
async fn sto_11_a_storage_root_that_was_half_made_is_finished() {
    let (dir, fake) = empty();
    fake.fail_next(Call::HoldingVolume);
    open(&dir, &fake).await.unwrap_err();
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

/// Everything that puts something into the storage root is tried, and nothing of it is there after.
#[tokio::test]
async fn sto_21_a_storage_root_that_is_gone_is_not_made_again() {
    // It is gone, or its volume is, and what is left is where that was mounted.
    for mounted_there in [false, true] {
        let first = machine().await;
        first.daemon().await.die().await;
        let data = first.data();
        fs::remove_dir_all(&data).unwrap();
        if mounted_there {
            fs::create_dir(&data).unwrap();
        }
        let machine = Machine {
            run: Run::Running,
            ..first
        };
        let daemon = machine.daemon().await;
        let added = daemon.add_and_wait(&machine, false).await;
        let failures = [
            added.failure.unwrap(),
            daemon.create_account().await.unwrap(),
        ];
        for failure in &failures {
            let why = "Fartlek's storage root is not there now";
            assert!(failure.why.contains(why), "{failure:?}");
            assert!(failure.next.contains("mounted"), "{failure:?}");
        }
        daemon.look().await;
        daemon.die().await;
        machine.daemon().await;
        assert_eq!(data.exists(), mounted_there);
        if mounted_there {
            assert_eq!(names(&data), BTreeSet::new());
        }
    }
}

/// A volume with another storage root is mounted there.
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
    assert_eq!(after, BTreeSet::new());
    let data = machine.data();
    for (dir, inside) in [("runners", "web"), ("logs", "web"), ("homes", "builds")] {
        assert_eq!(names(&data.join(dir)), [inside.to_owned()].into());
    }
    assert_eq!(names(&data.join("cache/runner")).len(), 1);
}
