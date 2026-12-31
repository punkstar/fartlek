//! What the real platforms do on the machine that this runs on. What is not written yet says so
//! instead of doing something.

use std::path::Path;

use fartlek_core::runner::Mark;
use fartlek_platform::{
    Command, Environment, Error, ManagedUser, Result, RunAs, ServiceName, ServiceSpec, native,
};

fn assert_not_implemented<T: std::fmt::Debug>(result: Result<T>) {
    let error = result.expect_err("nothing is implemented yet");
    assert!(matches!(error, Error::NotImplemented { .. }), "{error:?}");
    let message = error.to_string();
    assert!(message.contains("not implemented"), "{message}");
    assert!(message.contains("--simulate"), "{message}");
}

#[test]
fn run_10_this_machine_is_of_the_kind_this_was_built_for() {
    let kind = native().hardware.kind().unwrap().name();
    let mac = cfg!(target_os = "macos");
    assert_eq!(kind.starts_with("osx-"), mac, "{kind}");
    let arm = cfg!(target_arch = "aarch64");
    assert_eq!(kind.ends_with("-arm64"), arm, "{kind}");
}

#[test]
fn run_93_this_machine_has_at_least_one_core() {
    assert!(native().hardware.cores().unwrap() > 0);
}

/// The same as `df` says. That a block is not taken for one of another size is what can go wrong, so it is
/// enough that both are about the same: somebody may be writing meanwhile.
#[tokio::test]
async fn sto_34_the_free_space_is_what_the_system_says() {
    let volumes = native().volumes;
    let dir = tempfile::tempdir().unwrap();
    let free = volumes.free_space(dir.path()).await.unwrap();
    let mut df = std::process::Command::new("df");
    let df = df.arg("-Pk").arg(dir.path()).output().unwrap();
    let df = String::from_utf8(df.stdout).unwrap();
    let line = df.lines().last().expect("a line");
    let kilobytes: u64 = line.split_whitespace().nth(3).unwrap().parse().unwrap();
    let expected = kilobytes * 1024;
    let about = expected / 3 * 2..=expected / 2 * 3;
    assert!(about.contains(&free), "{free} and not {expected}:\n{df}");

    let absent = volumes.free_space(&dir.path().join("absent")).await;
    assert!(matches!(absent, Err(Error::Failed { .. })), "{absent:?}");
    let relative = volumes.free_space(Path::new("runners")).await;
    assert!(
        matches!(relative, Err(Error::NotAbsolute(_))),
        "{relative:?}"
    );
}

#[tokio::test]
async fn the_other_calls_say_that_they_are_not_implemented() {
    let platform = native();
    if cfg!(target_os = "linux") {
        assert_not_implemented(platform.layout.paths());
        assert_not_implemented(platform.accounts.user("ci").await);
        assert_not_implemented(platform.accounts.user_by_id(501).await);
        assert_not_implemented(platform.accounts.administrators().await);
        assert_not_implemented(platform.accounts.control_group().await);
    }
    let ci = ManagedUser {
        name: "_fartlek-ci".to_owned(),
        mark: Mark::new(1),
        home: "/nonexistent/ci".into(),
        uid: None,
    };
    assert_not_implemented(platform.managed_users.ensure(&ci).await);
    assert_not_implemented(platform.managed_users.find(&ci.name, &ci.mark).await);
    assert_not_implemented(platform.managed_users.list().await);
    assert_not_implemented(platform.managed_users.delete(&ci.name, &ci.mark).await);
    if cfg!(target_os = "linux") {
        for user in [RunAs::User("ci".to_owned()), RunAs::Id(501)] {
            let command = Command {
                user,
                program: "/usr/bin/true".into(),
                args: vec![],
                env: Environment::new(),
                working_dir: "/".into(),
            };
            assert_not_implemented(platform.exec.run(command).await);
        }
    }
    if cfg!(target_os = "linux") {
        let name: ServiceName = "web".parse().unwrap();
        let service = ServiceSpec {
            name: name.clone(),
            user: "ci".to_owned(),
            session: None,
            program: "/usr/bin/true".into(),
            args: vec![],
            env: Environment::new(),
            working_dir: "/".into(),
            output: "/dev/null".into(),
        };
        assert_not_implemented(platform.supervisor.create(service).await);
        assert_not_implemented(platform.supervisor.start(&name).await);
        assert_not_implemented(platform.supervisor.stop(&name).await);
        assert_not_implemented(platform.supervisor.remove(&name).await);
        assert_not_implemented(platform.supervisor.inspect(&name).await);
        assert_not_implemented(platform.supervisor.list().await);
    }
    let root = Path::new("/");
    if cfg!(target_os = "linux") {
        assert_not_implemented(platform.volumes.holding(root).await);
    }
    assert_not_implemented(platform.volumes.mounts_by_itself(root).await);
    assert_not_implemented(platform.volumes.needs_unlocking(root).await);
    assert_not_implemented(platform.volumes.access(root, None).await);
    assert_not_implemented(platform.volumes.access(root, Some("ci")).await);
    assert_not_implemented(platform.volumes.changes().map(|_| ()));
    if cfg!(target_os = "linux") {
        let daemon = platform.daemon_service;
        let program = Path::new("/usr/bin/true");
        assert_not_implemented(daemon.changeable_by_others(program).await);
        assert_not_implemented(daemon.install(program, "0.1.0").await);
        assert_not_implemented(daemon.restart().await);
        assert_not_implemented(daemon.stop().await);
        assert_not_implemented(daemon.remove().await);
        assert_not_implemented(daemon.inspect().await);
    }
}

