//! Until the real platforms are written, almost every call says so instead of doing something.

use fartlek_platform::{Command, Environment, Error, Result, ServiceName, ServiceSpec, native};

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
    assert_not_implemented(platform.accounts.control_group().await);
    let command = Command {
        user: "ci".to_owned(),
        program: "/usr/bin/true".into(),
        args: vec![],
        env: Environment::new(),
        working_dir: "/".into(),
    };
    assert_not_implemented(platform.exec.run(command).await);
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
