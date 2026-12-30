//! The macOS platform on a real Mac.
//!
//! The tests whose names begin with `destructive` need root, and are only for a machine that is thrown
//! away. CI runs them with `--ignored`. They work as `nobody`, a user that every Mac has.
#![cfg(target_os = "macos")]

use std::collections::BTreeSet;
use std::fs::{self, Permissions};
use std::os::unix::fs::{MetadataExt, PermissionsExt, chown, symlink};
use std::path::Path;
use std::time::{Duration, Instant};

use fartlek_platform::{
    Command, Environment, Error, MOST_OUTPUT, Output, Platform, Result, RunAs, User, native,
};
use tempfile::TempDir;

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
