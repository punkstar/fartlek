//! What depends on who asks, on where the program is and on what fails. A daemon that really runs is
//! in `tests/cli/service.rs`.

use std::fs;

use fartlek_platform::fake::{Call, When};
use fartlek_platform::{DAEMON_SERVICE, Environment, ServiceSpec};
use tempfile::TempDir;

use super::*;

/// Another program that is the daemon.
const OLD: &str = "/usr/local/old/fartlek";

/// A machine whose daemon's service exists only in memory. It is taken for the real one, to see
/// what is said there.
fn machine() -> (TempDir, FakePlatform, Target) {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakePlatform::new(dir.path()).unwrap();
    let target = Target {
        machine: Machine::This,
        platform: fake.platform(),
    };
    (dir, fake, target)
}

/// The program that is being installed. It is in somebody's own directory.
fn program(dir: &TempDir) -> PathBuf {
    let home = dir.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let program = home.join("fartlek");
    fs::write(&program, "the program").unwrap();
    program
}

/// Where the copy goes.
fn place(target: &Target) -> PathBuf {
    target.paths(INSTALL).unwrap().daemon_program
}

/// Has the machine run the daemon from somewhere else, as no `install` does.
fn plant_old(dir: &TempDir, fake: &FakePlatform) {
    let service = ServiceSpec {
        name: "daemon".parse().unwrap(),
        user: "root".to_owned(),
        session: None,
        program: OLD.into(),
        args: vec![],
        env: Environment::new(),
        working_dir: dir.path().to_owned(),
        output: dir.path().join("daemon.log"),
    };
    fake.plant_service(DAEMON_SERVICE, service);
}

fn typed(line: &str) -> Vec<String> {
    line.split(' ').map(str::to_owned).collect()
}

#[test]
fn cli_52_only_root_may_go_on_and_anyone_else_gets_the_sudo_command() {
    let (_dir, fake, target) = machine();
    for name in ["install", "uninstall", "restart"] {
        let line = format!("fartlek daemon {name} --json --color never");
        fake.set_caller_is_root(true);
        target.require_root("do it", &typed(&line)).unwrap();
        fake.set_caller_is_root(false);
        let refused = target.require_root("do it", &typed(&line)).unwrap_err();
        assert_eq!(refused.exit, Exit::CommandFailed);
        assert_eq!(refused.next, format!("Run `sudo {line}`."));
    }
}

#[test]
fn cli_52_the_sudo_command_is_what_was_typed_and_safe_to_paste() {
    let line = |words: &[&str]| {
        let words: Vec<_> = words.iter().map(|word| (*word).to_owned()).collect();
        with_sudo(&words)
    };
    assert_eq!(
        line(&["./target/debug/fartlek", "daemon", "install"]),
        "sudo ./target/debug/fartlek daemon install"
    );
    assert_eq!(
        line(&["fartlek", "daemon", "install", "a b; rm", ""]),
        "sudo fartlek daemon install 'a b; rm' ''"
    );
}

/// Homebrew's directories belong to a person, and so does a home. The copy is root's.
#[tokio::test]
async fn dmn_13_a_program_that_others_can_change_is_installed_as_a_copy() {
    let (dir, fake, target) = machine();
    let (program, place) = (program(&dir), place(&target));
    fake.let_others_change(program.parent().unwrap());
    target.may_install(&place).await.unwrap();
    target.install(&program).await.unwrap();
    let found = target.may_restart().await.unwrap();
    assert_eq!(found.program, place);
    assert_eq!(found.version.as_deref(), Some(daemon::CLIENT_VERSION));
    // Whoever changes it now does not change the daemon.
    fs::write(&program, "something else").unwrap();
    assert_eq!(fs::read(&place).unwrap(), b"the program");
}

#[tokio::test]
async fn dmn_13_a_place_that_others_can_change_is_refused() {
    for above in 0..3 {
        let (dir, fake, target) = machine();
        let (program, place) = (program(&dir), place(&target));
        target.install(&program).await.unwrap();
        fs::write(&program, "newer").unwrap();
        let changeable = place.ancestors().nth(above).unwrap();
        fake.let_others_change(changeable);
        let refused = [
            target.may_install(&place).await.unwrap_err(),
            target.may_restart().await.unwrap_err(),
        ];
        for refused in refused {
            let why = format!("users other than root can change {}", changeable.display());
            assert!(refused.why.ends_with(&why), "{refused:?}");
            let next = format!("Make {} root's own", changeable.display());
            assert!(refused.next.starts_with(&next), "{refused:?}");
        }
        target.install(&program).await.unwrap_err();
        assert_eq!(fs::read(&place).unwrap(), b"the program");
    }
    // Nor if nobody can tell.
    let (_dir, fake, target) = machine();
    fake.fail_next(Call::ChangeableByOthers);
    target.may_install(&place(&target)).await.unwrap_err();
}

