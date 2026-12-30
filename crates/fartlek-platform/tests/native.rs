//! Until the real platforms are written, each call says so instead of doing something.

use fartlek_platform::{Command, Environment, Error, Result, ServiceName, ServiceSpec, native};

fn assert_not_implemented<T: std::fmt::Debug>(result: Result<T>) {
    let error = result.expect_err("nothing is implemented yet");
    assert!(matches!(error, Error::NotImplemented { .. }), "{error:?}");
    let message = error.to_string();
    assert!(message.contains("not implemented"), "{message}");
    assert!(message.contains("--simulate"), "{message}");
}

#[tokio::test]
async fn every_call_says_it_is_not_implemented() {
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
