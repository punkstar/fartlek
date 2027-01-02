use std::os::unix::fs::{PermissionsExt, symlink};

use fartlek_core::Target;
use fartlek_core::account::{Account, AccountKind, AccountName, UserName};
use fartlek_core::runner::{Arch, Identity, Mark, Run, Runner, RunnerName, Settings, State};
use fartlek_platform::fake::FakePlatform;
use fartlek_store::Store;
use std::time::SystemTime;
use tempfile::TempDir;

use super::*;
use crate::storage::Storage;

const VERSION: &str = "2.339.0";
const PACKAGE: &str = "actions-runner-osx-arm64-2.339.0.tar.gz";

/// A machine whose daemon has gone.
struct Machine {
    dir: TempDir,
    paths: Paths,
}

/// With a store, the storage root that a machine has from the start, and a package. If `chosen` is
/// given, somebody has made that directory the storage root since, and the package is there.
async fn machine_with(chosen: Option<&str>) -> Machine {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakePlatform::new(dir.path()).unwrap();
    let platform = fake.platform();
    let paths = platform.layout.paths().unwrap();
    crate::files::prepare_directories(&paths).unwrap();
    drop(Lock::take(&paths.state_dir).unwrap());
    let store = Store::open(&paths.state_dir).await.unwrap();
    let default = paths.default_storage_root();
    let storage = Storage::open(&store, &platform.volumes, &default).await;
    let storage = storage.unwrap();
    if let Some(chosen) = chosen {
        let chosen = dir.path().join(chosen);
        fs::create_dir_all(&chosen).unwrap();
        let chosen = chosen.to_str().unwrap();
        let choice = storage.choose(&store, &platform, chosen, false).await;
        choice.unwrap();
    }
    crate::files::own_directory(&paths.services(), 0o711).unwrap();
    let packages = storage.root().packages();
    crate::files::own_directory(&packages.join(VERSION), 0o755).unwrap();
    fs::write(packages.join(VERSION).join(PACKAGE), "package").unwrap();
    for arch in Arch::ALL {
        let images = storage.root().images(arch);
        crate::files::own_directory(&images, 0o755).unwrap();
        crate::files::own_directory(&images.join("20270101000000"), 0o755).unwrap();
        fs::write(images.join("20270101000000/disk"), "disk").unwrap();
        fs::write(images.join("current"), "20270101000000").unwrap();
    }
    // What an interruption leaves.
    fs::write(packages.join(".download-1"), "pack").unwrap();
    fs::write(storage.root().path().join(".fartlek-1"), "Fart").unwrap();
    fs::write(paths.state_dir.join("store.db.copy-1-v3"), "copy").unwrap();
    Machine { dir, paths }
}

async fn machine() -> Machine {
    machine_with(None).await
}

impl Machine {
    fn path(&self, path: &str) -> PathBuf {
        self.dir.path().join(path)
    }

    /// Everything on it, with what is in each file.
    fn everything(&self) -> Vec<(PathBuf, Vec<u8>)> {
        let mut all = vec![];
        let mut dirs = vec![self.dir.path().to_owned()];
        while let Some(dir) = dirs.pop() {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                let kind = fs::symlink_metadata(&path).unwrap();
                let holds = kind.is_file().then(|| fs::read(&path).unwrap());
                if kind.is_dir() {
                    dirs.push(path.clone());
                }
                // Reading it lets SQLite add these, and a daemon writes its number into the lock.
                let name = path.file_name().unwrap().to_str().unwrap();
                if !name.starts_with("store.db-") && name != LOCK {
                    all.push((path, holds.unwrap_or_default()));
                }
            }
        }
        all.sort();
        all
    }

    async fn delete(&self) -> Files {
        delete(&self.paths).await.unwrap()
    }

    async fn store(&self) -> Store {
        Store::open(&self.paths.state_dir).await.unwrap()
    }

    async fn add_account(&self) {
        let ci = Account {
            name: AccountName::parse("ci").unwrap(),
            kind: AccountKind::Existing,
            user: UserName::parse("ci").unwrap(),
            path: None,
        };
        self.store().await.add_account(&ci, false).await.unwrap();
    }

    async fn add_runner(&self) {
        let identity = Identity::new(
            RunnerName::parse("web").unwrap(),
            Target::parse("acme/web").unwrap(),
            AccountName::parse("ci").unwrap(),
            None,
            None,
        );
        let settings = Settings::new([], [], Run::Stopped).unwrap();
        let (mark, now) = (Mark::new(1), SystemTime::now());
        let web = Runner::new(identity.unwrap(), mark, settings, State::Stopped, now, 1);
        self.store().await.add_runner(&web).await.unwrap();
    }
}

