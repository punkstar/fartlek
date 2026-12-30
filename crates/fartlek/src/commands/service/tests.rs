//! What depends on who asks, on where the program is and on what fails. A daemon that really runs is
//! in `tests/cli/service.rs`.

use fartlek_platform::fake::{Call, When};
use tempfile::TempDir;

use super::*;

const PROGRAM: &str = "/usr/local/bin/fartlek";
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

#[tokio::test]
async fn dmn_2_a_program_that_others_can_change_never_becomes_the_daemon() {
    let (_dir, fake, target) = machine();
    let program = Path::new(PROGRAM);
    target.may_install(program).await.unwrap();
    target.install(program).await.unwrap();
    target.may_restart().await.unwrap();

    fake.let_others_change(Path::new("/usr/local/bin"));
    let refused = [
        target.may_install(program).await.unwrap_err(),
        target.may_restart().await.unwrap_err(),
    ];
    for refused in refused {
        let why = "users other than root can change /usr/local/bin";
        assert!(refused.why.ends_with(why), "{refused:?}");
    }
    // Nor if nobody can tell.
    let (_dir, fake, target) = machine();
    fake.fail_next(Call::ChangeableByOthers);
    target.may_install(program).await.unwrap_err();
}

#[tokio::test]
async fn dmn_2_installing_finishes_whatever_an_earlier_one_left() {
    let program = Path::new(PROGRAM);
    // Over nothing, and over another program.
    for old in [None, Some(Path::new(OLD))] {
        for when in [When::Before, When::After] {
            for calls in 0.. {
                let (_dir, fake, target) = machine();
                if let Some(old) = old {
                    target.install(old).await.unwrap();
                }
                fake.fail_after_calls(calls, when);
                let install = async || {
                    target.may_install(program).await?;
                    target.install(program).await
                };
                let first = install().await;
                let failed = !fake.forget_countdown();
                assert_eq!(first.is_err(), failed);
                install().await.unwrap();
                let found = target.look(INSTALL).await.unwrap().unwrap();
                assert!(found.running && found.program == program);
                assert!(target.changes_to_install(Some(&found), program).is_empty());
                if !failed {
                    break;
                }
            }
        }
    }
}

#[tokio::test]
async fn dmn_2_uninstalling_finishes_whatever_an_earlier_one_left() {
    for when in [When::Before, When::After] {
        for calls in 0.. {
            let (_dir, fake, target) = machine();
            target.install(Path::new(PROGRAM)).await.unwrap();
            fake.fail_after_calls(calls, when);
            let uninstall = async || {
                target.look(UNINSTALL).await?;
                target.left().await?;
                target.uninstall().await
            };
            let first = uninstall().await;
            let failed = !fake.forget_countdown();
            assert_eq!(first.is_err(), failed);
            uninstall().await.unwrap();
            assert_eq!(target.look(UNINSTALL).await.unwrap(), None);
            if !failed {
                break;
            }
        }
    }
}

#[tokio::test]
async fn cli_20_replacing_another_program_is_a_change_that_says_so() {
    let (_dir, _fake, target) = machine();
    target.install(Path::new(OLD)).await.unwrap();
    let found = target.look(INSTALL).await.unwrap();
    let changes = target.changes_to_install(found.as_ref(), Path::new(PROGRAM));
    let replaces = format!("replace the daemon that is {OLD}");
    assert!(changes[0].steps.contains(&replaces));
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