/// A service that runs a program from a place that is not root's gets a copy by installing.
#[tokio::test]
async fn dmn_13_a_daemon_that_is_no_copy_is_not_restarted_if_others_can_change_it() {
    let (dir, fake, target) = machine();
    plant_old(&dir, &fake);
    target.may_restart().await.unwrap();
    fake.let_others_change(Path::new("/usr/local/old"));
    let refused = target.may_restart().await.unwrap_err();
    let why = "users other than root can change /usr/local/old";
    assert!(refused.why.ends_with(why), "{refused:?}");
    assert!(refused.next.contains("`sudo fartlek daemon install`"));
    target.may_install(&place(&target)).await.unwrap();
    target.install(&program(&dir)).await.unwrap();
    target.may_restart().await.unwrap();
}

#[tokio::test]
async fn dmn_2_dmn_13_installing_finishes_whatever_an_earlier_one_left() {
    // Over nothing, and over another program.
    for old in [false, true] {
        for when in [When::Before, When::After] {
            for calls in 0.. {
                let (dir, fake, target) = machine();
                let (program, place) = (program(&dir), place(&target));
                if old {
                    plant_old(&dir, &fake);
                }
                fake.fail_after_calls(calls, when);
                let install = async || {
                    target.may_install(&place).await?;
                    target.install(&program).await
                };
                let first = install().await;
                let failed = !fake.forget_countdown();
                assert_eq!(first.is_err(), failed);
                install().await.unwrap();
                let found = target.look(INSTALL).await.unwrap().unwrap();
                assert!(found.running && found.program == place);
                assert_eq!(fs::read(&place).unwrap(), b"the program");
                if !failed {
                    break;
                }
            }
        }
    }
}

#[tokio::test]
async fn dmn_2_dmn_13_uninstalling_finishes_whatever_an_earlier_one_left() {
    for when in [When::Before, When::After] {
        for calls in 0.. {
            let (dir, fake, target) = machine();
            target.install(&program(&dir)).await.unwrap();
            fake.fail_after_calls(calls, when);
            let uninstall = async || {
                target.look(UNINSTALL).await?;
                target.require_no_runners().await?;
                target.own_files(&target.paths(UNINSTALL)?, true).await;
                target.uninstall(true).await
            };
            let first = uninstall().await;
            let failed = !fake.forget_countdown();
            assert_eq!(first.is_err(), failed);
            uninstall().await.unwrap();
            assert_eq!(target.look(UNINSTALL).await.unwrap(), None);
            assert!(!place(&target).exists());
            if !failed {
                break;
            }
        }
    }
}

/// Has a runner's service on the machine.
fn plant_runner(dir: &TempDir, fake: &FakePlatform, name: &str) {
    let service = ServiceSpec {
        name: name.parse().unwrap(),
        user: "ci".to_owned(),
        session: None,
        program: dir.path().join("program/fartlek"),
        args: vec![],
        env: Environment::new(),
        working_dir: dir.path().to_owned(),
        output: dir.path().join("service.log"),
    };
    fake.plant_service(&format!("tech.nickjones.fartlek.runner.{name}"), service);
}

#[tokio::test]
async fn dmn_14_uninstalling_is_refused_while_a_runner_has_a_service() {
    let (dir, fake, target) = machine();
    target.install(&program(&dir)).await.unwrap();
    // The daemon's own service is not a runner's.
    target.require_no_runners().await.unwrap();
    plant_runner(&dir, &fake, "web");
    plant_runner(&dir, &fake, "app");
    let refused = target.require_no_runners().await.unwrap_err();
    assert_eq!(refused.exit, Exit::Refused);
    assert!(refused.why.ends_with(": app, web"), "{refused:?}");
    // This one exists only in memory, so nothing answers.
    assert_eq!(
        refused.next,
        "The daemon is not running, so start it first with `sudo fartlek daemon restart`. Stop \
         them with `fartlek stop --all`, then run the command again."
    );
    // Without a service there is nothing to restart.
    target.platform.daemon_service.remove().await.unwrap();
    let refused = target.require_no_runners().await.unwrap_err();
    let install = "with `sudo fartlek daemon install`";
    assert!(refused.next.contains(install), "{refused:?}");
    // Nor is it done if nobody can tell.
    fake.fail_next(Call::ListServices);
    target.require_no_runners().await.unwrap_err();
}

/// An `add` or a `start` was in progress when the daemon was told to stop, and got as far as this.
#[tokio::test]
async fn dmn_14_a_service_that_an_operation_makes_while_the_daemon_stops_is_seen() {
    let (dir, fake, target) = machine();
    target.install(&program(&dir)).await.unwrap();
    let user = fake.add_user("ci").name;
    let web = ServiceSpec {
        name: "web".parse().unwrap(),
        user,
        session: None,
        program: place(&target),
        args: vec!["shim".into(), "web".into()],
        env: Environment::new(),
        working_dir: dir.path().to_owned(),
        output: dir.path().join("service.log"),
    };
    fake.before_daemon_stops(|machine| async move {
        let supervisor = machine.platform().supervisor;
        let name = web.name.clone();
        supervisor.create(web).await.unwrap();
        supervisor.start(&name).await.unwrap();
    });
    // As `uninstall` does it.
    target.require_no_runners().await.unwrap();
    let refused = target.uninstall(true).await.unwrap_err();
    assert_eq!(refused.exit, Exit::Refused);
    assert!(refused.why.ends_with(": web"), "{refused:?}");
    assert_eq!(
        refused.next,
        "An operation was still in progress, and made this while the daemon was stopping. Nothing was \
         deleted. The daemon is not running, so start it first with `sudo fartlek daemon restart`. \
         Stop it with `fartlek stop web`, then run the command again."
    );
    // The runner goes on, and could start again.
    let web = "web".parse().unwrap();
    assert!(fake.service(&web).is_some());
    assert_eq!(fs::read(place(&target)).unwrap(), b"the program");
    let found = target.look(UNINSTALL).await.unwrap().unwrap();
    assert!(!found.running && found.program == place(&target));

    // What it says to do works.
    target.may_restart().await.unwrap();
    target.platform.daemon_service.restart().await.unwrap();
    assert!(target.look(UNINSTALL).await.unwrap().unwrap().running);
    target.platform.supervisor.remove(&web).await.unwrap();
    target.uninstall(true).await.unwrap();
    assert_eq!(target.look(UNINSTALL).await.unwrap(), None);
    assert!(!place(&target).exists());
}

