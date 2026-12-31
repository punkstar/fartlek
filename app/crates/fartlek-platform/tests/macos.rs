//! The macOS platform on a real Mac.
//!
//! The tests whose names begin with `destructive` need root, and are only for a machine that is thrown
//! away. CI runs them with `--ignored`. They work as `nobody`, a user that every Mac has.
#![cfg(target_os = "macos")]

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fs::{self, Permissions};
use std::os::unix::fs::{MetadataExt, PermissionsExt, chown, symlink};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use fartlek_core::package::MachineKind;
use fartlek_core::storage::Access;
use fartlek_platform::{
    Command, Environment, Error, MOST_OUTPUT, Output, Platform, RESTART_DELAY, Result, RunAs,
    STOP_GRACE, ServiceName, ServiceSpec, ServiceState, ServiceStatus, User, native,
};
use tempfile::TempDir;

mod disk;
use disk::eject;

/// The platform, if this may change the machine.
fn destructive() -> Platform {
    let allowed = std::env::var("FARTLEK_TEST_DESTRUCTIVE").is_ok_and(|value| value == "1");
    assert!(allowed, "this changes the machine it runs on");
    assert!(rustix::process::geteuid().is_root(), "run it as root");
    native()
}

/// A directory in one that only root can change, which others can pass through.
fn place() -> TempDir {
    let dir = tempfile::tempdir_in("/private/var").expect("a directory");
    fs::set_permissions(dir.path(), Permissions::from_mode(0o711)).expect("its mode");
    dir
}

async fn nobody(platform: &Platform) -> User {
    let nobody = platform.accounts.user("nobody").await;
    nobody.expect("an answer").expect("nobody")
}

/// Whoever ran `sudo`, who is signed in at the desktop of GitHub's Mac.
async fn at_the_desktop(platform: &Platform) -> User {
    let name = std::env::var("SUDO_USER").expect("whoever ran sudo");
    let user = platform.accounts.user(&name).await;
    user.expect("an answer").expect("whoever ran sudo")
}

fn command(user: RunAs, program: &str, args: &[&str], working_dir: &Path) -> Command {
    Command {
        user,
        program: program.into(),
        args: args.iter().map(Into::into).collect(),
        env: Environment::new(),
        working_dir: working_dir.to_owned(),
    }
}

fn as_nobody(program: &str, args: &[&str]) -> Command {
    let nobody = RunAs::User("nobody".to_owned());
    command(nobody, program, args, Path::new("/"))
}

fn text(output: Result<Output>) -> String {
    let output = output.expect("it ran");
    let complaint = String::from_utf8_lossy(&output.stderr);
    assert!(output.success(), "{output:?}: {complaint}");
    String::from_utf8(output.stdout)
        .expect("text")
        .trim()
        .to_owned()
}

fn is_running(process: &str) -> bool {
    let found = std::process::Command::new("/bin/ps")
        .args(["-o", "stat=", "-p", process])
        .output();
    let state = String::from_utf8(found.expect("ps").stdout).expect("text");
    // A zombie has ended.
    !state.trim().is_empty() && !state.trim().starts_with('Z')
}

