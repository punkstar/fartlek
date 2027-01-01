//! What a job finds in its environment (RUN-33, RUN-34, ACC-30, ACC-31), printed by the process that
//! runs in the place of GitHub's runner, and what that is made from.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use fartlek_api::accounts::v1::accounts_service_client::AccountsServiceClient;
use fartlek_api::accounts::v1::{Account, SetAccountPathRequest};
use fartlek_api::daemon::v1::Reason;
use fartlek_api::runners::v1::runners_service_client::RunnersServiceClient;
use fartlek_api::runners::v1::{Runner, RunnerState, SetRunnerEnvRequest};
use fartlek_api::simulation::v1::PrintEnvironment;
use fartlek_api::simulation::v1::tell_pretend_runner_request::Order;
use serde_json::Value;
use tonic::{Code, Status};

use crate::adding::error;
use crate::harness::{Fartlek, SimulatedDaemon, fartlek};
use crate::running::{add_web, wait_for, wait_for_state};

const APP: &str = "pretend-person/app";
const DEFAULT_PATH: &str =
    "/opt/homebrew/bin:/opt/homebrew/sbin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin";

type Variables = BTreeMap<String, String>;

fn variables(all: &[(&str, &str)]) -> Variables {
    let all = all.iter();
    all.map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect()
}

/// Puts variables in the environment of a process that nothing may take over: one that nobody knows,
/// and every one that a runner has with another value.
fn plant(command: Fartlek, whose: &str) -> Fartlek {
    let command = command.env(&format!("LEAKED_FROM_{whose}"), "1");
    let names = [
        "LANG", "LOGNAME", "PATH", "SHELL", "USER", "GITHUB_X", "RUNNER_X",
    ];
    names
        .into_iter()
        .fold(command, |command, name| command.env(name, "/leaked"))
}

/// Has the runner `web` print its environment, and returns all of it. `time` is how often it has been
/// asked, this time included.
async fn printed(daemon: &SimulatedDaemon, time: usize) -> Variables {
    let begin = format!("begin {time}\n");
    let end = format!("end {time}\n");
    for order in [
        Order::Print(begin.clone().into_bytes()),
        Order::PrintEnvironment(PrintEnvironment {}),
        Order::Print(end.clone().into_bytes()),
    ] {
        daemon.tell("web", order).await;
    }
    wait_for(daemon, &end, 1).await;
    let log = daemon.runner_log("web");
    let (_, rest) = log.split_once(&begin).expect("the beginning");
    let (all, _) = rest.split_once(&end).expect("the end");
    let all = all.lines().map(|line| {
        let (name, value) = line.split_once('=').expect("a variable");
        (name.to_owned(), value.to_owned())
    });
    let mut all: Variables = all.collect();
    if cfg!(target_os = "macos") {
        // The system's own library puts this into the process that loads it. Nobody passed it on:
        // the shim's own test for RUN-33 looks from a program that does not load that.
        all.remove("__CF_USER_TEXT_ENCODING");
    }
    all
}

async fn set_path(daemon: &SimulatedDaemon, name: &str, path: &str) -> Result<Account, Status> {
    let mut client = AccountsServiceClient::new(daemon.connect().await);
    let request = SetAccountPathRequest {
        name: name.to_owned(),
        path: path.to_owned(),
    };
    let answer = client.set_account_path(request).await?;
    Ok(answer.into_inner().account.expect("the account"))
}

async fn set_env(
    daemon: &SimulatedDaemon,
    name: &str,
    env: &[(&str, &str)],
) -> Result<Runner, Status> {
    let mut client = RunnersServiceClient::new(daemon.connect().await);
    let request = SetRunnerEnvRequest {
        name: name.to_owned(),
        env: variables(env).into_iter().collect(),
    };
    let answer = client.set_runner_env(request).await?;
    Ok(answer.into_inner().runner.expect("the runner"))
}

