use std::os::unix::fs::symlink;
use std::path::PathBuf;

use fartlek_core::operation::OperationState;
use fartlek_core::runner::Run;
use fartlek_platform::fake::{Call, FakePlatform};
use tempfile::TempDir;

use super::*;
use crate::adding::tests::{Daemon, Machine, machine};
use crate::removing::tests::machine_with_runner;

/// A machine that has a storage root, and the directory of another one, which is empty.
struct Setting {
    dir: TempDir,
    fake: FakePlatform,
    store: Store,
    storage: Storage,
}

async fn setting() -> Setting {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakePlatform::new(dir.path()).unwrap();
    let store = Store::open(dir.path()).await.unwrap();
    let volumes = fake.platform().volumes;
    let storage = Storage::open(&store, &volumes, &dir.path().join("data")).await;
    let setting = Setting {
        storage: storage.unwrap(),
        dir,
        fake,
        store,
    };
    fs::create_dir(setting.other()).unwrap();
    setting
}

impl Setting {
    fn other(&self) -> PathBuf {
        self.dir.path().join("other")
    }

    async fn choose_path(&self, path: &Path, dry_run: bool) -> Result<Choice, Problem> {
        let (platform, path) = (self.fake.platform(), path.to_str().unwrap());
        let storage = &self.storage;
        storage.choose(&self.store, &platform, path, dry_run).await
    }

    async fn choose(&self) -> Result<Choice, Problem> {
        self.choose_path(&self.other(), false).await
    }

    /// Refuses this path, asked for and only asked about, and nothing has changed.
    async fn refuses(&self, path: &Path) -> Problem {
        let before = (self.storage.record(), self.store.storage().await);
        let would = self.choose_path(path, true).await.unwrap_err();
        let problem = self.choose_path(path, false).await.unwrap_err();
        assert_eq!(format!("{would:?}"), format!("{problem:?}"));
        assert_eq!((self.storage.record(), self.store.storage().await), before);
        problem
    }

    async fn refuses_path(&self, path: &Path) -> Invalid {
        match self.refuses(path).await {
            Problem::Invalid(invalid) => {
                assert_eq!(invalid.field, "path");
                invalid
            }
            problem => panic!("{path:?}: {problem:?}"),
        }
    }
}

#[tokio::test]
async fn sto_10_sto_11_an_empty_directory_becomes_the_storage_root() {
    let setting = setting().await;
    let before = setting.storage.record();
    let would = setting.choose_path(&setting.other(), true).await.unwrap();
    assert_eq!((would.id, would.previous), (None, Some(before.clone())));
    assert_eq!(fs::read_dir(setting.other()).unwrap().count(), 0);
    assert_eq!(setting.storage.record(), before);

    let volume = Volume {
        id: "stick".to_owned(),
        mounted_at: setting.other(),
        filesystem: "apfs".to_owned(),
        is_network: false,
        ignores_ownership: false,
    };
    setting.fake.put_volume(volume);
    let chosen = setting.choose().await.unwrap();
    assert_eq!(chosen.previous, Some(before.clone()));
    let now = setting.storage.record();
    assert_eq!(
        (now.root.path(), &*now.volume),
        (&*setting.other(), "stick")
    );
    assert_eq!(chosen.id, Some(now.id.clone()));
    assert_eq!(read_marker(&now.root), Marker::Id(now.id.clone()));
    assert_eq!(setting.store.storage().await, Ok(Some((*now).clone())));
    setting.storage.prepare().unwrap();
    // The old one is as it was, and can be chosen again: it is a storage root.
    assert_eq!(read_marker(&before.root), Marker::Id(before.id.clone()));
    setting
        .choose_path(before.root.path(), false)
        .await
        .unwrap();
    assert_eq!(setting.storage.record(), before);
    // Choosing the one there is changes nothing.
    let again = setting.choose_path(before.root.path(), false).await;
    assert_eq!(again.unwrap().previous, None);
}

