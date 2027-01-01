//! What every keychain promises, shown with the pretend one, which is a file as on Linux.

use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;

use fartlek_core::Secret;
use fartlek_platform::{Keychain, Place, fake};

fn secret(text: &str) -> Secret {
    Secret::new(text.to_owned()).expect("a secret")
}

fn saved(keychain: &impl Keychain) -> Option<String> {
    let token = keychain.load().expect("no error");
    token.map(|token| token.expose().to_owned())
}

#[test]
fn gh_3_gh_5_a_token_is_saved_replaced_and_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let keychain = fake::keychain(dir.path());
    assert_eq!(saved(&keychain), None);
    assert!(!keychain.delete().unwrap());

    for token in ["one", "two"] {
        keychain.save(&secret(token)).unwrap();
        assert_eq!(saved(&fake::keychain(dir.path())).as_deref(), Some(token));
    }
    fs::write(dir.path().join("other"), "").unwrap();
    assert!(keychain.delete().unwrap());
    assert_eq!(saved(&keychain), None);
    let left: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
    assert_eq!(left.len(), 1, "{left:?}");
}

#[test]
fn gh_3_only_the_user_can_read_the_file() {
    let parent = tempfile::tempdir().unwrap();
    let dir = parent.path().join("made/for/it");
    let keychain = fake::keychain(&dir);
    keychain.save(&secret("one")).unwrap();
    let Place::File(file) = keychain.place().unwrap() else {
        panic!("not a file");
    };
    let mode = |path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&file), 0o600);
    assert_eq!(mode(&dir), 0o700);

    // One that others can read is not used.
    fs::set_permissions(&file, Permissions::from_mode(0o644)).unwrap();
    let error = keychain.load().unwrap_err().to_string();
    assert!(error.contains("other users may open the file"), "{error}");
    // Saving again puts that right.
    keychain.save(&secret("two")).unwrap();
    assert_eq!(mode(&file), 0o600);
}

#[test]
fn gh_7_a_file_that_holds_something_else_is_not_quoted() {
    let dir = tempfile::tempdir().unwrap();
    let keychain = fake::keychain(dir.path());
    keychain.save(&secret("two words")).unwrap();
    let error = format!("{0} {0:?}", keychain.load().unwrap_err());
    assert!(!error.contains("words"), "{error}");
}