/// The proof of the checks on accounts on a real Mac: they are only as good as what the
/// system is read to say. It changes nothing, so it needs no throwaway machine.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn acc_10_acc_11_acc_12_acc_13_users_and_their_groups_are_read_as_they_are() {
    let accounts = native().accounts;
    let group = accounts.control_group().await.unwrap();
    assert_eq!(group.name, "admin");
    assert!(group.makes_administrators);

    let root = accounts.user("root").await.unwrap().expect("root");
    assert!(root.is_root());
    let ordinary = accounts.user("_www").await.unwrap().expect("a system user");
    assert!(!ordinary.is_root() && !ordinary.administrator && !ordinary.in_control_group);
    let nobody = accounts.user("fartlek-no-such-user").await;
    assert_eq!(nobody, Ok(None));

    // Whoever runs this, who is an administrator on GitHub's machines.
    let id = |flag| {
        let output = std::process::Command::new("/usr/bin/id").arg(flag).output();
        String::from_utf8(output.unwrap().stdout).unwrap()
    };
    let me = accounts.user(id("-un").trim()).await.unwrap().expect("me");
    let administrator = id("-Gn").split_whitespace().any(|group| group == "admin");
    assert_eq!(me.uid.to_string(), id("-u").trim());
    assert_eq!(me.administrator, administrator);
    assert_eq!(me.in_control_group, administrator);

    let administrators = accounts.administrators().await.unwrap();
    assert!(administrators.iter().all(|user| user.administrator));
    assert!(administrators.contains(&root));
    assert_eq!(administrators.contains(&me), administrator);
    assert!(!administrators.contains(&ordinary));

    // The one on the other end of the socket is known by a number.
    assert_eq!(accounts.user_by_id(me.uid).await, Ok(Some(me)));
    assert_eq!(accounts.user_by_id(ordinary.uid).await, Ok(Some(ordinary)));
    assert_eq!(accounts.user_by_id(4_000_000_000).await, Ok(None));
}

/// Nobody but root can put something in the place of what root runs or keeps there (DMN-13).
#[cfg(target_os = "macos")]
#[test]
fn dmn_11_dmn_13_fartlek_s_files_go_where_only_root_can_make_them() {
    use std::os::unix::fs::MetadataExt;

    let paths = native().layout.paths().unwrap();
    assert_eq!(paths.state_dir, Path::new("/var/db/fartlek"));
    assert_eq!(paths.socket, Path::new("/var/run/fartlek/daemon.sock"));
    let log = paths.daemon_log.clone().unwrap();
    assert_eq!(log, Path::new("/var/log/fartlek/daemon.log"));
    for path in [&paths.state_dir, &paths.daemon_program] {
        let there = path.ancestors().skip(1).filter(|dir| dir.exists());
        for dir in there {
            let found = std::fs::metadata(dir).unwrap();
            assert_eq!(found.uid(), 0, "{dir:?}");
            assert_eq!(found.mode() & 0o022, 0, "{dir:?}");
        }
    }
}

