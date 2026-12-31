//! The users that Fartlek makes, on a real Mac. All of this needs root, and is only for a machine that is
//! thrown away.
#![cfg(target_os = "macos")]

use std::path::Path;
use std::process;

use fartlek_core::runner::Mark;
use fartlek_platform::{Command, Environment, Error, ManagedUser, Platform, RunAs, User, native};

fn destructive() -> Platform {
    let allowed = std::env::var("FARTLEK_TEST_DESTRUCTIVE").is_ok_and(|value| value == "1");
    assert!(allowed, "this changes the machine it runs on");
    assert!(rustix::process::geteuid().is_root(), "run it as root");
    native()
}

fn wanted(name: &str, mark: u64) -> ManagedUser {
    ManagedUser {
        name: name.to_owned(),
        mark: Mark::new(mark),
        home: "/private/var/fartlek-no-such-home".into(),
        uid: None,
    }
}

/// Leaves no user and no group behind, however the test ended.
struct CleanUp(&'static str);

impl Drop for CleanUp {
    fn drop(&mut self) {
        dscl(&["-delete", &format!("/Users/{}", self.0)]);
        dscl(&["-delete", &format!("/Groups/{}", self.0)]);
    }
}

fn dscl(args: &[&str]) -> String {
    let output = process::Command::new("/usr/bin/dscl")
        .arg(".")
        .args(args)
        .output()
        .expect("dscl");
    String::from_utf8([output.stdout, output.stderr].concat()).expect("text")
}

/// What one attribute of a user is.
fn read(name: &str, key: &str) -> String {
    dscl(&["-read", &format!("/Users/{name}"), key])
        .trim()
        .to_owned()
}

async fn run(platform: &Platform, user: &User, program: &str, args: &[&str]) -> (bool, String) {
    let command = Command {
        user: RunAs::User(user.name.clone()),
        program: program.into(),
        args: args.iter().map(Into::into).collect(),
        env: Environment::new(),
        working_dir: "/".into(),
    };
    let output = platform.exec.run(command).await.expect("it ran");
    let said = [&output.stdout[..], &output.stderr].concat();
    (output.success(), String::from_utf8(said).expect("text"))
}

#[tokio::test]
#[ignore = "changes the machine"]
async fn destructive_acc_1_acc_22_a_user_that_is_made_has_no_rights_and_cannot_sign_in() {
    let platform = destructive();
    let wanted = wanted("_fartlek-test-rights", 1);
    let _clean_up = CleanUp("_fartlek-test-rights");
    let made = platform.managed_users.ensure(&wanted).await.unwrap();
    assert_eq!((&made.name, &made.home), (&wanted.name, &wanted.home));
    assert!(!made.administrator && !made.in_control_group && !made.is_root());
    assert!((450..500).contains(&made.uid), "{made:?}");
    let found = platform.accounts.user(&made.name).await.unwrap();
    assert_eq!(found, Some(made.clone()));
    let found = platform.accounts.user_by_id(made.uid).await.unwrap();
    assert_eq!(found, Some(made.clone()));
    let administrators = platform.accounts.administrators().await.unwrap();
    assert!(!administrators.contains(&made));
    assert!(!Path::new(&wanted.home).exists(), "its home is only named");

    assert_eq!(read(&made.name, "IsHidden"), "dsAttrTypeNative:IsHidden: 1");
    assert_eq!(read(&made.name, "UserShell"), "UserShell: /usr/bin/false");
    let password = read(&made.name, "AuthenticationAuthority");
    assert!(password.starts_with("No such key"), "{password}");
    for password in ["", "*", &*made.name] {
        let said = process::Command::new("/usr/bin/dscl")
            .args([".", "-authonly", &made.name, password])
            .output()
            .unwrap();
        assert!(!said.status.success(), "{password:?}: {said:?}");
    }

    // Its primary group has its name, and nobody else is in it.
    let (_, group) = run(&platform, &made, "/usr/bin/id", &["-gn"]).await;
    assert_eq!(group.trim(), made.name);
    let (_, groups) = run(&platform, &made, "/usr/bin/id", &["-Gn"]).await;
    let has = |group: &str| groups.split_whitespace().any(|has| has == group);
    assert!(has(&made.name) && has("everyone"), "{groups}");
    for group in ["admin", "wheel", "staff"] {
        assert!(!has(group), "{groups}");
    }
    let (became_root, said) = run(&platform, &made, "/usr/bin/sudo", &["-n", "true"]).await;
    assert!(!became_root, "{said}");
}

#[tokio::test]
#[ignore = "changes the machine"]
async fn destructive_acc_21_cli_55_only_what_has_the_mark_is_taken_listed_or_deleted() {
    let platform = destructive();
    let users = &platform.managed_users;
    let ours = wanted("_fartlek-test-mark", 2);
    let _clean_up = CleanUp("_fartlek-test-mark");
    let theirs = ManagedUser {
        mark: Mark::new(3),
        ..ours.clone()
    };
    let made = users.ensure(&ours).await.unwrap();
    assert!(users.list().await.unwrap().contains(&ours.name));
    assert_eq!(
        users.ensure(&theirs).await,
        Err(Error::UserExists(ours.name.clone()))
    );
    assert_eq!(users.find(&theirs.name, &theirs.mark).await, Ok(None));
    assert_eq!(users.delete(&theirs.name, &theirs.mark).await, Ok(false));
    assert_eq!(users.find(&ours.name, &ours.mark).await, Ok(Some(made)));

    // One that carries none of Fartlek's marks is somebody else's.
    dscl(&["-delete", "/Users/_fartlek-test-mark", "Comment"]);
    assert!(!users.list().await.unwrap().contains(&ours.name));
    assert_eq!(
        users.ensure(&ours).await,
        Err(Error::UserExists(ours.name.clone()))
    );
    assert_eq!(users.delete(&ours.name, &ours.mark).await, Ok(false));
    assert!(platform.accounts.user(&ours.name).await.unwrap().is_some());
}

#[tokio::test]
#[ignore = "changes the machine"]
async fn destructive_acc_25_a_user_that_was_half_made_is_finished_and_nothing_is_done_twice() {
    let platform = destructive();
    let users = &platform.managed_users;
    let ours = wanted("_fartlek-test-half", 4);
    let _clean_up = CleanUp("_fartlek-test-half");
    let _clean_up_other = CleanUp("_fartlek-test-other");
    let made = users.ensure(&ours).await.unwrap();
    dscl(&["-delete", "/Users/_fartlek-test-half", "IsHidden"]);
    dscl(&["-delete", "/Groups/_fartlek-test-half"]);
    for _ in 0..2 {
        assert_eq!(users.ensure(&ours).await, Ok(made.clone()));
        assert_eq!(read(&ours.name, "IsHidden"), "dsAttrTypeNative:IsHidden: 1");
        let (_, group) = run(&platform, &made, "/usr/bin/id", &["-gn"]).await;
        assert_eq!(group.trim(), ours.name);
    }
    // Only the group is left of one whose deletion was interrupted.
    dscl(&["-delete", "/Users/_fartlek-test-half"]);
    for _ in 0..2 {
        assert_eq!(users.delete(&ours.name, &ours.mark).await, Ok(true));
        assert_eq!(platform.accounts.user(&ours.name).await, Ok(None));
        let group = dscl(&["-list", "/Groups"]);
        assert!(!group.lines().any(|group| group == ours.name));
    }

    // It can have the id again that it had, unless that is somebody's by now.
    let again = ManagedUser {
        uid: Some(made.uid),
        ..ours
    };
    assert_eq!(users.ensure(&again).await.unwrap().uid, made.uid);
    let taken = ManagedUser {
        name: "_fartlek-test-other".to_owned(),
        ..again.clone()
    };
    let refused = users.ensure(&taken).await.unwrap_err();
    assert!(
        refused.to_string().contains("another user has the id"),
        "{refused}"
    );
    assert_eq!(users.delete(&again.name, &again.mark).await, Ok(true));
}

/// Whoever has asked about a user before is told that it was deleted, or made again.
#[tokio::test]
#[ignore = "changes the machine"]
async fn destructive_acc_13_a_user_that_somebody_else_deletes_is_missed() {
    let platform = destructive();
    let ours = wanted("_fartlek-test-gone", 5);
    let _clean_up = CleanUp("_fartlek-test-gone");
    let made = platform.managed_users.ensure(&ours).await.unwrap();
    let accounts = &platform.accounts;
    assert_eq!(accounts.user(&ours.name).await, Ok(Some(made.clone())));
    assert_eq!(accounts.user_by_id(made.uid).await, Ok(Some(made.clone())));
    dscl(&["-delete", "/Users/_fartlek-test-gone"]);
    assert_eq!(accounts.user(&ours.name).await, Ok(None));
    assert_eq!(accounts.user_by_id(made.uid).await, Ok(None));
    let other = ManagedUser {
        uid: Some(made.uid - 40),
        ..ours
    };
    let again = platform.managed_users.ensure(&other).await.unwrap();
    assert_ne!(again.uid, made.uid);
    assert_eq!(accounts.user(&other.name).await, Ok(Some(again)));
}