#[tokio::test]
async fn sto_10_what_is_no_empty_directory_is_refused_and_left_alone() {
    let setting = setting().await;
    let other = setting.other();
    let invalid = setting.refuses_path(&other.join("absent")).await;
    assert!(invalid.why.contains("there is nothing"), "{invalid:?}");
    assert!(!other.join("absent").exists(), "it was made (STO-21)");

    let file = other.join("file");
    fs::write(&file, "").unwrap();
    let invalid = setting.refuses_path(&file).await;
    assert!(invalid.why.contains("not a directory"), "{invalid:?}");
    let mode = || fs::metadata(&other).unwrap().permissions().mode() & 0o7777;
    fs::set_permissions(&other, Permissions::from_mode(0o750)).unwrap();
    let invalid = setting.refuses_path(&other).await;
    assert!(invalid.why.contains("not empty"), "{invalid:?}");
    assert!(invalid.why.contains("\"file\""), "{invalid:?}");
    assert_eq!((mode(), fs::read_dir(&other).unwrap().count()), (0o750, 1));
    fs::remove_file(&file).unwrap();

    // Something with the marker's name is no marker.
    fs::write(other.join(".fartlek-storage"), "hello").unwrap();
    setting.refuses_path(&other).await;
    fs::remove_file(other.join(".fartlek-storage")).unwrap();

    let link = setting.dir.path().join("link");
    symlink(&other, &link).unwrap();
    let invalid = setting.refuses_path(&link).await;
    assert!(invalid.why.contains("is a link"), "{invalid:?}");
    for wrong in ["other", "/tmp/../tmp"] {
        setting.refuses_path(Path::new(wrong)).await;
    }
    // Nothing outside the pretend machine is touched.
    let outside = tempfile::tempdir().unwrap();
    let invalid = setting.refuses_path(outside.path()).await;
    assert!(invalid.why.contains("outside"), "{invalid:?}");
    assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
}

/// Systems list a directory in orders of their own, and a person gets the same sentence from each. The
/// name that comes first is made neither first nor last, and is one of many, so that no such order is
/// likely to begin with it.
#[tokio::test]
async fn sto_10_a_directory_that_is_not_empty_is_refused_with_the_name_that_comes_first() {
    let setting = setting().await;
    for number in (50..100).chain(10..50) {
        fs::write(setting.other().join(format!("file-{number}")), "").unwrap();
    }
    let invalid = setting.refuses_path(&setting.other()).await;
    assert!(invalid.why.ends_with("it holds \"file-10\""), "{invalid:?}");
}

/// The person who made it can put nothing into it any more. Only root can take it from them.
#[tokio::test]
async fn sto_2_the_directory_of_a_person_becomes_root_s() {
    if !ProcessIds::current().is_root() {
        return;
    }
    let setting = setting().await;
    let other = setting.other();
    std::os::unix::fs::chown(&other, Some(65534), Some(65534)).unwrap();
    fs::set_permissions(&other, Permissions::from_mode(0o775)).unwrap();
    setting.choose_path(&other, true).await.unwrap();
    let found = || {
        let found = fs::metadata(&other).unwrap();
        (found.uid(), found.gid(), found.mode() & 0o7777)
    };
    assert_eq!(found(), (65534, 65534, 0o775));
    let before = own(&other).unwrap();
    assert_eq!(found(), (0, ProcessIds::current().gid, 0o755));
    before.restore();
    assert_eq!(found(), (65534, 65534, 0o775));
    setting.choose().await.unwrap();
    assert_eq!(found(), (0, ProcessIds::current().gid, 0o755));
}

/// Whoever can change a directory above it can put something else in its place, and a job is one of
/// them.
#[tokio::test]
async fn sto_2_a_directory_that_everybody_can_replace_is_refused() {
    let setting = setting().await;
    let above = setting.dir.path().join("above");
    let path = above.join("between/root");
    fs::create_dir_all(&path).unwrap();
    let open = |mode| fs::set_permissions(&above, Permissions::from_mode(mode)).unwrap();
    open(0o777);
    let invalid = setting.refuses_path(&path).await;
    assert!(invalid.why.contains("every user"), "{invalid:?}");
    // As `/tmp` is, where only its owner can move it.
    open(0o1777);
    setting.choose_path(&path, false).await.unwrap();
}

/// It is the owner that counts, of each directory and of each link on the way.
#[tokio::test]
async fn sto_12_a_directory_that_a_runner_s_user_can_replace_is_refused() {
    if !ProcessIds::current().is_root() {
        return;
    }
    const SOMEBODY: u32 = 65534;
    let setting = setting().await;
    let above = setting.dir.path().join("above");
    let path = above.join("between/root");
    fs::create_dir_all(&path).unwrap();
    let give = |uid| std::os::unix::fs::chown(&above, Some(uid), None).unwrap();
    give(SOMEBODY);
    let invalid = setting.refuses_path(&path).await;
    assert!(invalid.why.contains("the id 65534"), "{invalid:?}");
    assert!(invalid.next.contains("sudo chown root"), "{invalid:?}");
    give(0);

    let link = setting.dir.path().join("link");
    symlink(&above, &link).unwrap();
    std::os::unix::fs::lchown(&link, Some(SOMEBODY), None).unwrap();
    let through = link.join("between/root");
    let invalid = setting.refuses_path(&through).await;
    assert!(invalid.why.contains("/link\""), "{invalid:?}");
    std::os::unix::fs::lchown(&link, Some(0), None).unwrap();
    setting.choose_path(&through, false).await.unwrap();
    setting.choose_path(&path, false).await.unwrap();
}