/// GH-3: a token is never saved in a plain file on macOS, so until F-011b nothing saves one.
#[cfg(target_os = "macos")]
#[test]
fn gh_3_macos_does_not_save_a_token_yet() {
    use fartlek_platform::Keychain;

    let keychain = fartlek_platform::keychain();
    assert_not_implemented(keychain.place());
    assert_not_implemented(keychain.load());
    let token = fartlek_core::Secret::new("not-a-real-token".to_owned()).unwrap();
    assert_not_implemented(keychain.save(&token));
    assert_not_implemented(keychain.delete());
}

/// A managed account's home on a volume of its own (ACC-23, STO-3), and telling that volume from the
/// Mac's own disk (ACC-28). The volume is a disk image. This makes a user, so it has to be root, and the
/// machine has to be one that is thrown away.
///
/// Whoever writes the last of `ManagedUsers`, `Directories`, `Exec` and `Volumes` for macOS takes
/// `ignore` away. Until then, `cargo test -p fartlek-platform -- --ignored macos_track` finds it, and it
/// fails. It has never run.
#[cfg(target_os = "macos")]
#[tokio::test]
#[ignore = "macOS track: users and volumes are not implemented on macOS yet"]
async fn macos_track_acc_23_acc_28_sto_3_a_home_on_another_volume_is_the_account_s_alone() {
    use std::fs;
    use std::os::unix::fs::MetadataExt;

    let allowed = std::env::var("FARTLEK_TEST_DESTRUCTIVE").is_ok_and(|value| value == "1");
    assert!(allowed, "this changes the machine it runs on");
    let hdiutil = |args: &[&str]| {
        let status = std::process::Command::new("/usr/bin/hdiutil")
            .args(args)
            .status();
        assert!(status.unwrap().success(), "{args:?}");
    };
    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("disk.dmg");
    let image = image.to_str().unwrap();
    let mounted_at = "/Volumes/fartlek-test";
    let create = ["create", "-size", "64m", "-fs", "APFS"];
    hdiutil(&[&create[..], &["-volname", "fartlek-test", image]].concat());
    hdiutil(&["attach", image, "-owners", "on", "-mountpoint", mounted_at]);

    let platform = native();
    let home = Path::new(mounted_at).join("homes/test");
    fs::create_dir(home.parent().unwrap()).unwrap();
    let wanted = ManagedUser {
        name: "_fartlek-test".to_owned(),
        mark: Mark::new(1),
        home: home.clone(),
        uid: None,
    };
    let user = platform.managed_users.ensure(&wanted).await.unwrap();
    assert_eq!(user.home, home);
    platform.directories.give(&home, &user).await.unwrap();
    let run = async |user: &str, program: &str, args: &[&str], working_dir: &Path| {
        let command = Command {
            user: RunAs::User(user.to_owned()),
            program: program.into(),
            args: args.iter().map(Into::into).collect(),
            env: Environment::new(),
            working_dir: working_dir.to_owned(),
        };
        platform.exec.run(command).await.unwrap().success()
    };
    let cache = home.join("cache");
    let path = cache.to_str().unwrap();
    assert!(run(&user.name, "/usr/bin/touch", &[path], &home).await);
    assert_eq!(fs::metadata(&cache).unwrap().uid(), user.uid);
    assert_eq!(fs::metadata(&home).unwrap().mode() & 0o7777, 0o700);
    // Nobody else can read it, not even a file that everyone may read.
    assert!(!run("nobody", "/bin/cat", &[path], Path::new("/")).await);

    let volume = async |path: &Path| platform.volumes.holding(path).await.unwrap().unwrap().id;
    assert_eq!(volume(&home).await, volume(Path::new(mounted_at)).await);
    // People's homes and the default storage root are on one volume, and it is not this one.
    let own = volume(Path::new("/Users")).await;
    assert_eq!(volume(Path::new("/Library/Application Support")).await, own);
    assert_ne!(volume(&home).await, own);

    let deleted = platform.managed_users.delete(&wanted.name, &wanted.mark);
    assert!(deleted.await.unwrap());
    hdiutil(&["detach", mounted_at]);
}
