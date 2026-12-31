//! The Mac's keychain. It is the one in a home directory made for the test, never that of whoever runs it.
#![cfg(target_os = "macos")]

use std::path::Path;
use std::process::Command;
use std::{env, fs};

use fartlek_core::Secret;
use fartlek_platform::{Keychain, Place, keychain};

const IN_ITS_OWN_HOME: &str = "FARTLEK_TEST_KEYCHAIN";

fn security(home: &Path, args: &[&str]) {
    let output = Command::new("/usr/bin/security")
        .args(args)
        .env("HOME", home)
        .output()
        .expect("security");
    assert!(output.status.success(), "{args:?}: {output:?}");
}

/// Runs one of the tests below in a process of its own, because macOS looks at `HOME` once.
fn run(test: &str, home: &Path) {
    let output = Command::new(env::current_exe().expect("this program"))
        .args(["--exact", "--ignored", "--nocapture", test])
        .env("HOME", home)
        .env(IN_ITS_OWN_HOME, "1")
        .output()
        .expect("this program again");
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{output:?}");
    assert!(said.contains("1 passed"), "{said}");
}

fn require_own_home() {
    assert!(
        env::var_os(IN_ITS_OWN_HOME).is_some(),
        "another test runs this one, in a home directory that it has made"
    );
}

fn saved(keychain: &impl Keychain) -> Option<String> {
    let token = keychain.load().expect("no error");
    token.map(|token| token.expose().to_owned())
}

fn contains(dir: &Path, text: &str) -> bool {
    let entries = fs::read_dir(dir).expect("a directory");
    let mut paths = entries.map(|entry| entry.expect("an entry").path());
    paths.any(|path| {
        if path.is_dir() {
            return contains(&path, text);
        }
        let found = fs::read(&path).unwrap_or_default();
        found
            .windows(text.len())
            .any(|part| part == text.as_bytes())
    })
}

#[test]
fn gh_3_gh_5_a_token_is_kept_in_the_keychain_and_in_no_plain_file() {
    let home = tempfile::tempdir().unwrap();
    for dir in ["Library/Keychains", "Library/Preferences"] {
        fs::create_dir_all(home.path().join(dir)).unwrap();
    }
    security(
        home.path(),
        &["create-keychain", "-p", "test", "test.keychain"],
    );
    security(home.path(), &["default-keychain", "-s", "test.keychain"]);
    run("in_a_keychain", home.path());
}

#[test]
fn gh_1_gh_5_without_a_keychain_nothing_was_saved() {
    let home = tempfile::tempdir().unwrap();
    run("without_a_keychain", home.path());
    assert_eq!(fs::read_dir(home.path()).unwrap().count(), 0);
}

#[test]
#[ignore = "another test runs it"]
fn in_a_keychain() {
    require_own_home();
    let keychain = keychain();
    assert_eq!(keychain.place(), Ok(Place::Keychain));
    assert_eq!(saved(&keychain), None);
    assert_eq!(keychain.delete(), Ok(false));
    for token in ["pretend-one", "pretend-two"] {
        let secret = Secret::new(token.to_owned()).expect("a secret");
        keychain.save(&secret).unwrap();
        assert_eq!(saved(&keychain).as_deref(), Some(token));
        let home = env::home_dir().expect("a home");
        assert!(!contains(&home, token), "it can be read in a file");
    }
    // Nothing that is not a token is taken for one, or quoted (GH-7).
    let not_a_token = Secret::new("two words".to_owned()).expect("a secret");
    keychain.save(&not_a_token).unwrap();
    let error = format!("{0} {0:?}", keychain.load().unwrap_err());
    assert!(!error.contains("words"), "{error}");
    assert_eq!(keychain.delete(), Ok(true));
    assert_eq!(saved(&keychain), None);
}

#[test]
#[ignore = "another test runs it"]
fn without_a_keychain() {
    require_own_home();
    assert_eq!(saved(&keychain()), None);
    assert_eq!(keychain().delete(), Ok(false));
}
