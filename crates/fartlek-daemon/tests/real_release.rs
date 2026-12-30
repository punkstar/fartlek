//! The one test that needs the real GitHub. It is started by hand, with the workflow "Real
//! release", and never by `cargo xtask check`.

use fartlek_core::package::{MachineKind, published_checksum};
use fartlek_daemon::packages::Packages;
use fartlek_daemon::storage::Storage;
use fartlek_github::Releases;
use fartlek_platform::fake::FakePlatform;
use fartlek_store::Store;

/// Downloads the newest release for every kind of machine, and shows that what
/// `specs/runners/upstream.md` says under "Packages" is so.
#[tokio::test]
#[ignore = "it asks the real GitHub and downloads several hundred megabytes"]
async fn run_10_run_11_run_15_the_real_release_can_be_used() {
    // So that `--include-ignored` alone does not reach it. Some machines add a credential to
    // whatever is sent to GitHub.
    assert_eq!(
        std::env::var("FARTLEK_TEST_REAL_GITHUB").as_deref(),
        Ok("1"),
        "This test asks the real GitHub. Set FARTLEK_TEST_REAL_GITHUB=1 if that is meant."
    );
    let releases = || Releases::github_com().unwrap();
    let release = releases().newest().await.unwrap();
    println!("The newest release is {}.", release.tag);
    let notes = release.notes.as_deref().unwrap();
    for kind in MachineKind::ALL {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).await.unwrap();
        let volumes = FakePlatform::new(dir.path()).unwrap().platform().volumes;
        let storage = Storage::open(&store, &*volumes, &dir.path().join("data")).await;
        let package = Packages::new(releases(), kind, storage.unwrap())
            .get(None)
            .await;
        let package = package.unwrap();
        let name = package.path().file_name().unwrap().to_str().unwrap();
        let mut files = release.files.iter();
        let file = files.find(|file| file.name == name).unwrap();
        println!("{name}: {} bytes, digest {:?}", file.size, file.digest);
        assert_eq!(package.path().metadata().unwrap().len(), file.size);
        // The part that was only believed: GitHub gives a digest too.
        let digest = file.digest.as_deref();
        assert!(digest.is_some(), "{name} has no digest");
        published_checksum(notes, digest, kind).unwrap();
    }
}
