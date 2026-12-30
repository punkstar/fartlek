//! Getting GitHub's runner, from a fake GitHub and into a real directory.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use fartlek_core::operation::Failure;
use fartlek_core::package::{MachineKind, NoChecksum, RunnerVersion};
use fartlek_daemon::Daemon;
use fartlek_daemon::packages::{Error, Packages};
use fartlek_daemon::storage::Storage;
use fartlek_github::Releases;
use fartlek_github::fake::{Call, FakeGitHub, Fault, PRETEND_VERSION, PretendPackage};
use fartlek_platform::fake::FakePlatform;
use fartlek_store::Store;
use tempfile::TempDir;
use tokio::net::UnixListener;

const KIND: MachineKind = MachineKind::MacArm64;

struct Machine {
    dir: TempDir,
    github: FakeGitHub,
    packages: Packages,
}

async fn machine() -> Machine {
    let dir = tempfile::tempdir().expect("a directory");
    let github = FakeGitHub::default();
    let listener = UnixListener::bind(dir.path().join("github.sock")).expect("a GitHub");
    tokio::spawn(github.clone().serve(listener));
    let packages = packages_in(&dir).await;
    Machine {
        dir,
        github,
        packages,
    }
}

/// What a daemon has that starts in this directory.
async fn packages_in(dir: &TempDir) -> Packages {
    let releases = Releases::fake(&dir.path().join("github.sock")).expect("a GitHub");
    Packages::new(releases, KIND, storage_in(dir.path()).await)
}

/// The storage root `data` in this directory, which is made if it never was.
async fn storage_in(dir: &Path) -> Storage {
    let store = Store::open(dir).await.expect("a store");
    let volumes = FakePlatform::new(dir)
        .expect("a machine")
        .platform()
        .volumes;
    let storage = Storage::open(&store, &volumes, &dir.join("data")).await;
    storage.expect("a storage root")
}

impl Machine {
    fn cache(&self) -> PathBuf {
        self.dir.path().join("data/cache/runner")
    }

    /// Everything in the cache: directories, packages and anything else.
    fn cached(&self) -> Vec<String> {
        let mut found = Vec::new();
        let mut to_visit = vec![self.cache()];
        while let Some(dir) = to_visit.pop() {
            for entry in fs::read_dir(dir).into_iter().flatten() {
                let path = entry.expect("an entry").path();
                let name = path.strip_prefix(self.cache()).expect("a path in it");
                found.push(name.to_str().expect("text").to_owned());
                if path.is_dir() {
                    to_visit.push(path);
                }
            }
        }
        found.sort();
        found
    }

    fn times(&self, call: Call) -> usize {
        let asked = self.github.asked();
        asked.iter().filter(|asked| asked.call == call).count()
    }

    async fn error(&self) -> Error {
        self.packages.get(None).await.expect_err("it worked")
    }

    /// Changes this machine's package in the newest release, and nothing else about it.
    fn edit(&self, edit: impl FnOnce(&mut PretendPackage)) {
        self.github.edit_release(newest(), |release| {
            let name = newest().package(KIND);
            let mut packages = release.packages.iter_mut();
            edit(
                packages
                    .find(|package| package.name == name)
                    .expect("a package"),
            );
        });
    }

    fn edit_notes(&self, edit: impl FnOnce(&str) -> String) {
        self.github.edit_release(newest(), |release| {
            release.notes = edit(&release.notes);
        });
    }
}

fn version(text: &str) -> RunnerVersion {
    RunnerVersion::parse(text).expect("a version")
}

fn newest() -> RunnerVersion {
    version(PRETEND_VERSION)
}

/// What the cache holds when it has exactly these versions.
fn only(versions: &[&str]) -> Vec<String> {
    let with_package = |text: &&str| {
        let name = version(text).package(KIND);
        [(*text).to_owned(), format!("{text}/{name}")]
    };
    versions.iter().flat_map(with_package).collect()
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).expect("a file").permissions().mode() & 0o7777
}