/// What makes each unsuitable is in `fartlek-core`.
#[tokio::test]
async fn sto_12_a_volume_that_will_not_do_is_refused() {
    let setting = setting().await;
    let other = setting.other();
    let good = Volume {
        id: "stick".to_owned(),
        mounted_at: other.clone(),
        filesystem: "apfs".to_owned(),
        is_network: false,
        ignores_ownership: false,
    };
    let with = |filesystem: &str| Volume {
        filesystem: filesystem.to_owned(),
        ..good.clone()
    };
    let share = Volume {
        is_network: true,
        ..with("smbfs")
    };
    let ignoring = Volume {
        ignores_ownership: true,
        ..good.clone()
    };
    for (volume, says) in [
        (with("msdos"), "msdos"),
        (with("exfat"), "exfat"),
        (with("ntfs"), "ntfs"),
        (share, "network share"),
        (ignoring, "ownership is ignored"),
    ] {
        setting.fake.put_volume(volume);
        match setting.refuses(&other).await {
            Problem::UnsuitableVolume(refused) => {
                assert!(refused.why.contains(says), "{refused:?}")
            }
            problem => panic!("{says}: {problem:?}"),
        }
        assert_eq!(fs::read_dir(&other).unwrap().count(), 0);
    }
    setting.fake.put_volume(good);
    setting.choose().await.unwrap();
}

fn in_use(problem: Problem) -> (Vec<String>, Vec<String>) {
    let Problem::StorageInUse { runners, accounts } = problem else {
        panic!("{problem:?}");
    };
    let runners = runners.iter().map(ToString::to_string);
    let accounts = accounts.iter().map(ToString::to_string);
    (runners.collect(), accounts.collect())
}

impl Machine {
    async fn choose(&self, daemon: &Daemon, dry_run: bool) -> Result<Choice, Problem> {
        let other = self.dir.path().join("other");
        fs::create_dir_all(&other).unwrap();
        let store = Store::open(self.dir.path()).await.unwrap();
        let (storage, path) = (&daemon.storage, other.to_str().unwrap());
        storage
            .choose(&store, &self.fake.platform(), path, dry_run)
            .await
    }
}

#[tokio::test]
async fn sto_14_the_storage_root_stays_while_there_is_a_runner_or_a_managed_account() {
    let (machine, daemon) = machine_with_runner(Run::Stopped).await;
    assert_eq!(daemon.create_account().await, None);
    let both = (vec!["web".to_owned()], vec!["builds".to_owned()]);
    for dry_run in [true, false] {
        let refused = machine.choose(&daemon, dry_run).await;
        assert_eq!(in_use(refused.unwrap_err()), both);
    }
    let other = machine.dir.path().join("other");
    assert_eq!(fs::read_dir(&other).unwrap().count(), 0);
    let removed = daemon.remove(&machine).await;
    assert_eq!(removed.state, OperationState::Succeeded);
    let refused = machine.choose(&daemon, false).await;
    assert_eq!(in_use(refused.unwrap_err()), (vec![], both.1));

    // An account that Fartlek did not create has nothing in it.
    let machine = self::machine().await;
    let daemon = machine.daemon().await;
    machine.choose(&daemon, false).await.unwrap();
    // Everything that comes now goes there, also for the next daemon.
    let machine = Machine {
        run: Run::Running,
        ..machine
    };
    for name in ["runners", "homes", "logs"] {
        assert!(other_dir(&machine, name).is_empty());
    }
    assert_eq!(daemon.create_account().await, None);
    let added = daemon.add_and_wait(&machine, false).await;
    assert_eq!(added.state, OperationState::Succeeded, "{added:?}");
    assert_eq!(other_dir(&machine, "runners"), ["web"]);
    assert_eq!(other_dir(&machine, "homes"), ["builds"]);
    assert_eq!(other_dir(&machine, "logs"), ["web"]);
    assert_eq!(other_dir(&machine, "cache/runner").len(), 1);
    for name in ["runners", "homes", "logs", "cache/runner"] {
        let left = fs::read_dir(machine.data().join(name)).unwrap();
        assert_eq!(left.count(), 0, "{name}");
    }
    daemon.die().await;
    let daemon = machine.daemon().await;
    daemon.look().await;
    let root = daemon.storage.root();
    assert_eq!(root.path(), machine.dir.path().join("other"));
    assert_eq!(
        daemon.remove(&machine).await.state,
        OperationState::Succeeded
    );
    assert!(other_dir(&machine, "runners").is_empty());
}

