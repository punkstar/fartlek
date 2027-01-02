//! The image that Linux machines start from: finding out whether there is a newer one, getting it, and
//! keeping it where no runner's user can change it (LNX-40 to LNX-43).
//!
//! A workflow of Fartlek's repository publishes two files. `image.json` says which image is the newest,
//! and is signed. The image itself is one zstd stream with its files one after another. What it has to be
//! is in the signed part, so nothing that arrives is unpacked before it is known to be that.
//!
//! ```text
//! <storage root>/cache/linux/
//!   current             the name of the one that machines start from
//!   20270101143000/     kernel, initrd, disk
//!   .unpacking-…        not finished
//! ```
//!
//! For x64 there are a second pair of files and a second directory like these (LNX-65).

use std::fs::{self, File, Permissions};
use std::io::{self, BufReader, ErrorKind, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use aws_lc_rs::signature::{ED25519, UnparsedPublicKey};
use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use fartlek_core::package::Sha256;
use fartlek_core::runner::Arch;
use fartlek_github::{DownloadError, Limits, Releases};
use ruzstd::decoding::StreamingDecoder;
use serde::Deserialize;
use tokio::time::Instant;

use crate::files::own_directory;
use crate::packages::checksum_of;
use crate::storage::{DIR_MODE, Storage};

#[cfg(test)]
mod tests;

/// The public half of the key that images are signed with, as `ssh-keygen` writes it. The other half is
/// a secret of this repository's workflows, which only `main` can use.
const SIGNED_WITH: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIPWOuANay5sZI9/WFh/PIFcUCGIElN2JWjkXytAv8Ezf";

/// What the signed part says that an image is, so that neither is ever taken for the other (LNX-65).
fn what(arch: Arch) -> &'static str {
    match arch {
        Arch::Arm64 => "fartlek-linux-image",
        Arch::X64 => "fartlek-linux-image-x64",
    }
}

/// The file that says which one is the newest.
fn newest(arch: Arch) -> &'static str {
    match arch {
        Arch::Arm64 => "image.json",
        Arch::X64 => "image-x64.json",
    }
}

/// The image's own file.
fn packed(arch: Arch, version: u64) -> String {
    match arch {
        Arch::Arm64 => format!("linux-{version}.zst"),
        Arch::X64 => format!("linux-x64-{version}.zst"),
    }
}

pub(crate) const CURRENT: &str = "current";
pub(crate) const FILES: [&str; 3] = ["kernel", "initrd", "disk"];
pub(crate) const UNPACKING: &str = ".unpacking-";

/// How long the newest image is believed to be the newest (LNX-42).
const LOOK_EVERY: Duration = Duration::from_secs(60 * 60);
/// How long until the next try, if that did not work.
const AGAIN_AFTER: Duration = Duration::from_secs(5 * 60);
/// How long an image stays after there is a newer one. A machine that is just being made copies its disk
/// and reads its kernel in less.
const LEAVE_FOR: Duration = Duration::from_secs(10 * 60);

/// The largest that are accepted, whoever has signed them. GitHub publishes no file of more than 2 GB.
const LARGEST: u64 = 2 << 30;
const LARGEST_UNPACKED: u64 = 16 << 30;
const SILENCE: Duration = Duration::from_secs(30);
const LONGEST_DOWNLOAD: Duration = Duration::from_secs(60 * 60);
/// A piece of a file that has only zeros is not written. So a disk that is mostly empty takes little room.
const PIECE: usize = 1 << 20;

/// What the signature is for.
#[derive(Debug, Deserialize)]
struct Image {
    what: String,
    /// When it was built, as a number that only grows, such as 20270101143000.
    version: u64,
    size: u64,
    sha256: String,
    /// How long each of [`FILES`] is, in that order.
    files: [u64; 3],
}

#[derive(Deserialize)]
struct Signed {
    /// An [`Image`] as text, because the signature is for exactly these bytes.
    image: String,
    signature: String,
}

/// The images on this machine for one kind of job, and where newer ones come from. Clones are the same ones.
#[derive(Clone)]
pub struct Images(Arc<Inner>);

struct Inner {
    arch: Arch,
    releases: Arc<Releases>,
    storage: Storage,
    signed_with: String,
    next: tokio::sync::Mutex<Option<Instant>>,
    trouble: Mutex<Option<String>>,
}

impl Images {
    pub fn new(arch: Arch, releases: Arc<Releases>, storage: Storage) -> Self {
        Self::signed_with(arch, releases, storage, SIGNED_WITH)
    }