#[tokio::test]
async fn run_10_the_newest_version_is_got_for_this_kind_of_machine() {
    let machine = machine().await;
    assert_eq!(machine.cached(), <[String; 0]>::default());
    let package = machine.packages.get(None).await.unwrap();
    assert_eq!(package.version(), newest());
    let content = fs::read_to_string(package.path()).unwrap();
    assert!(content.contains("actions-runner-osx-arm64-2.999.0.tar.gz"));
    assert_eq!(machine.cached(), only(&["2.999.0"]));
}

#[tokio::test]
async fn run_10_the_newest_version_is_looked_up_at_most_once_an_hour() {
    let machine = machine().await;
    let later = async |minutes: u64| {
        // Only for a moment, because a stopped clock would run ahead while it waits for GitHub.
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(minutes * 60)).await;
        tokio::time::resume();
        machine.packages.get(None).await.unwrap().version()
    };
    // The hour begins when GitHub is asked, however long the daemon has run by then.
    assert_eq!(later(30).await, newest());
    machine.github.publish(version("3.0.0"));
    assert_eq!(later(59).await, newest());
    assert_eq!(machine.times(Call::NewestRelease), 1);
    assert_eq!(later(2).await, version("3.0.0"));
    assert_eq!(machine.times(Call::NewestRelease), 2);
    // A daemon that has just started does not know when the last one asked.
    let next = packages_in(&machine.dir).await;
    assert_eq!(next.get(None).await.unwrap().version(), version("3.0.0"));
    assert_eq!(machine.times(Call::NewestRelease), 3);
}

#[tokio::test]
async fn run_10_a_runner_can_be_pinned_to_a_version() {
    let machine = machine().await;
    machine.github.publish(version("3.0.0"));
    for _ in 0..2 {
        let package = machine.packages.get(Some(newest())).await.unwrap();
        assert_eq!(package.version(), newest());
    }
    assert_eq!(machine.times(Call::Release), 1);
    assert_eq!(machine.times(Call::NewestRelease), 0);

    let missing = machine.packages.get(Some(version("1.0.0"))).await;
    assert!(matches!(missing, Err(Error::NoSuchVersion(_))));
}

#[tokio::test]
async fn run_11_a_package_that_was_tampered_with_is_refused_and_deleted() {
    let machine = machine().await;
    machine.edit(|package| package.content[0] ^= 1);
    assert!(matches!(machine.error().await, Error::Mismatch { .. }));
    assert_eq!(machine.cached(), [""; 0]);

    // The next try starts afresh.
    machine.edit(|package| package.content[0] ^= 1);
    machine.packages.get(None).await.unwrap();
    assert_eq!(machine.cached(), only(&["2.999.0"]));
}

#[tokio::test]
async fn run_11_a_package_in_the_cache_is_checked_each_time_it_is_used() {
    let machine = machine().await;
    let package = machine.packages.get(None).await.unwrap();
    let path = package.path().to_owned();
    drop(package);
    fs::write(&path, "something else").unwrap();
    assert!(matches!(machine.error().await, Error::Mismatch { .. }));
    assert_eq!(machine.cached(), [""; 0]);
    machine.packages.get(None).await.unwrap();
    assert_eq!(machine.times(Call::Download), 2);
}

#[tokio::test]
async fn run_11_without_a_published_checksum_nothing_is_downloaded() {
    let no_checksum = |error, expected| match error {
        Error::NoChecksum { why, .. } => assert_eq!(why, expected),
        other => panic!("{other:?}"),
    };
    let one = machine().await;
    one.edit_notes(|_| String::new());
    no_checksum(one.error().await, NoChecksum::Missing);
    let two = machine().await;
    two.edit(|package| package.digest = Some(format!("sha256:{}", "0".repeat(64))));
    no_checksum(two.error().await, NoChecksum::Disagree);
    for machine in [one, two] {
        assert_eq!(machine.times(Call::Download), 0);
        assert_eq!(machine.cached(), [""; 0]);
    }
}

#[tokio::test]
async fn run_11_a_cached_package_without_a_published_checksum_is_deleted() {
    let machine = machine().await;
    machine.packages.get(None).await.unwrap();
    machine.edit_notes(|_| String::new());
    // Another daemon, which has not asked GitHub yet.
    let refused = packages_in(&machine.dir).await.get(None).await;
    assert!(matches!(refused, Err(Error::NoChecksum { .. })));
    assert_eq!(machine.cached(), [""; 0]);
}