/// Everything that a job can print is compared with what the spec lists, and the values with what
/// they should be. So whatever leaks from anywhere is one too many.
#[tokio::test]
async fn run_3_run_33_run_34_acc_30_acc_31_a_job_s_environment_is_what_the_spec_lists() {
    let dir = tempfile::tempdir().unwrap();
    let name = dir.path().to_str().unwrap();
    let args = ["daemon", "run", "--simulate", "--empty", "--dir", name];
    let daemon = SimulatedDaemon::start_as(plant(fartlek(&args), "THE_DAEMON"), dir.path());
    daemon.adopt_ci();
    let home = dir.path().join("homes/ci");
    fs::create_dir_all(&home).unwrap();
    // Shells read these. Nothing of Fartlek's does (ACC-31).
    for profile in [
        ".profile",
        ".bash_profile",
        ".bashrc",
        ".zshenv",
        ".zprofile",
        ".zshrc",
    ] {
        let leaks = "export LEAKED_FROM_A_PROFILE=1 PATH=/leaked\n";
        fs::write(home.join(profile), leaks).unwrap();
    }

    let run = |args: &[&str]| {
        let command = plant(daemon.command(args), "THE_CALLER");
        // GitHub's own script writes this one down for later, if it is given it.
        let shown = command.env("JAVA_HOME", "/leaked").run();
        assert_eq!(shown.code, 0, "{shown}");
    };
    run(&["add", APP, "--name", "web", "--env", "MINE=a=b c"]);
    wait_for_state(&daemon, RunnerState::Idle).await;
    let first = printed(&daemon, 1).await;
    let shown_home = Path::new(&first["HOME"]).canonicalize().unwrap();
    assert_eq!(shown_home, home.canonicalize().unwrap());
    let mut expected = variables(&[
        ("HOME", &first["HOME"]),
        ("LANG", "en_US.UTF-8"),
        ("LOGNAME", "ci"),
        ("MINE", "a=b c"),
        ("PATH", DEFAULT_PATH),
        ("SHELL", "/bin/zsh"),
        ("TMPDIR", "/tmp"),
        ("USER", "ci"),
    ]);
    assert_eq!(first, expected);

    // Neither change reaches a runner that runs.
    set_path(&daemon, "ci", "/opt/tools:/bin").await.unwrap();
    set_env(&daemon, "web", &[("OTHER", ""), ("LANG", "C")])
        .await
        .unwrap();
    assert_eq!(printed(&daemon, 2).await, expected);

    run(&["restart", "web", "--now"]);
    wait_for_state(&daemon, RunnerState::Idle).await;
    expected.remove("MINE");
    expected.extend(variables(&[
        ("LANG", "C"),
        ("OTHER", ""),
        ("PATH", "/opt/tools:/bin"),
    ]));
    assert_eq!(printed(&daemon, 3).await, expected);

    // And back to the default.
    set_path(&daemon, "ci", "").await.unwrap();
    run(&["restart", "web", "--now"]);
    wait_for_state(&daemon, RunnerState::Idle).await;
    expected.insert("PATH".to_owned(), DEFAULT_PATH.to_owned());
    assert_eq!(printed(&daemon, 4).await, expected);
}

/// Which file that is and what becomes of its lines is `LoadAndSetEnv` in
/// `src/Runner.Listener/Program.cs` of GitHub's runner, whose stand-in does the same. A
/// job can add to the environment, change what Fartlek passes on, and take it away.
#[tokio::test]
async fn acc_31_a_job_can_change_the_environment_of_later_jobs_of_its_runner() {
    let daemon = SimulatedDaemon::start_with_account();
    add_web(&daemon).await;
    // Its own `PATH` wins over the default (ACC-30), and not over what a job writes.
    set_env(&daemon, "web", &[("PATH", "/own")]).await.unwrap();
    let restart = ["restart", "web", "--now"];
    assert_eq!(daemon.run(&restart).code, 0);
    wait_for_state(&daemon, RunnerState::Idle).await;
    let mut expected = printed(&daemon, 1).await;
    assert_eq!(expected["PATH"], "/own");
    // As a job would, which runs as the account that the directory belongs to.
    let file = daemon.dir().join("state/data/runners/web/.env");
    fs::write(&file, "ADDED=by a job\nPATH=/theirs\nLANG=\n").unwrap();
    // It is read when the runner starts, and not before.
    assert_eq!(printed(&daemon, 2).await, expected);
    assert_eq!(daemon.run(&restart).code, 0);
    wait_for_state(&daemon, RunnerState::Idle).await;
    expected.extend(variables(&[("ADDED", "by a job"), ("PATH", "/theirs")]));
    expected.remove("LANG");
    assert_eq!(printed(&daemon, 3).await, expected);
    // Fartlek does not make the file say anything, nor put it right.
    fs::remove_file(&file).unwrap();
    assert_eq!(daemon.run(&restart).code, 0);
    wait_for_state(&daemon, RunnerState::Idle).await;
    assert_eq!(printed(&daemon, 4).await["PATH"], "/own");
    assert!(!file.exists());
}

