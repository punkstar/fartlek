use aws_lc_rs::digest::{SHA256, digest};
use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
use fartlek_github::fake::{Call, FakeGitHub};
use fartlek_platform::fake::FakePlatform;
use fartlek_store::Store;
use ruzstd::encoding::{CompressionLevel, compress_to_vec};
use serde_json::json;
use std::os::unix::fs::MetadataExt;
use tempfile::TempDir;
use tokio::net::UnixListener;

use super::*;

/// What is published, before a test changes it.
struct Published {
    arch: Arch,
    key: Ed25519KeyPair,
    image: serde_json::Value,
    packed: Vec<u8>,
}

/// An image whose disk has a hole in it, as real ones do.
fn published(version: u64) -> Published {
    published_for(Arch::Arm64, version)
}

fn published_for(arch: Arch, version: u64) -> Published {
    let mut disk = vec![0; 3 * PIECE + 5];
    disk[0] = 1;
    disk[3 * PIECE] = 2;
    let content = [b"kernel".as_slice(), b"init", &disk].concat();
    let packed = compress_to_vec(&*content, CompressionLevel::Fastest);
    let sha256 = digest(&SHA256, &packed);
    let sha256: String = sha256
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Published {
        arch,
        key: Ed25519KeyPair::generate().expect("a key"),
        image: json!({
            "what": what(arch),
            "version": version,
            "size": packed.len(),
            "sha256": sha256,
            "files": [6, 4, disk.len()],
            "runner": "2.339.0",
        }),
        packed,
    }
}

impl Published {
    fn public(&self) -> String {
        let key = self.key.public_key().as_ref();
        let bytes = [b"\0\0\0\x0bssh-ed25519\0\0\0\x20".as_slice(), key].concat();
        format!("ssh-ed25519 {} \n", BASE64_STANDARD.encode(bytes))
    }

    fn description(&self) -> Vec<u8> {
        let image = self.image.to_string();
        let signature = self.key.sign(image.as_bytes());
        let signature = BASE64_STANDARD.encode(signature.as_ref());
        json!({ "image": image, "signature": signature })
            .to_string()
            .into_bytes()
    }

    fn publish(&self, github: &FakeGitHub) {
        let version = self.image["version"].as_u64().expect("a number");
        github.publish_linux_image(&packed(self.arch, version), self.packed.clone());
        github.publish_linux_image(newest(self.arch), self.description());
    }
}

struct Machine {
    _dir: TempDir,
    github: FakeGitHub,
    images: Images,
}

/// A machine that believes this key.
async fn machine(key: &str) -> Machine {
    machine_for(Arch::Arm64, key).await
}

/// The same, with the images for this.
async fn machine_for(arch: Arch, key: &str) -> Machine {
    let dir = tempfile::tempdir().expect("a directory");
    let socket = dir.path().join("github.sock");
    let github = FakeGitHub::default();
    let listener = UnixListener::bind(&socket).expect("a socket");
    tokio::spawn(github.clone().serve(listener));
    let platform = FakePlatform::new(dir.path()).expect("a machine").platform();
    let store = Store::open(dir.path()).await.expect("a store");
    let root = dir.path().join("data");
    let storage = Storage::open(&store, &platform.volumes, &root).await;
    let releases = Releases::fake(&socket).expect("the fake GitHub");
    let images = Images::signed_with(arch, Arc::new(releases), storage.expect("its storage"), key);
    Machine {
        _dir: dir,
        github,
        images,
    }
}

impl Machine {
    /// Looks as if it were time to.
    async fn look(&self) -> Option<String> {
        *self.images.0.next.lock().await = None;
        self.images.look().await;
        self.images.trouble()
    }