#[tokio::test]
async fn dmn_15_the_state_directory_goes_when_only_fartlek_s_own_is_left_in_it() {
    let machine = machine().await;
    let before = machine.everything();
    let found = look(&machine.paths, None).await;
    assert!(!found.stay(), "{found:?}");
    assert_eq!(machine.everything(), before, "looking changed something");

    assert_eq!(machine.delete().await, found);
    assert_eq!(machine.everything(), []);
    // Then there is nothing, and doing it again is fine.
    assert_eq!(machine.delete().await, Files::default());
}

#[tokio::test]
async fn dmn_15_whatever_is_somebody_s_keeps_everything() {
    let with_account = machine().await;
    with_account.add_account().await;
    let with_runner = machine().await;
    with_runner.add_account().await;
    with_runner.add_runner().await;
    // What is theirs is not named by itself: it goes with them.
    for dir in ["runners/web", "logs/web", "homes/ci"] {
        fs::create_dir(with_runner.path("state/data").join(dir)).unwrap();
    }
    fs::write(with_runner.path("state/services/web.log"), "").unwrap();
    for (machine, runners) in [(with_account, vec![]), (with_runner, vec!["web"])] {
        let before = machine.everything();
        let found = machine.delete().await;
        assert!(found.stay());
        assert_eq!((found.runners, found.accounts), {
            let runners = runners.into_iter().map(str::to_owned).collect();
            (runners, vec!["ci".to_owned()])
        });
        assert_eq!(found.others, <[PathBuf; 0]>::default());
        assert_eq!(machine.everything(), before);
    }
}

#[tokio::test]
async fn dmn_15_what_nobody_knows_is_named_and_keeps_everything() {
    let packages = format!("state/data/cache/runner/{VERSION}");
    for (path, is_dir) in [
        ("state/notes", false),
        ("state/services/ghost.log", false),
        ("state/data/notes", false),
        ("state/data/runners/ghost", true),
        ("state/data/homes/somebody", true),
        ("state/data/logs/ghost", true),
        ("state/data/cache/other", true),
        ("state/data/cache/runner/notes", false),
        (&format!("{packages}/notes"), false),
        // The name of something that Fartlek keeps, and not that.
        ("state/store.db.copying", true),
        ("state/data/cache/runner/2.340.0", false),
    ] {
        let machine = machine().await;
        let there = machine.path(path);
        match is_dir {
            true => fs::create_dir(&there).unwrap(),
            false => fs::write(&there, "precious").unwrap(),
        }
        let before = machine.everything();
        let found = machine.delete().await;
        assert_eq!(found.others, [there], "{found:?}");
        assert_eq!(machine.everything(), before);
    }
}

/// A runner's account can write to a directory, and has put links there that lead to somebody's files,
/// under names that Fartlek deletes. Also if that happened after everything was looked at.
#[tokio::test]
async fn dmn_15_nothing_is_deleted_through_a_link_or_where_an_account_can_write() {
    type Plant = fn(&Machine, &Path);
    let plants: [(&str, Plant); 7] = [
        // The directory of a runner that nobody knows.
        ("state/data/runners/ghost", |machine, victim| {
            let ghost = machine.path("state/data/runners/ghost");
            fs::create_dir(&ghost).unwrap();
            symlink(victim, ghost.join("cache")).unwrap();
        }),
        // One of Fartlek's own that others can write to.
        ("state/data/cache/runner/2.339.0", |machine, victim| {
            let version = machine.path("state/data/cache/runner/2.339.0");
            fs::remove_file(version.join(PACKAGE)).unwrap();
            symlink(victim.join(PACKAGE), version.join(PACKAGE)).unwrap();
            fs::set_permissions(version, fs::Permissions::from_mode(0o777)).unwrap();
        }),
        ("state/data/logs", |machine, victim| {
            let logs = machine.path("state/data/logs");
            symlink(victim, logs.join("web")).unwrap();
            fs::set_permissions(logs, fs::Permissions::from_mode(0o775)).unwrap();
        }),
        // Links in the place of what is Fartlek's.
        ("state/data/cache/runner/2.340.0", |machine, victim| {
            let version = machine.path("state/data/cache/runner/2.340.0");
            symlink(victim, version).unwrap();
        }),
        ("state/data/cache", |machine, victim| {
            let cache = machine.path("state/data/cache");
            fs::rename(&cache, machine.path("cache")).unwrap();
            symlink(victim, cache).unwrap();
        }),
        ("state/data", |machine, victim| {
            let data = machine.path("state/data");
            fs::rename(&data, machine.path("data")).unwrap();
            symlink(victim, data).unwrap();
        }),
        ("state", |machine, victim| {
            fs::rename(machine.path("state"), machine.path("real")).unwrap();
            symlink(victim, machine.path("state")).unwrap();
        }),
    ];
    for (path, plant) in plants {
        let machine = machine().await;
        // It looks like each of the places that are deleted.
        let elsewhere = tempfile::tempdir().unwrap();
        let victim = elsewhere.path();
        for dir in ["runner/2.339.0", "cache/runner/2.339.0", "logs", "data"] {
            fs::create_dir_all(victim.join(dir)).unwrap();
        }
        let files = [
            PACKAGE,
            "actions-runner-osx-arm64-2.340.0.tar.gz",
            "runner/2.339.0/actions-runner-osx-arm64-2.339.0.tar.gz",
            "cache/runner/2.339.0/actions-runner-osx-arm64-2.339.0.tar.gz",
            ".fartlek-storage",
            "daemon.lock",
        ];
        for file in files {
            fs::write(victim.join(file), "precious").unwrap();
        }
        let intact = || {
            let is = |file: &&str| fs::read(victim.join(file)).unwrap() == b"precious";
            files.iter().all(is) && victim.join("logs").is_dir() && victim.join("data").is_dir()
        };
        plant(&machine, victim);
        let before = machine.everything();
        let found = machine.delete().await;
        assert!(found.stay(), "{path}: {found:?}");
        assert!(found.others.contains(&machine.path(path)), "{found:?}");
        assert_eq!(machine.everything(), before, "{path}");
        assert!(intact(), "{path}");

        // As if it had been planted after the look that found nothing.
        let planted = machine.path(path);
        let holds = |path: &Path| fs::read_dir(path).map(Iterator::count).unwrap_or_default();
        let held = holds(&planted);
        let _ = go_through(&machine.paths, None, true);
        assert!(intact(), "{path}");
        assert!(fs::symlink_metadata(&planted).is_ok(), "{path}");
        assert_eq!(holds(&planted), held, "{path}");
    }
}