#[tokio::test]
async fn run_11_the_notes_are_enough_without_a_digest() {
    let machine = machine().await;
    machine.edit(|package| package.digest = None);
    machine.packages.get(None).await.unwrap();
}

#[tokio::test]
async fn run_12_two_runners_that_install_at_once_download_once() {
    let machine = machine().await;
    let slow = Fault::Slow(Duration::from_millis(200));
    machine.github.fault_always(Call::Download, slow);
    let get = || machine.packages.get(None);
    let (one, two, three) = tokio::join!(get(), get(), get());
    let path = one.unwrap().path().to_owned();
    assert_eq!(two.unwrap().path(), path);
    assert_eq!(three.unwrap().path(), path);
    machine.packages.get(None).await.unwrap();
    assert_eq!(machine.times(Call::Download), 1);
    assert_eq!(machine.times(Call::NewestRelease), 1);
}

#[tokio::test]
async fn run_12_if_the_one_that_downloads_gives_up_another_goes_on() {
    let machine = machine().await;
    let slow = Fault::Slow(Duration::from_secs(5));
    machine.github.fault_next(Call::Download, slow);
    let short = Duration::from_millis(300);
    let first = tokio::time::timeout(short, machine.packages.get(None));
    let (first, second) = tokio::join!(first, machine.packages.get(None));
    assert!(first.is_err(), "it was not given up");
    second.unwrap();
    assert_eq!(machine.cached(), only(&["2.999.0"]));
}

#[tokio::test]
async fn run_12_others_can_read_a_package_and_not_change_it() {
    let machine = machine().await;
    let package = machine.packages.get(None).await.unwrap();
    assert_eq!(mode(package.path()), 0o644);
    let dirs = package.path().ancestors().skip(1).take(4);
    for dir in dirs {
        assert_eq!(mode(dir), 0o755, "{dir:?}");
    }
}

#[tokio::test]
async fn run_12_a_download_that_breaks_off_never_looks_like_a_package() {
    let machine = machine().await;
    machine.github.fault_always(Call::Download, Fault::BreakOff);
    let getting = tokio::time::timeout(Duration::from_millis(500), machine.packages.get(None));
    assert!(getting.await.is_err(), "it did not try again");
    assert_eq!(machine.cached(), [""; 0]);

    // A daemon that was killed could not even delete what it had.
    fs::write(machine.cache().join(".download-abc"), "half").unwrap();
    fs::create_dir(machine.cache().join("2.999.0")).unwrap();
    fs::write(machine.cache().join("notes.txt"), "somebody's").unwrap();
    packages_in(&machine.dir).await;
    assert_eq!(machine.cached(), ["notes.txt"]);
}

/// What an earlier daemon left is deleted too if the volume is mounted after this one has started. What
/// is at the same place until then is somebody else's.
#[tokio::test]
async fn sto_22_sto_25_a_cache_that_is_not_there_yet_is_put_in_order_later() {
    let machine = machine().await;
    let (data, away) = (
        machine.dir.path().join("data"),
        machine.dir.path().join("away"),
    );
    fs::write(machine.cache().join(".download-abc"), "half").unwrap();
    fs::rename(&data, &away).unwrap();
    fs::create_dir_all(machine.cache()).unwrap();
    fs::write(machine.cache().join(".download-abc"), "somebody's").unwrap();
    fs::create_dir(machine.cache().join("2.1.0")).unwrap();

    let packages = packages_in(&machine.dir).await;
    let refused = packages.get(None).await;
    assert!(matches!(refused, Err(Error::Storage(_))), "{refused:?}");
    assert!(machine.cache().join("2.1.0").exists());
    let theirs = fs::read_to_string(machine.cache().join(".download-abc"));
    assert_eq!(theirs.unwrap(), "somebody's");

    fs::remove_dir_all(&data).unwrap();
    fs::rename(&away, &data).unwrap();
    packages.get(None).await.unwrap();
    assert_eq!(machine.cached(), only(&["2.999.0"]));
}