    fn versions(&self) -> Vec<String> {
        let found = fs::read_dir(self.images.dir()).expect("the directory");
        let names = found.map(|entry| entry.expect("an entry").file_name());
        let mut names: Vec<_> = names
            .map(|name| name.to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn age(&self) {
        let current = File::options()
            .write(true)
            .open(self.images.dir().join(CURRENT));
        let long_ago = std::time::SystemTime::now() - 2 * LEAVE_FOR;
        let aged = current.expect("it is there").set_modified(long_ago);
        aged.expect("it is changed");
    }
}

#[tokio::test]
async fn lnx_42_lnx_43_a_newer_image_is_got_and_an_outdated_one_deleted() {
    let old = published(20270101000000);
    let machine = machine(&old.public()).await;
    old.publish(&machine.github);
    assert_eq!(machine.look().await, None);
    assert_eq!(machine.images.current(), Some(20270101000000));
    let image = machine.images.dir().join("20270101000000");
    assert_eq!(fs::read(image.join("kernel")).expect("a kernel"), b"kernel");
    assert_eq!(fs::read(image.join("initrd")).expect("an initrd"), b"init");
    let disk = fs::read(image.join("disk")).expect("a disk");
    assert_eq!(
        (disk.len(), disk[0], disk[3 * PIECE]),
        (3 * PIECE + 5, 1, 2)
    );
    for (path, mode) in [(image.join("disk"), 0o644), (image, 0o755)] {
        let found = fs::metadata(path).expect("it is there");
        assert_eq!(found.mode() & 0o777, mode);
    }

    let new = Published {
        key: old.key,
        ..published(20270108000000)
    };
    new.publish(&machine.github);
    assert_eq!(machine.look().await, None);
    assert_eq!(machine.images.current(), Some(20270108000000));
    // A machine may just be starting from the old one.
    assert_eq!(
        machine.versions(),
        ["20270101000000", "20270108000000", CURRENT]
    );
    machine.age();
    machine.look().await;
    assert_eq!(machine.versions(), ["20270108000000", CURRENT]);
}

#[tokio::test]
async fn lnx_42_github_is_asked_once_an_hour() {
    let image = published(1);
    let machine = machine(&image.public()).await;
    image.publish(&machine.github);
    for _ in 0..3 {
        machine.images.look().await;
    }
    let asked = machine.github.asked();
    let asked = asked.iter().filter(|asked| asked.call == Call::LinuxImage);
    // What there is, and the image.
    assert_eq!(asked.count(), 2);
}

#[tokio::test]
async fn lnx_41_an_older_image_is_never_used() {
    let new = published(2);
    let machine = machine(&new.public()).await;
    new.publish(&machine.github);
    machine.look().await;
    let old = Published {
        key: new.key,
        ..published(1)
    };
    old.publish(&machine.github);
    assert_eq!(machine.look().await, None);
    assert_eq!(machine.images.current(), Some(2));
}

#[tokio::test]
async fn lnx_41_only_what_fartlek_signed_is_used() {
    let good = published(1);
    let machine = machine(&good.public()).await;
    let none = |why: Option<String>, part: &str| {
        let why = why.expect("it is refused");
        assert!(why.contains(part), "{why}");
        assert_eq!(machine.images.current(), None);
        assert!(machine.versions().is_empty());
    };
    none(machine.look().await, "");

    // Another key.
    published(1).publish(&machine.github);
    none(machine.look().await, "not signed by Fartlek");

    // Another text under the same signature.
    good.publish(&machine.github);
    let changed = String::from_utf8(good.description()).expect("text");
    let changed = changed.replace("2.339.0", "2.340.0");
    machine
        .github
        .publish_linux_image(newest(Arch::Arm64), changed.into());
    none(machine.look().await, "not signed by Fartlek");

    // Another image under the same name.
    good.publish(&machine.github);
    let mut packed = good.packed.clone();
    packed[20] ^= 1;
    machine.github.publish_linux_image("linux-1.zst", packed);
    none(machine.look().await, "not the one that was signed");

    good.publish(&machine.github);
    assert_eq!(machine.look().await, None);
}

#[tokio::test]
async fn lnx_65_neither_image_is_taken_for_the_other() {
    for (arch, other) in [(Arch::Arm64, Arch::X64), (Arch::X64, Arch::Arm64)] {
        let mut wrong = published_for(other, 1);
        let machine = machine_for(arch, &wrong.public()).await;
        wrong.publish(&machine.github);
        // There is nothing by the name that it asks for.
        assert!(machine.look().await.is_some());
        // And if somebody puts it there, it says itself what it is.
        wrong.arch = arch;
        wrong.publish(&machine.github);
        let why = machine.look().await.expect("it is refused");
        assert!(why.contains("something else"), "{why}");
        assert_eq!(machine.images.current(), None);

        wrong.image["what"] = json!(what(arch));
        wrong.publish(&machine.github);
        assert_eq!(machine.look().await, None);
        assert_eq!(machine.images.current(), Some(1));
    }
    assert_eq!(newest(Arch::X64), "image-x64.json");
    assert_eq!(packed(Arch::X64, 7), "linux-x64-7.zst");
    assert_eq!(packed(Arch::Arm64, 7), "linux-7.zst");
}

#[tokio::test]
async fn lnx_41_it_has_to_be_all_that_it_says() {
    for files in [[6, 4, 3], [6, 4, u64::MAX], [6, 4, 4 * PIECE as u64]] {
        let mut image = published(1);
        image.image["files"] = json!(files);
        let machine = machine(&image.public()).await;
        image.publish(&machine.github);
        assert!(machine.look().await.is_some(), "{files:?}");
        assert_eq!(machine.images.current(), None);
    }
}

#[test]
fn lnx_41_the_key_is_as_ssh_keygen_writes_it() {
    let line = published(1).public();
    assert!(public_key(&line).is_some());
    for wrong in [
        "",
        "ssh-ed25519",
        "ssh-ed25519 AAAA",
        "ssh-rsa AAAAB3NzaC1yc2E=",
    ] {
        assert_eq!(public_key(wrong), None, "{wrong:?}");
    }
    // What is built in.
    assert!(public_key(SIGNED_WITH).is_some());
}

/// Run by the workflow that builds images, with one that it has just packed.
#[test]
#[ignore = "needs a real image"]
fn lnx_41_a_real_image_is_unpacked() {
    let at = |name| PathBuf::from(std::env::var_os(name).expect("where it is"));
    let (image, packed) = (at("FARTLEK_LINUX_IMAGE"), at("FARTLEK_LINUX_IMAGE_PACKED"));
    let description = fs::read_to_string(packed.join("image.txt")).expect("what it is");
    let description: Image = serde_json::from_str(&description).expect("a description");
    let dir = tempfile::tempdir_in(&packed).expect("a directory");
    let start = std::time::Instant::now();
    keep(dir.path(), &packed.join("image.zst"), &description).expect("it is unpacked");
    println!("Unpacked in {:?}.", start.elapsed());
    assert_eq!(current(dir.path()), Some(description.version));
    for name in FILES {
        let kept = dir.path().join(description.version.to_string()).join(name);
        let mut same = std::process::Command::new("cmp");
        same.arg(&kept).arg(image.join(name));
        assert!(same.status().expect("cmp runs").success(), "{name}");
    }
}
