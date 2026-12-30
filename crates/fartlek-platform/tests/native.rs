//! Until the real platforms are written, almost every call says so instead of doing something.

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

#[tokio::test]
async fn the_other_calls_say_that_they_are_not_implemented() {
    let platform = native();
    let name: ServiceName = "web".parse().unwrap();

    assert_not_implemented(platform.layout.paths());
    assert_not_implemented(platform.accounts.user("ci").await);
    assert_not_implemented(platform.accounts.user_by_id(501).await);
    assert_not_implemented(platform.accounts.administrators().await);
    assert_not_implemented(platform.accounts.control_group().await);
    let ci = ManagedUser {
        name: "_fartlek-ci".to_owned(),
        mark: Mark::new(1),
        home: "/nonexistent/ci".into(),
        uid: None,
    };
    assert_not_implemented(platform.managed_users.ensure(&ci).await);
    assert_not_implemented(platform.managed_users.delete(&ci.name, &ci.mark).await);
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
    let service = ServiceSpec {
        name: name.clone(),
        user: "ci".to_owned(),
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
    assert_not_implemented(platform.volumes.holding(Path::new("/")).await);
    let root = Path::new("/");
    assert_not_implemented(platform.volumes.free_space(root).await);
    assert_not_implemented(platform.volumes.mounts_by_itself(root).await);
    assert_not_implemented(platform.volumes.needs_unlocking(root).await);
    assert_not_implemented(platform.volumes.access(root, None).await);
    assert_not_implemented(platform.volumes.access(root, Some("ci")).await);
    assert_not_implemented(platform.volumes.changes().map(|_| ()));
    let daemon = platform.daemon_service;
    let program = Path::new("/usr/bin/true");
    assert_not_implemented(daemon.changeable_by_others(program).await);
    assert_not_implemented(daemon.install(program, "0.1.0").await);
    assert_not_implemented(daemon.restart().await);
    assert_not_implemented(daemon.stop().await);
    assert_not_implemented(daemon.remove().await);
    assert_not_implemented(daemon.inspect().await);
}

/// The proof of the checks on accounts on a real Mac: they are only as good as what the
/// system is read to say. It changes nothing, so it needs no throwaway machine.
///
/// Whoever writes the macOS half of `Accounts` takes `ignore` away. Until then,
/// `cargo test -p fartlek-platform -- --ignored macos_track` finds it, and it fails.
#[cfg(target_os = "macos")]
#[tokio::test]
#[ignore = "macOS track: looking up users is not implemented on macOS yet"]
async fn macos_track_acc_10_acc_11_acc_12_acc_13_users_and_their_groups_are_read_as_they_are() {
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