async fn wait_until(what: &str, is_so: impl Fn() -> bool) {
    let given_up = Instant::now() + Duration::from_secs(20);
    while !is_so() {
        assert!(Instant::now() < given_up, "never {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn sto_12_acc_28_the_volume_that_a_directory_is_on_is_known() {
    let volumes = native().volumes;
    let own = volumes.holding(Path::new("/Users")).await.unwrap().unwrap();
    assert_eq!(own.filesystem, "apfs");
    assert!(!own.is_network && !own.ignores_ownership, "{own:?}");
    assert_eq!(own.id.len(), 36, "{own:?}");
    let same = volumes.holding(Path::new("/Library")).await.unwrap();
    assert_eq!(same.unwrap().id, own.id);
    // A filesystem that no disk is behind has an identity too, of a kind.
    let devices = volumes.holding(Path::new("/dev")).await.unwrap().unwrap();
    assert_eq!(devices.filesystem, "devfs");
    assert!(!devices.id.is_empty() && devices.id != own.id);
    let absent = volumes.holding(Path::new("/Users/no/such/place")).await;
    assert_eq!(absent, Ok(None));
    assert!(volumes.free_space(Path::new("/Users")).await.unwrap() > 0);
    let relative = volumes.holding(Path::new("Users")).await;
    assert!(matches!(relative, Err(Error::NotAbsolute(_))));
}

/// A disk image, which is a disk to macOS. It is taken away however the test ends.
struct Image {
    dir: TempDir,
    name: String,
    /// The disk that it is while it is attached.
    disk: RefCell<String>,
}

impl Image {
    /// It is attached, and holds one empty volume with this name.
    fn new(name: &str) -> Self {
        let image = Self {
            dir: place(),
            name: name.to_owned(),
            disk: RefCell::default(),
        };
        let file = image.file();
        // macOS lets a small one have only one volume. This takes room only for what is in it.
        let kind = ["-type", "SPARSE", "-size", "2g"];
        let of = [&kind[..], &["-fs", "APFS", "-volname", name]].concat();
        works(
            "/usr/bin/hdiutil",
            &[&["create"], &of[..], &[&file]].concat(),
        );
        image.attach();
        image
    }

    fn file(&self) -> String {
        let file = self.dir.path().join("disk.sparseimage");
        file.to_str().expect("text").to_owned()
    }

    fn at(&self) -> PathBuf {
        Path::new("/Volumes").join(&self.name)
    }

    fn attach(&self) {
        let said = works("/usr/bin/hdiutil", &["attach", "-nobrowse", &self.file()]);
        *self.disk.borrow_mut() = said.split_whitespace().next().expect("a disk").to_owned();
        assert!(self.at().exists());
    }

    /// As if somebody had pulled it out.
    fn detach(&self) {
        eject(&self.disk.borrow());
        assert!(!self.at().exists());
    }
}

impl Drop for Image {
    fn drop(&mut self) {
        let _ = std::process::Command::new("/usr/bin/hdiutil")
            .args(["detach", "-force"])
            .arg(&*self.disk.borrow())
            .output();
    }
}

/// Runs one of the system's programs as root, and returns what it said.
fn works(program: &str, args: &[&str]) -> String {
    let ran = std::process::Command::new(program).args(args).output();
    let ran = ran.expect(program);
    let said = String::from_utf8_lossy(&[ran.stdout, ran.stderr].concat()).into_owned();
    assert!(ran.status.success(), "{program} {args:?}: {said}");
    said
}

#[tokio::test]
#[ignore = "changes the machine"]
async fn destructive_sto_23_a_mac_tells_when_a_volume_comes_and_goes() {
    let platform = destructive();
    let mut changes = platform.volumes.changes().unwrap();
    let mut told = async || {
        let told = tokio::time::timeout(Duration::from_secs(20), changes.next());
        told.await.expect("nobody told of it");
    };
    let image = Image::new("fartlek-test-mounts");
    told().await;
    let id = async || {
        let volume = platform.volumes.holding(&image.at()).await.unwrap();
        volume.map(|volume| volume.id)
    };
    let before = id().await;
    assert!(before.is_some());
    // What is still to be told of the first time.
    tokio::time::sleep(Duration::from_secs(2)).await;
    image.detach();
    told().await;
    assert_eq!(id().await, None);
    tokio::time::sleep(Duration::from_secs(2)).await;
    image.attach();
    told().await;
    assert_eq!(id().await, before);
}

/// The commands that refusing a volume names (STO-12), tried.
#[tokio::test]
#[ignore = "changes the machine"]
async fn destructive_sto_12_ownership_can_be_turned_on_and_stays_and_what_was_there_has_no_owner() {
    let platform = destructive();
    let person = at_the_desktop(&platform).await;
    let image = Image::new("fartlek-test owners");
    let at = image.at();
    let look = async || platform.volumes.holding(&at).await.unwrap().unwrap();
    assert!(look().await.ignores_ownership);
    let before = at.join("before");
    let before_text = before.to_str().unwrap();
    let mut make = command(
        RunAs::User(person.name.clone()),
        "/bin/mkdir",
        &[before_text],
        Path::new("/"),
    );
    text(platform.exec.run(make.clone()).await);

    let turn_on = look().await.turn_ownership_on(MachineKind::MacArm64);
    let turn_on = turn_on.split('`').nth(1).expect("a command");
    works("/bin/sh", &["-c", turn_on]);
    assert!(!look().await.ignores_ownership);
    let owner = |path: &Path| fs::metadata(path).unwrap().uid();
    // Only root sees that. Whoever else asks is told that it is theirs, and it is.
    assert_eq!(owner(&before), 99);
    let within = before.join("nobody's");
    let nobody_s = as_nobody("/bin/mkdir", &[within.to_str().unwrap()]);
    text(platform.exec.run(nobody_s).await);
    works("/usr/sbin/chown", &["root", before_text]);
    works("/bin/chmod", &["go-w", before_text]);
    let within = before.join("again");
    let refused = as_nobody("/bin/mkdir", &[within.to_str().unwrap()]);
    assert!(!platform.exec.run(refused).await.unwrap().success());

    // What is made from now on has an owner.
    works("/bin/chmod", &["777", at.to_str().unwrap()]);
    let after = at.join("after");
    make.args = vec![after.clone().into()];
    text(platform.exec.run(make).await);
    assert_eq!(owner(&after), person.uid);
    image.detach();
    image.attach();
    assert!(!look().await.ignores_ownership);
    assert_eq!(owner(&after), person.uid);
}

/// The Mac's own disk, and one that is not, as it is and with the setting that is for the whole Mac.
#[tokio::test]
#[ignore = "changes the machine"]
async fn destructive_sto_32_sto_35_a_mac_says_what_a_volume_needs_of_people() {
    let volumes = destructive().volumes;
    let own = Path::new("/Users");
    assert_eq!(volumes.mounts_by_itself(own).await, Ok(true));
    // GitHub's Mac has no FileVault.
    assert_eq!(volumes.needs_unlocking(own).await, Ok(false));

    let image = Image::new("fartlek-test-needs");
    let at = image.at();
    assert_eq!(volumes.needs_unlocking(&at).await, Ok(false));
    assert_eq!(volumes.mounts_by_itself(&at).await, Ok(false));
    let setting = [
        "/Library/Preferences/SystemConfiguration/autodiskmount",
        "AutomountDisksWithoutUserLogin",
    ];
    for (value, answer) in [("true", true), ("false", false)] {
        works(
            "/usr/bin/defaults",
            &[&["write"], &setting[..], &["-bool", value]].concat(),
        );
        let said = volumes.mounts_by_itself(&at).await;
        works("/usr/bin/defaults", &[&["delete"], &setting[..]].concat());
        assert_eq!(said, Ok(answer));
    }

    let encrypt = "printf secret | /usr/sbin/diskutil apfs addVolume \
                   \"$(/usr/sbin/diskutil info -plist \"$1\" | \
                   /usr/bin/plutil -extract APFSContainerReference raw -o - -)\" \
                   APFS fartlek-test-locked -stdinpassphrase";
    works("/bin/sh", &["-c", encrypt, "sh", at.to_str().unwrap()]);
    let locked = Path::new("/Volumes/fartlek-test-locked");
    assert_eq!(volumes.needs_unlocking(locked).await, Ok(true));
    let absent = volumes.needs_unlocking(&at.join("absent")).await;
    assert!(matches!(absent, Err(Error::Failed { .. })), "{absent:?}");
}

#[tokio::test]
#[ignore = "changes the machine"]
async fn destructive_sto_33_whoever_is_asked_tries_to_read_and_write_and_leaves_nothing() {
    let platform = destructive();
    let volumes = &platform.volumes;
    let image = Image::new("fartlek-test-access");
    let at = image.at();
    works(
        "/usr/sbin/diskutil",
        &["enableOwnership", at.to_str().unwrap()],
    );
    let theirs = at.join("it's theirs");
    let user = nobody(&platform).await;
    platform.directories.give(&theirs, &user).await.unwrap();
    assert_eq!(volumes.access(&at, None).await, Ok(Access::Works));
    let tried = volumes.access(&theirs, Some("nobody")).await;
    assert_eq!(tried, Ok(Access::Works));
    assert_eq!(fs::read_dir(&theirs).unwrap().count(), 0);

    let roots = at.join("roots");
    fs::create_dir(&roots).unwrap();
    let tried = volumes.access(&roots, Some("nobody")).await;
    let refused = |why: &str| Ok(Access::Refused(why.to_owned()));
    assert_eq!(tried, refused("Permission denied"));
    // The same answer that the privacy protection gives, which no test can turn on.
    works("/usr/bin/chflags", &["uchg", theirs.to_str().unwrap()]);
    let tried = volumes.access(&theirs, Some("nobody")).await;
    works("/usr/bin/chflags", &["nouchg", theirs.to_str().unwrap()]);
    assert_eq!(tried, Ok(Access::RefusedByPrivacy));

    image.detach();
    works(
        "/usr/bin/hdiutil",
        &["attach", "-nobrowse", "-readonly", &image.file()],
    );
    for (dir, user) in [(&at, None), (&theirs, Some("nobody"))] {
        let tried = volumes.access(dir, user).await;
        let Ok(Access::Refused(why)) = &tried else {
            panic!("{tried:?}");
        };
        assert!(why.starts_with("Read-only file system"), "{why}");
    }
}

/// A runner's service when the disk is pulled out under it (STO-24), and at boot when the disk is late.
#[tokio::test]
#[ignore = "changes the machine"]
async fn destructive_sto_21_sto_24_a_service_whose_volume_went_makes_nothing_in_its_place() {
    let platform = destructive();
    let services = &platform.supervisor;
    let image = Image::new("fartlek-test-pulled");
    let at = image.at();
    works(
        "/usr/sbin/diskutil",
        &["enableOwnership", at.to_str().unwrap()],
    );
    let service = Service::new("fartlek-test-pulled");
    let mut spec = service
        .runs(&platform, "echo started >> log; sleep 300")
        .await;
    let user = nobody(&platform).await;
    let theirs = at.join("theirs");
    platform.directories.give(&theirs, &user).await.unwrap();
    let output = theirs.join("service.log");
    platform
        .directories
        .give_file(&output, &user.name)
        .await
        .unwrap();
    spec.working_dir = theirs.clone();
    spec.output = output;
    let started = || fs::read_to_string(theirs.join("log")).unwrap_or_default();
    services.create(spec).await.unwrap();
    services.start(&service.name).await.unwrap();
    wait_until("started", || started() == "started\n").await;

    image.detach();
    services.stop(&service.name).await.unwrap();
    // As launchd does at boot, when nobody has stopped it.
    services.start(&service.name).await.unwrap();
    tokio::time::sleep(RESTART_DELAY + Duration::from_secs(2)).await;
    assert!(!at.exists(), "something was made in the volume's place");
    services.stop(&service.name).await.unwrap();
    assert!(!at.exists());

    image.attach();
    services.start(&service.name).await.unwrap();
    wait_until("started again", || started() == "started\nstarted\n").await;
    services.remove(&service.name).await.unwrap();
}

#[tokio::test]
#[ignore = "changes the machine"]
async fn destructive_run_21_acc_42_a_program_has_the_rights_of_its_account_and_no_others() {
    let platform = destructive();
    let user = nobody(&platform).await;
    let run = async |args: &[&str]| text(platform.exec.run(as_nobody("/usr/bin/id", args)).await);
    let groups =
        |text: &str| -> BTreeSet<String> { text.split_whitespace().map(str::to_owned).collect() };
    let system = std::process::Command::new("/usr/bin/id")
        .args(["-G", "nobody"])
        .output();
    let system = String::from_utf8(system.unwrap().stdout).unwrap();
    assert_eq!(run(&["-un"]).await, "nobody");
    assert_eq!(run(&["-ru"]).await, run(&["-u"]).await);
    assert_eq!(groups(&run(&["-G"]).await), groups(&system));

    // It cannot take root's rights back.
    let back = as_nobody("/usr/bin/perl", &["-e", "$> = 0; $< = 0; print qq($> $<)"]);
    let ids = text(platform.exec.run(back).await);
    assert!(!ids.split(' ').any(|id| id == "0"), "{ids}");
    assert!(!user.is_root());
}

#[tokio::test]
#[ignore = "changes the machine"]
async fn destructive_run_98_a_program_can_run_under_a_number_that_no_user_has() {
    let platform = destructive();
    let dir = place();
    let theirs = dir.path().join("theirs");
    fs::write(&theirs, "").unwrap();
    fs::set_permissions(&theirs, Permissions::from_mode(0o600)).unwrap();
    chown(&theirs, Some(4242), Some(0)).unwrap();
    let run = async |program: &str, args: &[&str]| {
        let command = command(RunAs::Id(4242), program, args, dir.path());
        platform.exec.run(command).await
    };
    assert_eq!(text(run("/usr/bin/id", &["-u"]).await), "4242");
    let groups = text(run("/usr/bin/id", &["-G"]).await);
    let nobody = nobody(&platform).await.gid;
    let same = [nobody.to_string(), nobody.cast_signed().to_string()];
    assert!(same.contains(&groups), "{groups}");
    text(run("/bin/cat", &["theirs"]).await);
    // Root's own file is not for it.
    let roots = dir.path().join("roots");
    fs::write(&roots, "").unwrap();
    fs::set_permissions(&roots, Permissions::from_mode(0o640)).unwrap();
    assert!(!run("/bin/cat", &["roots"]).await.unwrap().success());
}

#[tokio::test]
#[ignore = "changes the machine"]
async fn destructive_run_21_a_program_gets_what_it_is_given_and_nothing_else() {
    let platform = destructive();
    let run = async |command| platform.exec.run(command).await;
    let mut printing = as_nobody("/usr/bin/env", &[]);
    assert_eq!(text(run(printing.clone()).await), "");
    printing.env.set("ONE", "a b");
    assert_eq!(text(run(printing).await), "ONE=a b");

    let dir = place();
    let theirs = dir.path().join("their own");
    fs::create_dir(&theirs).unwrap();
    let mut there = as_nobody("/bin/pwd", &["-P"]);
    there.working_dir = theirs.clone();
    let real = theirs.canonicalize().unwrap();
    assert_eq!(text(run(there.clone()).await), real.to_str().unwrap());

    // The user enters it, not root.
    fs::set_permissions(&theirs, Permissions::from_mode(0o700)).unwrap();
    let refused = run(there.clone()).await;
    assert!(matches!(refused, Err(Error::Failed { .. })), "{refused:?}");
    there.working_dir = dir.path().join("absent");
    let absent = run(there).await;
    assert!(matches!(absent, Err(Error::Failed { .. })), "{absent:?}");

    let program = run(as_nobody("/usr/bin/no-such-program", &[])).await;
    let expected = Error::NoSuchProgram("/usr/bin/no-such-program".into());
    assert_eq!(program, Err(expected));
    for user in [RunAs::User("root".to_owned()), RunAs::Id(0)] {
        let root = run(command(user, "/usr/bin/true", &[], Path::new("/"))).await;
        assert!(matches!(root, Err(Error::RunsAsRoot(_))), "{root:?}");
    }
    let stranger = RunAs::User("fartlek-no-such-user".to_owned());
    let stranger = run(command(stranger, "/usr/bin/true", &[], Path::new("/"))).await;
    assert!(matches!(stranger, Err(Error::NoSuchUser(_))));
}

#[tokio::test]
#[ignore = "changes the machine"]
async fn destructive_run_21_how_a_program_ended_and_the_end_of_what_it_said_are_known() {
    let platform = destructive();
    let run = async |script: &str| {
        let command = as_nobody("/bin/sh", &["-c", script]);
        platform.exec.run(command).await.unwrap()
    };
    let failed = run("echo out; echo err >&2; exit 7").await;
    assert_eq!(failed.code, Some(7));
    assert_eq!(
        (&*failed.stdout, &*failed.stderr),
        (&b"out\n"[..], &b"err\n"[..])
    );
    assert_eq!(run("kill -KILL $$").await.code, None);
    let long = run("/usr/bin/yes | /usr/bin/head -c 300000; echo the end").await;
    assert_eq!(long.stdout.len(), MOST_OUTPUT);
    assert!(long.stdout.ends_with(b"\nthe end\n"));
}

#[tokio::test]
#[ignore = "changes the machine"]
async fn destructive_run_21_nothing_of_a_program_goes_on_after_it_or_without_its_caller() {
    let platform = destructive();
    let script = "/bin/sleep 300 & echo $!";
    let left = as_nobody("/bin/sh", &["-c", script]);
    let left = text(platform.exec.run(left).await);
    wait_until("ended", || !is_running(&left)).await;

    let dir = place();
    platform
        .directories
        .give(&dir.path().join("theirs"), &nobody(&platform).await)
        .await
        .unwrap();
    let script = "/bin/sleep 300 & echo $$ $! > started; wait";
    let mut endless = as_nobody("/bin/sh", &["-c", script]);
    endless.working_dir = dir.path().join("theirs");
    let started = endless.working_dir.join("started");
    let running = platform.exec.run(endless);
    let started = async {
        let read = || fs::read_to_string(&started).unwrap_or_default();
        wait_until("started", || read().ends_with('\n')).await;
        read()
    };
    // Whoever loses is dropped.
    let started = tokio::select! {
        ended = running => panic!("{ended:?}"),
        started = started => started,
    };
    for process in started.split_whitespace() {
        wait_until("ended", || !is_running(process)).await;
    }
}

#[tokio::test]
#[ignore = "changes the machine"]
async fn destructive_run_14_acc_40_a_directory_is_given_to_an_account_and_to_nobody_else() {
    let platform = destructive();
    let user = nobody(&platform).await;
    let directories = &platform.directories;
    let dir = place();
    let owner = |path: &Path| {
        let found = fs::symlink_metadata(path).unwrap();
        (found.uid(), found.gid(), found.mode() & 0o7777)
    };
    let theirs = dir.path().join("theirs");
    directories.give(&theirs, &user).await.unwrap();
    assert_eq!(owner(&theirs), (user.uid, user.gid, 0o700));
    fs::write(theirs.join("file"), "").unwrap();
    directories.give(&theirs, &user).await.unwrap();
    assert!(theirs.join("file").exists());
    assert_eq!(directories.remove_empty(&theirs).await, Ok(false));
    fs::remove_file(theirs.join("file")).unwrap();
    assert_eq!(directories.remove_empty(&theirs).await, Ok(true));
    assert_eq!(directories.remove_empty(&theirs).await, Ok(true));

    // One that an interrupted call left.
    fs::create_dir(&theirs).unwrap();
    directories.give(&theirs, &user).await.unwrap();
    assert_eq!(owner(&theirs), (user.uid, user.gid, 0o700));

    let full = dir.path().join("full");
    fs::create_dir_all(full.join("inside")).unwrap();
    let another = dir.path().join("another");
    fs::create_dir(&another).unwrap();
    chown(&another, Some(4242), None).unwrap();
    let link = dir.path().join("link");
    symlink(&theirs, &link).unwrap();
    let file = dir.path().join("file");
    fs::write(&file, "kept").unwrap();
    for wrong in [&full, &another, &link, &file] {
        let before = owner(wrong);
        let refused = directories.give(wrong, &user).await;
        assert!(matches!(refused, Err(Error::Failed { .. })), "{wrong:?}");
        assert_eq!(owner(wrong), before);
    }
    let root = platform.accounts.user("root").await.unwrap().unwrap();
    let to_root = directories.give(&dir.path().join("new"), &root).await;
    assert!(matches!(to_root, Err(Error::RunsAsRoot(_))));
    assert!(!dir.path().join("new").exists());

    directories.give_file(&file, "nobody").await.unwrap();
    assert_eq!(owner(&file), (user.uid, user.gid, 0o600));
    assert_eq!(fs::read(&file).unwrap(), b"kept");
    for wrong in [&link, &full] {
        assert!(directories.give_file(wrong, "nobody").await.is_err());
    }
}

/// Where the property lists are of services that have a desktop.
const IN_SESSIONS: &str = "/Library/Application Support/Fartlek/sessions";

/// A runner's service, which is taken away however the test ends.
struct Service {
    name: ServiceName,
    dir: TempDir,
}

impl Service {
    fn new(name: &str) -> Self {
        Self {
            name: name.parse().expect("a good name"),
            dir: place(),
        }
    }

    fn label(&self) -> String {
        format!("tech.nickjones.fartlek.runner.{}", self.name)
    }

    /// It runs this script, and prints into a file that is its account's, as `service.log` is.
    async fn runs(&self, platform: &Platform, script: &str) -> ServiceSpec {
        let user = nobody(platform).await;
        self.runs_as(platform, &user, script).await
    }

    async fn runs_as(&self, platform: &Platform, user: &User, script: &str) -> ServiceSpec {
        let theirs = self.dir.path().join("theirs");
        let given = platform.directories.give(&theirs, user);
        given.await.expect("a directory");
        let output = self.output();
        let given = platform.directories.give_file(&output, &user.name);
        given.await.expect("a file");
        let mut env = Environment::new();
        env.set("GREETING", "two\nlines & <more>");
        ServiceSpec {
            name: self.name.clone(),
            user: user.name.clone(),
            session: None,
            program: "/bin/sh".into(),
            args: ["-c", script, "sh", "an argument"].map(Into::into).to_vec(),
            env,
            working_dir: theirs,
            output,
        }
    }

    fn output(&self) -> std::path::PathBuf {
        self.dir.path().join("service.log")
    }

    async fn has_printed(&self, text: &str) {
        let given_up = Instant::now() + Duration::from_secs(20);
        while !self.printed().contains(text) {
            let target = format!("system/{}", self.label());
            let print = || {
                let mut launchctl = std::process::Command::new("/bin/launchctl");
                launchctl.args(["print", &target]).output()
            };
            assert!(
                Instant::now() < given_up,
                "{:?} {:?}",
                self.printed(),
                print()
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    fn printed(&self) -> String {
        fs::read_to_string(self.output()).unwrap_or_default()
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        let target = format!("system/{}", self.label());
        let _ = std::process::Command::new("/bin/launchctl")
            .args(["bootout", &target])
            .output();
        if let Ok(uid) = std::env::var("SUDO_UID") {
            let target = format!("gui/{uid}/{}", self.label());
            let _ = std::process::Command::new("/bin/launchctl")
                .args(["bootout", &target])
                .output();
            let _ = fs::remove_file(format!("{IN_SESSIONS}/{}.{uid}.plist", self.label()));
        }
        for ending in ["", ".stopped"] {
            let list = format!("/Library/LaunchDaemons/{}.plist{ending}", self.label());
            let _ = fs::remove_file(list);
        }
    }
}

#[tokio::test]
#[ignore = "changes the machine"]
async fn destructive_run_30_run_32_run_43_a_service_runs_as_its_account_and_starts_at_boot() {
    let platform = destructive();
    let services = &platform.supervisor;
    let service = Service::new("fartlek-test-described");
    let name = &service.name;
    let gone = Err(Error::NoSuchService(name.clone()));
    assert_eq!(services.inspect(name).await, Ok(None));
    assert_eq!(services.start(name).await, gone);
    assert_eq!(services.stop(name).await, gone);
    assert_eq!(services.remove(name).await, gone);

    let script = "id -un; pwd; echo \"$1\"; echo \"$GREETING\"; ps -o pgid= -p $$; echo $$; \
                  echo out >&2; sleep 300";
    let spec = service.runs(&platform, script).await;
    services.create(spec.clone()).await.unwrap();
    let stopped = ServiceStatus {
        state: ServiceState::Stopped,
        runs: 0,
    };
    assert_eq!(services.inspect(name).await, Ok(Some(stopped)));
    let again = services.create(spec.clone()).await;
    assert_eq!(again, Err(Error::ServiceExists(name.clone())));
    let at_boot = format!("/Library/LaunchDaemons/{}.plist", service.label());
    let at_boot = Path::new(&at_boot);
    assert!(!at_boot.exists());

    services.start(name).await.unwrap();
    services.start(name).await.unwrap();
    // A runner's environment is nobody's business, and launchd takes only what is root's alone.
    let found = fs::metadata(at_boot).unwrap();
    assert_eq!((found.uid(), found.mode() & 0o7777), (0, 0o600));
    service.has_printed("out\n").await;
    let printed = service.printed();
    let lines: Vec<_> = printed.lines().map(str::trim).collect();
    let dir = spec.working_dir.canonicalize().unwrap();
    let dir = dir.to_str().unwrap();
    let expected = ["nobody", dir, "an argument", "two", "lines & <more>"];
    assert_eq!(lines[..5], expected);
    assert_eq!(lines[5], lines[6], "it leads its process group: {printed}");
    let running = ServiceStatus {
        state: ServiceState::Running,
        runs: 1,
    };
    assert_eq!(services.inspect(name).await, Ok(Some(running)));
    assert_eq!(services.list().await.unwrap(), std::slice::from_ref(name));

    services.stop(name).await.unwrap();
    assert!(!at_boot.exists() && !is_running(lines[6]));
    assert_eq!(services.inspect(name).await, Ok(Some(stopped)));
    services.stop(name).await.unwrap();
    assert_eq!(services.list().await.unwrap(), std::slice::from_ref(name));
    services.remove(name).await.unwrap();
    assert_eq!(services.inspect(name).await, Ok(None));
    assert_eq!(services.list().await.unwrap(), []);

    for (user, error) in [
        ("root", Error::RunsAsRoot("root".to_owned())),
        (
            "fartlek-no-such-user",
            Error::NoSuchUser("fartlek-no-such-user".to_owned()),
        ),
    ] {
        let wrong = ServiceSpec {
            user: user.to_owned(),
            session: None,
            ..spec.clone()
        };
        assert_eq!(services.create(wrong).await, Err(error));
    }
    assert_eq!(services.inspect(name).await, Ok(None));
}

#[tokio::test]
#[ignore = "changes the machine"]
async fn destructive_run_35_a_service_that_dies_is_started_again_and_its_deaths_are_counted() {
    let platform = destructive();
    let services = &platform.supervisor;
    let service = Service::new("fartlek-test-dying");
    let spec = service.runs(&platform, "/bin/date +%s; exit 0").await;
    services.create(spec).await.unwrap();
    services.start(&service.name).await.unwrap();
    let given_up = Instant::now() + RESTART_DELAY * 6;
    let status = loop {
        let status = services.inspect(&service.name).await.unwrap().unwrap();
        if status.runs >= 3 {
            break status;
        }
        assert!(Instant::now() < given_up, "{status:?}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    services.remove(&service.name).await.unwrap();
    let printed = service.printed();
    let starts: Vec<u64> = printed.lines().map(|line| line.parse().unwrap()).collect();
    assert!(
        starts.len() >= 2 && starts.len() <= status.runs as usize + 1,
        "{printed}"
    );
    // The clock that it reads has whole seconds.
    let least = RESTART_DELAY.as_secs() - 1;
    assert!(starts.is_sorted_by(|a, b| b - a >= least), "{printed}");
}

#[tokio::test]
#[ignore = "changes the machine"]
async fn destructive_run_53_a_service_is_asked_and_then_killed_with_what_it_started() {
    let platform = destructive();
    let services = &platform.supervisor;
    let service = Service::new("fartlek-test-stubborn");
    let polite = "trap 'echo asked; exit 0' TERM; echo ready; while :; do sleep 0.1; done";
    let stubborn = "trap '' TERM; (while :; do sleep 0.1; done) & echo $$ $!; echo ready; wait";
    let mut spec = service.runs(&platform, polite).await;
    services.create(spec.clone()).await.unwrap();
    services.start(&service.name).await.unwrap();
    service.has_printed("ready").await;
    let asked = Instant::now();
    services.remove(&service.name).await.unwrap();
    assert!(
        service.printed().ends_with("asked\n"),
        "{}",
        service.printed()
    );
    assert!(asked.elapsed() < STOP_GRACE);

    fs::write(service.output(), "").unwrap();
    spec.args[1] = stubborn.into();
    services.create(spec).await.unwrap();
    services.start(&service.name).await.unwrap();
    service.has_printed("ready").await;
    let printed = service.printed();
    let processes = printed.lines().next().unwrap().split_whitespace();
    let processes: Vec<_> = processes.collect();
    assert!(processes.iter().all(|process| is_running(process)));
    let asked = Instant::now();
    services.stop(&service.name).await.unwrap();
    // launchd counts in whole seconds.
    assert!(asked.elapsed() + Duration::from_secs(2) >= STOP_GRACE);
    assert_eq!(processes.len(), 2);
    for process in processes {
        wait_until("ended", || !is_running(process)).await;
    }
}

#[tokio::test]
#[ignore = "changes the machine"]
async fn destructive_gui_4_a_mac_says_who_is_signed_in() {
    let platform = destructive();
    let user = at_the_desktop(&platform).await;
    assert_eq!(platform.sessions.is_signed_in(user.uid).await, Ok(true));
    // One has no session, and the other id is nobody's at all.
    let nobody = nobody(&platform).await;
    for uid in [nobody.uid, 4711] {
        assert_eq!(platform.sessions.is_signed_in(uid).await, Ok(false));
    }
    // launchd says it in another way while something runs as them, as a runner without a desktop does.
    let service = Service::new("fartlek-test-signed-out");
    let spec = service.runs(&platform, "echo runs; sleep 60").await;
    platform.supervisor.create(spec).await.unwrap();
    platform.supervisor.start(&service.name).await.unwrap();
    service.has_printed("runs").await;
    let is_signed_in = platform.sessions.is_signed_in(nobody.uid).await;
    assert_eq!(is_signed_in, Ok(false));
}

#[tokio::test]
#[ignore = "changes the machine"]
async fn destructive_gui_10_a_service_runs_in_the_session_of_its_user_and_nowhere_else() {
    let platform = destructive();
    let services = &platform.supervisor;
    let user = at_the_desktop(&platform).await;
    let service = Service::new("fartlek-test-desktop");
    let name = &service.name;
    let script = "id -un; pwd; /bin/launchctl managername; ps -o pgid= -p $$; echo $$; sleep 300";
    let spec = ServiceSpec {
        session: Some(user.uid),
        ..service.runs_as(&platform, &user, script).await
    };
    let wrong = ServiceSpec {
        user: "nobody".to_owned(),
        ..spec.clone()
    };
    let refused = services.create(wrong).await;
    assert!(matches!(refused, Err(Error::Failed { .. })), "{refused:?}");

    services.create(spec.clone()).await.unwrap();
    let again = services.create(spec.clone()).await;
    assert_eq!(again, Err(Error::ServiceExists(name.clone())));
    let list = format!("{IN_SESSIONS}/{}.{}.plist", service.label(), user.uid);
    let root_only = |path: &str| {
        let found = fs::symlink_metadata(path).unwrap();
        assert_eq!((found.uid(), found.mode() & 0o077), (0, 0), "{path}");
    };
    root_only(IN_SESSIONS);
    root_only(&list);
    let stopped = Some(ServiceState::Stopped);
    let state = async || {
        let status = services.inspect(name).await.unwrap();
        status.map(|status| status.state)
    };
    assert_eq!(state().await, stopped);

    services.start(name).await.unwrap();
    services.start(name).await.unwrap();
    wait_until("printed", || service.printed().lines().count() >= 5).await;
    let printed = service.printed();
    let lines: Vec<_> = printed.lines().map(str::trim).collect();
    let dir = spec.working_dir.canonicalize().unwrap();
    assert_eq!(lines[..3], [&*user.name, dir.to_str().unwrap(), "Aqua"]);
    assert_eq!(lines[3], lines[4], "it leads its process group: {printed}");
    assert_eq!(state().await, Some(ServiceState::Running));
    assert_eq!(services.list().await.unwrap(), std::slice::from_ref(name));
    // Nothing of it would start at boot.
    for ending in ["", ".stopped"] {
        let list = format!("/Library/LaunchDaemons/{}.plist{ending}", service.label());
        assert!(!Path::new(&list).exists(), "{list}");
    }

    services.stop(name).await.unwrap();
    assert!(!is_running(lines[4]));
    assert_eq!(state().await, stopped);
    services.remove(name).await.unwrap();
    assert_eq!(state().await, None);
    assert_eq!(services.list().await.unwrap(), []);
    assert!(!Path::new(&list).exists());
}

/// Looking changes nothing. Then the machine is told to ask again, which nothing after this needs.
#[tokio::test]
#[ignore = "changes the machine"]
async fn destructive_gui_7_gui_8_a_mac_says_what_it_asks_of_people() {
    let sessions = destructive().sessions;
    sessions.after_a_restart().await.unwrap();
    assert_eq!(sessions.asks_before_ui_tests().await, Ok(Some(false)));
    let asks_again = std::process::Command::new("/usr/bin/automationmodetool")
        .arg("disable-automationmode-without-authentication")
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let says = std::process::Command::new("/usr/bin/automationmodetool").output();
    assert_eq!(
        sessions.asks_before_ui_tests().await,
        Ok(Some(true)),
        "{asks_again:?} {says:?}"
    );
}
