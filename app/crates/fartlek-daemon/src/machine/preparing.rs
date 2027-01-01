//! What a machine needs before it can start: an image, room, a registration and two disks.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use fartlek_core::Secret;
use fartlek_platform::Machines;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncReadExt;
use tokio::net::UnixStream;

use super::one::Order;
use super::{Limits, Plan};

/// In the directory of the images, the name of the one to use.
pub(super) const CURRENT: &str = "current";
const KERNEL: &str = "kernel";
const INITRD: &str = "initrd";
const IMAGE: &str = "disk";

const DISK: &str = "disk";
const SETTINGS: &str = "settings";
/// In the directory for the disks: why there is no machine. It is not there while there is one.
pub const WAITING: &str = "waiting";

/// A whole number of blocks, and more than settings ever take.
const SETTINGS_SIZE: usize = 1 << 20;
/// A registration is a few thousand bytes.
const LONGEST_ANSWER: u64 = 64 * 1024;
const TO_ANSWER: Duration = Duration::from_secs(90);

/// Why there is no machine at the moment. It is tried again by itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", content = "why", rename_all = "kebab-case")]
pub enum Waiting {
    /// Completes "because …", like the others.
    RegistrationUnavailable(String),
    NoSpace(String),
    ImageMissing(String),
}

impl Waiting {
    pub fn why(&self) -> &str {
        match self {
            Self::RegistrationUnavailable(why) | Self::NoSpace(why) | Self::ImageMissing(why) => {
                why
            }
        }
    }
}

/// What the key keeper answers to whoever connects to it.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Keeper {
    /// What GitHub's runner takes as `--jitconfig`.
    Registration(String),
    /// Completes "because …".
    Refused(String),
}

/// What the guest finds on its second disk, as JSON and then zeros.
#[derive(Serialize)]
struct Settings<'a> {
    version: u32,
    registration: &'a str,
    /// The time now, in seconds since 1970. The guest has no clock of its own (LNX-44).
    time: u64,
    env: &'a BTreeMap<String, String>,
}

/// Deletes all that an earlier machine left (LNX-12).
pub(super) fn clear(work: &Path) -> io::Result<()> {
    for name in [DISK, SETTINGS] {
        match fs::remove_file(work.join(name)) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(())
}

/// Says why there is no machine, or that there is one.
pub(super) fn tell(work: &Path, waiting: Option<&Waiting>) -> io::Result<()> {
    let path = work.join(WAITING);
    let Some(waiting) = waiting else {
        return match fs::remove_file(path) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        };
    };
    // In one piece, so that nobody reads half of it.
    let new = work.join("waiting.new");
    fs::write(&new, serde_json::to_vec(waiting)?)?;
    fs::rename(new, path)
}

/// Gets everything ready. The registration comes last, because GitHub lists it from then on.
pub(super) async fn prepare(
    machines: &dyn Machines,
    plan: &Plan,
    limits: &Limits,
) -> Result<Order, Waiting> {
    let image = image(&plan.images).map_err(|error| {
        Waiting::ImageMissing(format!("there is no image for it to start from: {error}"))
    })?;
    room(plan, limits)?;
    let disk = plan.work.join(DISK);
    let cloned = machines
        .clone_disk(&image.join(IMAGE), &disk, plan.disk)
        .await;
    cloned.map_err(|error| Waiting::NoSpace(error.to_string().trim_end_matches('.').to_owned()))?;
    let registration = register(&plan.keeper).await?;
    let settings = plan.work.join(SETTINGS);
    write_settings(&settings, &registration, &plan.env)
        .map_err(|error| Waiting::NoSpace(format!("{settings:?} cannot be written: {error}")))?;
    Ok(Order {
        kernel: image.join(KERNEL),
        initrd: image.join(INITRD),
        cpus: plan.cpus,
        memory: plan.memory,
        disk,
        settings,
    })
}

fn image(images: &Path) -> io::Result<PathBuf> {
    let name = fs::read_to_string(images.join(CURRENT))?;
    let name = name.trim_end();
    let plain = |c: u8| c.is_ascii_alphanumeric() || b".-_".contains(&c);
    if name.is_empty() || name.starts_with('.') || !name.bytes().all(plain) {
        return Err(io::Error::other(format!("{name:?} is no image's name")));
    }
    let image = images.join(name);
    fs::metadata(image.join(IMAGE))?;
    Ok(image)
}

fn room(plan: &Plan, limits: &Limits) -> Result<(), Waiting> {
    let volume = rustix::fs::statvfs(&plan.work).map_err(|error| {
        Waiting::NoSpace(format!("the room on its volume is not known: {error}"))
    })?;
    let free = volume.f_bavail.saturating_mul(volume.f_frsize);
    let needed = plan.disk.saturating_add(limits.spare);
    if free >= needed {
        return Ok(());
    }
    let gigabytes = |bytes: u64| bytes >> 30;
    Err(Waiting::NoSpace(format!(
        "its volume has {} GB free, and a machine with a disk of {} GB needs {} GB",
        gigabytes(free),
        gigabytes(plan.disk),
        gigabytes(needed)
    )))
}

/// Asks the key keeper for a registration for one job.
async fn register(keeper: &Path) -> Result<Secret, Waiting> {
    let asked = tokio::time::timeout(TO_ANSWER, async {
        let keeper = UnixStream::connect(keeper).await?;
        let mut answer = Vec::new();
        keeper.take(LONGEST_ANSWER).read_to_end(&mut answer).await?;
        // The error would quote what it does not understand.
        serde_json::from_slice(&answer).map_err(|_| io::Error::other("its answer makes no sense"))
    });
    let answer = asked
        .await
        .unwrap_or_else(|_| Err(ErrorKind::TimedOut.into()));
    match answer {
        Ok(Keeper::Registration(registration)) => Secret::new(registration).ok_or_else(|| {
            Waiting::RegistrationUnavailable("the key keeper gave an empty one".to_owned())
        }),
        Ok(Keeper::Refused(why)) => Err(Waiting::RegistrationUnavailable(why)),
        Err(error) => Err(Waiting::RegistrationUnavailable(format!(
            "the key keeper, which holds the GitHub App's key, does not answer: {error}"
        ))),
    }
}

fn write_settings(
    path: &Path,
    registration: &Secret,
    env: &BTreeMap<String, String>,
) -> io::Result<()> {
    let time = SystemTime::now().duration_since(UNIX_EPOCH);
    let mut disk = serde_json::to_vec(&Settings {
        version: 1,
        registration: registration.expose(),
        time: time.map_err(io::Error::other)?.as_secs(),
        env,
    })?;
    if disk.len() >= SETTINGS_SIZE {
        return Err(io::Error::other("the variables are too large"));
    }
    disk.resize(SETTINGS_SIZE, 0);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(&disk)
}