#[tokio::test]
async fn run_13_the_two_newest_versions_are_kept() {
    let machine = machine().await;
    for text in ["2.999.1", "2.999.10", "2.999.9"] {
        machine.github.publish(version(text));
        machine.packages.get(Some(version(text))).await.unwrap();
    }
    assert_eq!(machine.cached(), only(&["2.999.10", "2.999.9"]));
}

#[tokio::test]
async fn run_13_a_version_in_use_is_deleted_only_once_it_no_longer_is() {
    let machine = machine().await;
    for text in ["2.999.1", "2.999.2"] {
        machine.github.publish(version(text));
        machine.packages.get(Some(version(text))).await.unwrap();
    }
    let one = machine.packages.get(Some(newest())).await.unwrap();
    let two = machine.packages.get(Some(newest())).await.unwrap();
    let all = only(&["2.999.0", "2.999.1", "2.999.2"]);
    assert_eq!(machine.cached(), all);
    drop(one);
    assert_eq!(machine.cached(), all);
    drop(two);
    assert_eq!(machine.cached(), only(&["2.999.1", "2.999.2"]));
}

#[tokio::test]
async fn run_15_no_credential_is_sent() {
    let machine = machine().await;
    machine.packages.get(None).await.unwrap();
    machine.github.publish(version("3.0.0"));
    let pinned = machine.packages.get(Some(version("3.0.0")));
    pinned.await.unwrap();
    let asked = machine.github.asked();
    assert_eq!(asked.len(), 4);
    assert!(asked.iter().all(|asked| !asked.with_token), "{asked:?}");
}

#[tokio::test]
async fn a_package_that_is_larger_than_it_should_be_is_refused() {
    let machine = machine().await;
    machine.edit(|package| package.size = 100);
    let long = fartlek_github::Error::Nonsense("is too long");
    assert!(matches!(machine.error().await, Error::GitHub(error) if error == long));
    assert_eq!(machine.cached(), [""; 0]);

    let machine = self::machine().await;
    machine.edit(|package| package.size = 1 << 40);
    assert!(matches!(machine.error().await, Error::TooLarge { .. }));
    assert_eq!(machine.times(Call::Download), 0);
}

#[tokio::test]
async fn a_link_in_place_of_the_cache_is_not_followed() {
    let machine = machine().await;
    let elsewhere = machine.dir.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    let link = machine.dir.path().join("data/cache");
    fs::remove_dir_all(&link).unwrap();
    std::os::unix::fs::symlink(&elsewhere, link).unwrap();
    assert!(matches!(machine.error().await, Error::Directory(_)));
    assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
}

/// What a person reads after "Could not add the runner, because".
#[tokio::test]
async fn every_failure_says_why_and_what_to_do() {
    let machine = machine().await;
    machine.edit(|package| package.content[0] ^= 1);
    let Failure { why, next, .. } = machine.error().await.into();
    assert!(why.contains("not the file that GitHub published"), "{why}");
    assert!(
        next.starts_with("Trying again downloads it afresh"),
        "{next}"
    );
    // Nothing about a token, because there is none.
    machine.github.fault_next(Call::Release, Fault::Refuse);
    let refused = machine.packages.get(Some(version("1.0.0"))).await;
    let Failure { next, .. } = refused.unwrap_err().into();
    assert_eq!(next, "Try again in a moment.");
}

#[tokio::test]
async fn dmn_4_a_simulated_daemon_gets_the_pretend_package_from_the_fake_github() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakePlatform::new(dir.path()).unwrap();
    fake.add_person_running_this();
    fake.set_kind(MachineKind::LinuxX64);
    let daemon = Daemon::start(fake.platform(), Some(fake.clone()))
        .await
        .unwrap();
    let packages = daemon.packages().clone();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let serving = tokio::spawn(daemon.serve(async {
        let _ = stopped.await;
    }));
    let package = packages.get(None).await.unwrap();
    // No real version is as new as this one.
    assert_eq!(package.version(), newest());
    let name = "state/data/cache/runner/2.999.0/actions-runner-linux-x64-2.999.0.tar.gz";
    assert_eq!(package.path(), dir.path().join(name));
    stop.send(()).unwrap();
    serving.await.unwrap().unwrap();
}