#[tokio::test]
async fn dmn_15_a_storage_root_that_somebody_chose_is_emptied_and_stays() {
    let machine = machine_with(Some("disk/fartlek")).await;
    let chosen = machine.path("disk/fartlek");
    let found = machine.delete().await;
    let expected = Chosen {
        path: chosen.clone(),
        is_there: true,
    };
    assert_eq!(found.chosen, Some(expected));
    let left: Vec<_> = machine.everything();
    let left: Vec<_> = left.iter().map(|(path, _)| path.clone()).collect();
    assert_eq!(left, [machine.path("disk"), chosen]);
}

#[tokio::test]
async fn dmn_15_what_is_somebody_s_in_a_chosen_storage_root_keeps_everything() {
    let machine = machine_with(Some("disk/fartlek")).await;
    let ghost = machine.path("disk/fartlek/runners/ghost");
    fs::create_dir(&ghost).unwrap();
    let before = machine.everything();
    assert_eq!(machine.delete().await.others, [ghost]);
    assert_eq!(machine.everything(), before);
}

/// Its volume is not there. Another storage root is mounted in its place, or nothing is.
#[tokio::test]
async fn dmn_15_a_storage_root_that_is_not_there_is_named_and_not_touched() {
    for another in [true, false] {
        let machine = machine_with(Some("disk/fartlek")).await;
        let chosen = machine.path("disk/fartlek");
        let marker = chosen.join(".fartlek-storage");
        match another {
            true => {
                let id = fartlek_core::storage::StorageId::new(1);
                fs::write(marker, id.marker()).unwrap();
            }
            false => fs::rename(machine.path("disk"), machine.path("away")).unwrap(),
        }
        let kept = |all: Vec<(PathBuf, Vec<u8>)>| -> Vec<_> {
            let state = machine.path("state");
            all.into_iter()
                .filter(|(path, _)| !path.starts_with(&state))
                .collect()
        };
        let before = kept(machine.everything());
        let found = machine.delete().await;
        let expected = Chosen {
            path: chosen,
            is_there: false,
        };
        assert_eq!(found.chosen, Some(expected));
        assert_eq!(machine.everything(), before);
    }
}

/// The store goes last of all that says something, so what is left after that is nobody's.
#[tokio::test]
async fn dmn_15_what_was_interrupted_is_finished() {
    let machine = machine().await;
    fs::remove_dir_all(machine.path("state/data")).unwrap();
    machine.delete().await;
    assert!(!machine.paths.state_dir.exists());

    let machine = self::machine().await;
    fs::remove_file(machine.path("state/store.db")).unwrap();
    machine.delete().await;
    assert!(!machine.paths.state_dir.exists());
}

#[tokio::test]
async fn dmn_15_dmn_5_nothing_is_deleted_while_a_daemon_runs_or_if_the_store_cannot_be_read() {
    let machine = machine().await;
    let before = machine.everything();
    let lock = Lock::take(&machine.paths.state_dir).unwrap();
    assert_eq!(machine.delete().await.unknown.as_deref(), Some(IN_USE));
    assert_eq!(machine.everything(), before);
    drop(lock);

    fs::write(machine.path("state/store.db"), "no database, but something").unwrap();
    let before = machine.everything();
    let found = machine.delete().await;
    let why = found.unknown.expect("why");
    assert!(why.starts_with("its database cannot be read: "), "{why}");
    assert_eq!(machine.everything(), before);
}