/// Whoever is not root may not look into the state directory, and is told what root would do. It says
/// nothing that nobody knows.
#[tokio::test]
async fn cli_52_dmn_15_a_dry_run_without_root_does_not_say_what_it_cannot_see() {
    let (dir, _fake, target) = machine();
    let paths = target.paths(UNINSTALL).unwrap();
    let mut files = Files {
        state_dir: Some(paths.state_dir.clone()),
        unknown: Some("Permission denied".to_owned()),
        ..Files::default()
    };
    let last_step = |files: &Files, is_root| {
        let copy = Some(&*paths.daemon_program);
        let change = target.own(&paths, files).change(copy, is_root);
        change.unwrap().steps.pop().unwrap()
    };
    let state = dir.path().join("state");
    let state = state.display();
    assert_eq!(
        last_step(&files, false),
        format!("delete the state directory {state}, if nothing of anyone's is left in it")
    );
    let why = "because Permission denied";
    assert_eq!(
        last_step(&files, true),
        format!("leave the state directory {state}, {why}")
    );
    // The daemon has said that there is a runner, so it stays whatever else is there.
    files.runners.push("web".to_owned());
    assert_eq!(
        last_step(&files, false),
        format!("leave the state directory {state}, {why}")
    );
}

/// Nobody could look, so nobody knows.
#[tokio::test]
async fn dmn_14_nothing_is_deleted_if_nobody_can_tell_what_was_made_meanwhile() {
    let (dir, fake, target) = machine();
    target.install(&program(&dir)).await.unwrap();
    fake.fail_next(Call::ListServices);
    let failure = target.uninstall(true).await.unwrap_err();
    assert!(failure.next.contains("nothing was deleted"), "{failure:?}");
    assert!(place(&target).exists());
    assert!(target.look(UNINSTALL).await.unwrap().is_some());
}

#[tokio::test]
async fn cli_20_replacing_another_program_is_a_change_that_says_so() {
    let (dir, fake, target) = machine();
    plant_old(&dir, &fake);
    let (program, place) = (program(&dir), place(&target));
    let steps = async || {
        let found = target.look(INSTALL).await.unwrap();
        change_to_install(found.as_ref(), &program, &place).steps
    };
    let replaces = format!("replace the daemon that is {OLD}");
    assert!(steps().await.contains(&replaces));
    // Its own copy is no other program.
    target.install(&program).await.unwrap();
    assert!(
        !steps()
            .await
            .iter()
            .any(|step| step.contains("the daemon that is"))
    );
}

/// The time passes by itself, because there is nothing else to wait for.
#[tokio::test(start_paused = true)]
async fn cli_10_cli_52_a_daemon_that_never_answers_is_a_failure_that_names_the_log() {
    let (dir, _fake, target) = machine();
    let asked = Instant::now();
    let failure = target.answers(START).await.unwrap_err();
    let waited = asked.elapsed();
    let limit = Duration::from_secs(30);
    assert!(waited >= limit && waited < limit + Duration::from_secs(1));
    assert_eq!(failure.exit, Exit::DaemonUnreachable);
    let log = dir.path().join("daemon.log");
    assert!(failure.next.contains(&*log.to_string_lossy()));
    assert!(failure.next.contains("`sudo fartlek daemon restart`"));
}

#[tokio::test]
async fn cli_10_restarting_what_is_not_installed_names_the_command_that_installs_it() {
    let (_dir, _fake, target) = machine();
    let failure = target.may_restart().await.unwrap_err();
    assert_eq!(failure.why, "it is not installed");
    assert!(failure.next.contains("`sudo fartlek daemon install`"));
}

/// The parser lets neither through, and if it did, the real machine would still be out of reach.
#[test]
fn cli_57_dmn_4_half_a_pretend_machine_is_never_the_real_one() {
    for (simulate, dir) in [(true, None), (false, Some("/tmp".into()))] {
        let args = MachineArgs { simulate, dir };
        let refused = Target::new("do it", &args).err().expect("a failure");
        assert_eq!(refused.exit, Exit::WrongCommandLine);
    }
}