/// Both are kept, shown where they are asked for, and in no log. What a variable holds is shown only
/// to programs.
#[tokio::test]
async fn run_3_acc_30_dmn_23_what_was_set_is_kept_and_shown_and_not_logged() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = SimulatedDaemon::start_in(dir.path());
    daemon.adopt_ci();
    add_web(&daemon).await;
    let account = set_path(&daemon, "ci", "/opt/tools").await.unwrap();
    assert_eq!(account.path, "/opt/tools");
    let runner = set_env(&daemon, "web", &[("COLOUR", "hunter2")]).await;
    let settings = runner.unwrap().settings.unwrap();
    assert_eq!(settings.env, [("COLOUR".into(), "hunter2".into())].into());

    let ended = daemon.kill();
    for event in [
        "An account's path was set.",
        "A runner's variables were set.",
    ] {
        let line = ended.log.lines().find(|line| line.contains(event));
        assert!(
            line.expect("it is logged").contains("uid="),
            "{}",
            ended.log
        );
    }
    assert!(!ended.log.contains("hunter2"), "{}", ended.log);

    let daemon = SimulatedDaemon::start_in(dir.path());
    let json = |args: &[&str]| -> Value {
        serde_json::from_str(&daemon.run(args).stdout).expect("one JSON document")
    };
    let accounts = json(&["account", "ls", "--json"]);
    assert_eq!(accounts["accounts"][0]["path"], "/opt/tools");
    let web = json(&["status", "web", "--json"]);
    assert_eq!(web["runners"][0]["env"]["COLOUR"], "hunter2");
    let shown = daemon.run(&["status", "web"]);
    assert!(shown.stdout.contains("COLOUR"), "{shown}");
    assert!(!shown.stdout.contains("hunter2"), "{shown}");
}

#[tokio::test]
async fn run_4_acc_30_dmn_31_what_cannot_be_set_is_refused_and_changes_nothing() {
    let daemon = SimulatedDaemon::start_with_account();
    add_web(&daemon).await;
    for path in ["bin", "/bin:", "~/bin"] {
        let refused = set_path(&daemon, "ci", path).await.unwrap_err();
        assert_eq!(refused.code(), Code::InvalidArgument);
        assert_eq!(error(&refused).field, "path");
    }
    for name in ["GITHUB_TOKEN", "RUNNER_FARTLEK_ENV", "A-B"] {
        let refused = set_env(&daemon, "web", &[("FINE", "1"), (name, "hunter2")]).await;
        let refused = refused.unwrap_err();
        assert_eq!(refused.code(), Code::InvalidArgument);
        assert_eq!(error(&refused).field, "env");
        assert!(!refused.message().contains("hunter2"), "{refused:?}");
    }
    let absent = set_path(&daemon, "absent", "/bin").await.unwrap_err();
    assert_eq!(error(&absent).reason(), Reason::NoSuchAccount);
    let absent = set_env(&daemon, "absent", &[]).await.unwrap_err();
    assert_eq!(error(&absent).reason(), Reason::NoSuchRunner);

    let shown = daemon.run(&["account", "ls", "--json"]).stdout;
    let shown: Value = serde_json::from_str(&shown).unwrap();
    assert_eq!(shown["accounts"][0]["path"], Value::Null);
    let env = printed(&daemon, 1).await;
    assert_eq!((&*env["MINE"], &*env["PATH"]), ("1", DEFAULT_PATH));

    // While a stop waits for a job, nothing else changes the runner (DMN-45).
    daemon.tell("web", Order::StartJob("build".into())).await;
    wait_for_state(&daemon, RunnerState::Busy).await;
    assert_eq!(daemon.run(&["stop", "web", "--no-wait"]).code, 0);
    let busy = set_env(&daemon, "web", &[]).await.unwrap_err();
    assert_eq!(error(&busy).reason(), Reason::OperationInProgress);
}