fn other_dir(machine: &Machine, name: &str) -> Vec<String> {
    let dir = machine.dir.path().join("other").join(name);
    let entries = fs::read_dir(dir).unwrap().map(|entry| entry.unwrap());
    let names = entries.map(|entry| entry.file_name().into_string().unwrap());
    names.collect()
}

/// A runner that is being added is recorded with its files in the old one, or not at all.
#[tokio::test]
async fn sto_14_nothing_begins_to_use_the_old_one_while_another_is_chosen() {
    let machine = machine().await;
    let daemon = machine.daemon().await;
    let stays = daemon.storage.stays().await;
    let choosing = machine.choose(&daemon, false);
    tokio::pin!(choosing);
    // Asking what would come of it does not wait (DMN-34), and is most of the same work. So one that
    // did not wait either would be done long before all of these.
    let asking = async {
        for _ in 0..20 {
            machine.choose(&daemon, true).await.unwrap();
        }
    };
    tokio::select! {
        _ = &mut choosing => panic!("it did not wait"),
        () = asking => {}
    }
    drop(stays);
    choosing.await.unwrap();
}

/// The marker comes first, so whatever interrupts it leaves something that can be chosen again.
#[tokio::test]
async fn sto_11_a_choice_that_was_interrupted_can_be_made_again() {
    let setting = setting().await;
    let other = StorageRoot::parse(setting.other().to_str().unwrap()).unwrap();
    write_marker(&other, &StorageId::new(7)).unwrap();
    let chosen = setting.choose().await.unwrap();
    assert_eq!(chosen.id, Some(StorageId::new(7)));

    // Something is in the way of the directories, and then it is not.
    let blocked = setting.dir.path().join("blocked");
    fs::create_dir(&blocked).unwrap();
    let blocked = StorageRoot::parse(blocked.to_str().unwrap()).unwrap();
    write_marker(&blocked, &StorageId::new(8)).unwrap();
    symlink("/", blocked.homes()).unwrap();
    let refused = setting.choose_path(blocked.path(), false).await;
    assert!(matches!(refused, Err(Problem::Files(_))), "{refused:?}");
    assert_eq!(setting.storage.root(), other);
    fs::remove_file(blocked.homes()).unwrap();
    setting.choose_path(blocked.path(), false).await.unwrap();
}

#[tokio::test]
async fn sto_11_looking_says_how_the_storage_root_is_now() {
    let setting = setting().await;
    let look = async || {
        let found = setting.storage.look().await;
        let volume = found.volume.as_ref();
        (found.marker.clone(), volume.map(|volume| volume.id.clone()))
    };
    let record = setting.storage.record();
    let disk = || Some("pretend-disk".to_owned());
    assert_eq!(look().await, (Marker::Id(record.id.clone()), disk()));
    setting.fake.fail_next(Call::HoldingVolume);
    assert_eq!(look().await, (Marker::Id(record.id.clone()), None));
    fs::write(record.root.marker(), "hello").unwrap();
    assert!(matches!(look().await, (Marker::Wrong(_), Some(_))));
    fs::remove_dir_all(record.root.path()).unwrap();
    assert_eq!(look().await, (Marker::Absent, None));
    assert!(!record.root.path().exists());
}

/// A disk that is gone for good does not keep anybody from going on with another.
#[tokio::test]
async fn sto_14_sto_20_another_storage_root_can_be_chosen_while_the_old_one_is_gone() {
    let setting = setting().await;
    let old = setting.storage.record();
    setting.fake.take_volume_away(old.root.path()).unwrap();
    setting.storage.check().await.unwrap_err();
    setting.choose().await.unwrap();
    assert!(setting.storage.is_available());
    setting.storage.check().await.unwrap();
    assert!(!old.root.path().exists());
}

/// The simulation reads real directories, so no pretend machine refuses to show one.
#[test]
fn sto_33_sto_10_choosing_a_directory_that_the_privacy_protection_hides_says_what_to_allow() {
    let root = StorageRoot::parse("/Volumes/Data/fartlek").unwrap();
    let refused = |errno: rustix::io::Errno| not_listed(&root)(errno.into());
    let Problem::Invalid(Invalid { why, next, .. }) = refused(rustix::io::Errno::PERM) else {
        panic!("another problem");
    };
    assert!(why.contains("/Volumes/Data/fartlek"), "{why}");
    assert!(next.contains("Full Disk Access"), "{next}");
    assert!(next.contains(privacy::PROGRAM_ON_A_MAC), "{next}");
    assert!(next.ends_with("run the command again."), "{next}");
    let without_rights = refused(rustix::io::Errno::ACCESS);
    assert!(
        matches!(without_rights, Problem::Files(_)),
        "{without_rights:?}"
    );
}