    fn signed_with(arch: Arch, releases: Arc<Releases>, storage: Storage, key: &str) -> Self {
        Self(Arc::new(Inner {
            arch,
            releases,
            storage,
            signed_with: key.to_owned(),
            next: tokio::sync::Mutex::default(),
            trouble: Mutex::default(),
        }))
    }

    /// Where the images are.
    pub fn dir(&self) -> PathBuf {
        self.0.storage.root().images(self.0.arch)
    }

    /// Which image the next machine starts from.
    pub fn current(&self) -> Option<u64> {
        current(&self.dir())
    }

    /// Why the last try to get a newer one failed. It completes "because …".
    pub fn trouble(&self) -> Option<String> {
        let trouble = self.0.trouble.lock();
        trouble.unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Gets a newer image if there is one, and deletes the ones that no machine needs. Asks GitHub only
    /// if it is time to.
    pub async fn look(&self) {
        // Two at once would get the same one twice.
        let mut next = self.0.next.lock().await;
        if self.0.storage.check().await.is_err() {
            return;
        }
        if let Err(error) = tidy(&self.dir()) {
            tracing::warn!("An outdated Linux image could not be deleted: {error}");
        }
        if next.is_some_and(|next| Instant::now() < next) {
            return;
        }
        let got = self.get().await;
        let wait = if got.is_ok() { LOOK_EVERY } else { AGAIN_AFTER };
        *next = Some(Instant::now() + wait);
        let trouble = got.err();
        let before = self.0.trouble.lock();
        let mut before = before.unwrap_or_else(PoisonError::into_inner);
        if let Some(why) = &trouble
            && *before != trouble
        {
            tracing::warn!(why, "There is no newer Linux image.");
        }
        *before = trouble;
    }

    /// The error completes "because …".
    async fn get(&self) -> Result<(), String> {
        let root = self.0.storage.prepare();
        let root = root.map_err(|error| part(&error))?;
        let dir = root.images(self.0.arch);
        own_directory(&dir, DIR_MODE).map_err(|error| part(&error))?;
        let arch = self.0.arch;
        let signed = self.download(&dir, newest(arch), 64 * 1024).await?;
        let signed = fs::read(signed.path()).map_err(|error| part(&error))?;
        let image = verified(arch, &signed, &self.0.signed_with)?;
        if let Some(current) = current(&dir)
            && image.version <= current
        {
            return Ok(());
        }
        tracing::info!(
            version = image.version,
            arch = arch.name(),
            bytes = image.size,
            "Downloading a Linux image."
        );
        let name = packed(arch, image.version);
        let packed = self.download(&dir, &name, image.size).await?;
        let found = checksum_of(packed.path()).await;
        let found = found.map_err(|error| part(&error))?;
        if Sha256::parse(&image.sha256) != Some(found) {
            return Err("the image that arrived is not the one that was signed".to_owned());
        }
        let version = image.version;
        let unpacking = tokio::task::spawn_blocking(move || keep(&dir, packed.path(), &image));
        let unpacked = unpacking.await.unwrap_or_else(|error| Err(error.into()));
        unpacked.map_err(|error| format!("it could not be unpacked: {}", part(&error)))?;
        tracing::info!(version, arch = arch.name(), "There is a new Linux image.");
        Ok(())
    }

    async fn download(
        &self,
        dir: &Path,
        name: &str,
        size: u64,
    ) -> Result<tempfile::NamedTempFile, String> {
        let file = tempfile::Builder::new()
            .prefix(UNPACKING)
            .tempfile_in(dir)
            .map_err(|error| part(&error))?;
        let mut to = tokio::fs::File::from_std(file.reopen().map_err(|error| part(&error))?);
        let limits = Limits {
            size,
            silence: SILENCE,
            time: LONGEST_DOWNLOAD,
        };
        let downloaded = self.0.releases.linux_image(name, &limits, &mut to).await;
        downloaded.map_err(|error| match error {
            DownloadError::GitHub(error) => part(&error),
            DownloadError::Save(error) => format!("it could not be saved: {}", part(&error)),
        })?;
        Ok(file)
    }
}

fn part(error: &dyn std::fmt::Display) -> String {
    error.to_string().trim_end_matches('.').to_owned()
}

/// The key in a line of `ssh-keygen`: three texts, each after its length, of which the key is the last.
fn public_key(line: &str) -> Option<[u8; 32]> {
    let bytes = BASE64_STANDARD.decode(line.split_whitespace().nth(1)?);
    let bytes = bytes.ok()?;
    let key = bytes.strip_prefix(b"\0\0\0\x0bssh-ed25519\0\0\0\x20")?;
    key.try_into().ok()
}

/// What is signed, if it is signed with this key (LNX-41).
fn verified(arch: Arch, signed: &[u8], key: &str) -> Result<Image, String> {
    let key = public_key(key).ok_or("this version of Fartlek has no key to check images with")?;
    let signed: Signed =
        serde_json::from_slice(signed).map_err(|_| "what GitHub has is no image's description")?;
    let signature = BASE64_STANDARD.decode(&signed.signature);
    let signature = signature.map_err(|_| "the image's signature is damaged")?;
    UnparsedPublicKey::new(&ED25519, key)
        .verify(signed.image.as_bytes(), &signature)
        .map_err(|_| "the image was not signed by Fartlek")?;
    let image: Image = serde_json::from_str(&signed.image)
        .map_err(|_| "the image's description is for a newer Fartlek")?;
    let unpacked = image
        .files
        .iter()
        .try_fold(0_u64, |sum, size| sum.checked_add(*size));
    if image.what != what(arch)
        || image.size > LARGEST
        || unpacked.is_none_or(|unpacked| unpacked > LARGEST_UNPACKED)
    {
        return Err("the image's description is for something else".to_owned());
    }
    Ok(image)
}

fn current(dir: &Path) -> Option<u64> {
    let name = fs::read_to_string(dir.join(CURRENT)).ok()?;
    let version = version(name.trim_end())?;
    dir.join(version.to_string()).is_dir().then_some(version)
}

/// Only what such a directory is called.
pub(crate) fn version(name: &str) -> Option<u64> {
    let version: u64 = name.parse().ok()?;
    (version.to_string() == name).then_some(version)
}

/// Unpacks an image, and makes it the one that the next machine starts from.
fn keep(dir: &Path, packed: &Path, image: &Image) -> io::Result<()> {
    let unfinished = tempfile::Builder::new().prefix(UNPACKING).tempdir_in(dir)?;
    unpack(packed, unfinished.path(), image)?;
    fs::set_permissions(unfinished.path(), Permissions::from_mode(DIR_MODE))?;
    let version = image.version.to_string();
    let kept = dir.join(&version);
    // One that is there without being named in `current`.
    remove_dir(&kept)?;
    fs::rename(unfinished.keep(), kept)?;

    let mut current = tempfile::Builder::new()
        .prefix(UNPACKING)
        .tempfile_in(dir)?;
    writeln!(current, "{version}")?;
    current
        .as_file()
        .set_permissions(Permissions::from_mode(0o644))?;
    current.as_file().sync_all()?;
    current.persist(dir.join(CURRENT))?;
    Ok(())
}

fn unpack(packed: &Path, to: &Path, image: &Image) -> io::Result<()> {
    let packed = BufReader::new(File::open(packed)?);
    let mut unpacked = StreamingDecoder::new(packed).map_err(io::Error::other)?;
    for (name, size) in FILES.into_iter().zip(image.files) {
        let mut file = File::create_new(to.join(name))?;
        copy_sparsely(&mut unpacked, &mut file, size)?;
        file.set_permissions(Permissions::from_mode(0o644))?;
        file.sync_all()?;
    }
    match unpacked.read(&mut [0])? {
        0 => Ok(()),
        _ => Err(io::Error::other("there is more in it than it says")),
    }
}

fn copy_sparsely(from: &mut impl Read, to: &mut File, size: u64) -> io::Result<()> {
    to.set_len(size)?;
    let mut piece = vec![0; PIECE];
    let mut left = size;
    while left > 0 {
        let length = usize::try_from(left).unwrap_or(PIECE).min(PIECE);
        let piece = &mut piece[..length];
        from.read_exact(piece)?;
        if piece.iter().all(|byte| *byte == 0) {
            to.seek(SeekFrom::Current(length as i64))?;
        } else {
            to.write_all(piece)?;
        }
        left -= length as u64;
    }
    Ok(())
}

/// Deletes what was not finished, and the images before the current one once no machine can be starting
/// from them any more (LNX-42).
fn tidy(dir: &Path) -> io::Result<()> {
    let found = match fs::read_dir(dir) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        found => found?,
    };
    let current = current(dir);
    let changed = fs::metadata(dir.join(CURRENT)).and_then(|found| found.modified());
    let settled = changed.is_ok_and(|at| at.elapsed().is_ok_and(|ago| ago > LEAVE_FOR));
    for entry in found {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let outdated = settled && version(&name).is_some_and(|version| Some(version) != current);
        if outdated || name.starts_with(UNPACKING) {
            match entry.file_type()?.is_dir() {
                true => remove_dir(&entry.path())?,
                false => fs::remove_file(entry.path())?,
            }
        }
    }
    Ok(())
}

fn remove_dir(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}
