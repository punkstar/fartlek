//! Where a token is looked for (GH-1), with a pretend environment, keychain and `gh`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs::{self, Permissions};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use fartlek_core::Secret;
use fartlek_github::{FindError, Found, Source, find_token};
use fartlek_platform::{Keychain, fake};
use tempfile::TempDir;

/// Everything a person could have a token in.
struct Person {
    env: HashMap<&'static str, OsString>,
    home: TempDir,
    notes: RefCell<String>,
}

impl Person {
    /// Has no token anywhere, and no `gh`.
    fn new() -> Self {
        let home = tempfile::tempdir().expect("it works");
        fs::create_dir(home.path().join("bin")).expect("it works");
        let env = HashMap::from([("PATH", home.path().join("bin").into())]);
        let notes = RefCell::default();
        Self { env, home, notes }
    }

    fn set(&mut self, name: &'static str, value: impl Into<OsString>) {
        self.env.insert(name, value.into());
    }

    fn save(&self, token: &str) {
        let token = Secret::new(token.to_owned()).expect("it works");
        fake::keychain(self.home.path())
            .save(&token)
            .expect("it works");
    }

    /// Installs a `gh` that is this shell script.
    fn install_gh(&self, script: &str) -> PathBuf {
        let program = self.home.path().join("bin/gh");
        // A shell writes it, because Linux does not run a file that this process, or one it is
        // just starting, has open for writing.
        let write = "printf '#!/bin/sh\n%s\n' \"$1\" >\"$2\"; chmod 755 \"$2\"";
        let mut shell = std::process::Command::new("sh");
        shell.args(["-c", write, "sh", script]).arg(&program);
        assert!(shell.status().expect("it works").success());
        program
    }

    async fn find(&self) -> Result<Option<Found>, FindError> {
        let env = |name: &str| self.env.get(name).cloned();
        let note = |text: &str| *self.notes.borrow_mut() += &format!("{text}\n");
        let keychain = fake::keychain(self.home.path());
        find_token(&env, &keychain, &note).await
    }

    async fn token(&self) -> Option<(String, Source)> {
        let found = self.find().await.expect("it works")?;
        Some((found.token.expose().to_owned(), found.source))
    }

    async fn notes(&self) -> String {
        self.notes.take();
        self.token().await;
        self.notes.take()
    }
}

#[tokio::test]
async fn gh_1_the_first_source_that_has_a_token_wins() {
    let mut person = Person::new();
    assert_eq!(person.token().await, None);

    // From the last source to the first, each one wins over all those before it.
    person.install_gh("echo from-gh");
    assert_eq!(person.token().await, Some(("from-gh".into(), Source::Gh)));

    person.save("from-the-keychain");
    let place = fake::keychain(person.home.path()).place().unwrap();
    let saved = Some(("from-the-keychain".into(), Source::Saved(place)));
    assert_eq!(person.token().await, saved);

    for (name, token) in [
        ("GITHUB_TOKEN", "from-github-token"),
        ("GH_TOKEN", "from-gh-token"),
        ("FARTLEK_GITHUB_TOKEN", "from-fartlek-github-token"),
    ] {
        person.set(name, token);
        let found = Some((token.into(), Source::Variable(name)));
        assert_eq!(person.token().await, found);
    }
}

#[tokio::test]
async fn gh_1_a_variable_set_to_nothing_does_not_count() {
    let mut person = Person::new();
    person.set("FARTLEK_GITHUB_TOKEN", "");
    person.set("GH_TOKEN", " \n");
    person.set("GITHUB_TOKEN", "one\n");
    let source = Source::Variable("GITHUB_TOKEN");
    assert_eq!(person.token().await, Some(("one".into(), source)));
}

#[tokio::test]
async fn gh_1_a_source_that_cannot_be_used_is_named_and_not_passed_over() {
    let mut person = Person::new();
    person.set("GITHUB_TOKEN", "a-good-one");
    for wrong in [OsString::from("two words"), OsString::from_vec(vec![0xff])] {
        person.set("GH_TOKEN", wrong);
        let error = person.find().await.unwrap_err();
        assert_eq!(error, FindError::NotAToken(Source::Variable("GH_TOKEN")));
    }

    let person = Person::new();
    person.save("two words");
    person.install_gh("echo a-good-one");
    let error = person.find().await.unwrap_err();
    assert!(matches!(error, FindError::Keychain(_)), "{error:?}");
}

#[tokio::test]
async fn gh_1_gh_is_asked_about_github_com_without_the_rest_of_the_environment() {
    let mut person = Person::new();
    let seen = person.home.path().join("seen");
    person.install_gh(&format!(
        "{{ echo \"$@\"; /usr/bin/env; }} > '{}'\necho from-gh",
        seen.display()
    ));
    person.set("GH_CONFIG_DIR", "/the/person/s/own");
    person.set("SOMETHING_ELSE", "private");
    person.set("GITHUB_TOKEN", "");
    assert!(person.token().await.is_some());
    let seen = fs::read_to_string(seen).unwrap();
    assert!(seen.starts_with("auth token --hostname github.com\n"));
    assert!(seen.contains("GH_CONFIG_DIR=/the/person/s/own\n"), "{seen}");
    for name in ["SOMETHING_ELSE", "GITHUB_TOKEN"] {
        assert!(!seen.contains(name), "{seen}");
    }
}

#[tokio::test]
async fn gh_2_a_gh_that_is_missing_or_of_no_use_is_no_error() {
    let mut person = Person::new();
    assert!(person.notes().await.contains("not installed"));
    for (script, note) in [
        ("echo a-token; exit 1", "not signed in"),
        ("echo a-token; kill -9 $$", "not signed in"),
        ("true", "not a token"),
        ("echo two words", "not a token"),
        ("printf 'a\\033[31mtoken'", "not a token"),
        ("yes | tr -d '\\n'", "not signed in"),
    ] {
        person.install_gh(script);
        person.set("PATH", {
            let mut path = person.home.path().join("bin").into_os_string();
            path.push(":/usr/bin:/bin");
            path
        });
        assert!(person.token().await.is_none(), "{script}");
        let notes = person.notes().await;
        assert!(notes.contains(note), "{script}: {notes}");
        assert!(!notes.contains("a-token"), "{notes}");
    }

    // Something that is not a program is no `gh`.
    let program = person.install_gh("echo a-token");
    person.set("PATH", person.home.path().join("bin"));
    fs::set_permissions(&program, Permissions::from_mode(0o644)).unwrap();
    assert!(person.notes().await.contains("not installed"));
}

#[tokio::test]
async fn gh_2_a_gh_that_never_answers_is_given_up_on() {
    let person = Person::new();
    person.install_gh("exec /bin/sleep 60");
    let started = std::time::Instant::now();
    assert!(person.notes().await.contains("took too long"));
    assert!(started.elapsed().as_secs() < 30);
}

#[tokio::test]
async fn gh_1_only_whole_paths_are_searched_for_gh() {
    let mut person = Person::new();
    person.install_gh("echo from-gh");
    // The same directory, said from here.
    let here = std::env::current_dir().unwrap();
    let mut relative = PathBuf::from_iter(here.components().skip(1).map(|_| ".."));
    relative.push(person.home.path().join("bin").strip_prefix("/").unwrap());
    assert!(relative.join("gh").exists());
    person.set("PATH", relative);
    assert_eq!(person.token().await, None);
}
