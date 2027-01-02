//! What a machine needs before it can start: an image, room, a registration and two disks.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::{FileExt, OpenOptionsExt};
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
    NoMemory(String),
    NoTranslator(String),
}

impl Waiting {
    pub fn why(&self) -> &str {
        match self {
            Self::RegistrationUnavailable(why)
            | Self::NoSpace(why)
            | Self::ImageMissing(why)
            | Self::NoMemory(why)
            | Self::NoTranslator(why) => why,
        }
    }
}

/// Completes "because …".
pub(super) const NO_MEMORY: &str =
    "the jobs of other Linux runners use the memory that there is for them";

/// Completes "because …".
const NO_TRANSLATOR: &str = "this Mac has no translator for programs that are for Intel";

/// What the key keeper answers to whoever connects to it.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Keeper {
    /// What GitHub's runner takes as `--jitconfig`.
    Registration(String),
    /// Completes "because …".
    Refused(String),
    /// GitHub has no registration of this runner any more.
    Left,
    /// GitHub keeps it, because it has a job.
    Works,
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

/// Says why there is no machine, or that there is one. The file is there, and only root could put another
/// in its place. Whoever reads half of it finds that it makes no sense, and looks again.
pub(super) fn tell(file: &Path, waiting: Option<&Waiting>) -> io::Result<()> {
    let text = match waiting {
        Some(waiting) => serde_json::to_vec(waiting)?,
        None => vec![],
    };
    let file = OpenOptions::new().write(true).open(file)?;
    file.write_all_at(&text, 0)?;
    file.set_len(text.len() as u64)
}

/// Gets everything ready. The registration comes last, because GitHub lists it from then on.
pub(super) async fn prepare(
    machines: &dyn Machines,
    plan: &Plan,
    env: &BTreeMap<String, String>,
    limits: &Limits,
) -> Result<Order, Waiting> {
    if plan.x64 {
        let translator = machines.has_translator();
        let why = match translator {
            Ok(true) => None,
            Ok(false) => Some(NO_TRANSLATOR.to_owned()),
            Err(error) => Some(error.to_string().trim_end_matches('.').to_owned()),
        };
        why.map_or(Ok(()), |why| Err(Waiting::NoTranslator(why)))?;
    }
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
    write_settings(&settings, &registration, env)
        .map_err(|error| Waiting::NoSpace(format!("{settings:?} cannot be written: {error}")))?;
    Ok(Order {
        translator: plan.x64,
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
    let nonsense = || Waiting::RegistrationUnavailable("the key keeper gave none".to_owned());
    match ask(keeper).await {
        Ok(Keeper::Registration(registration)) => Secret::new(registration).ok_or_else(nonsense),
        Ok(Keeper::Refused(why)) => Err(Waiting::RegistrationUnavailable(why)),
        Ok(Keeper::Left | Keeper::Works) => Err(nonsense()),
        Err(error) => Err(Waiting::RegistrationUnavailable(format!(
            "the key keeper, which holds the GitHub App's key, does not answer: {error}"
        ))),
    }
}

/// Has GitHub forget the machine that is waiting, unless it has a job (LNX-9). Returns whether it did.
pub(super) async fn leave(keeper: &Path) -> bool {
    matches!(ask(&leaving(keeper)).await, Ok(Keeper::Left))
}

/// Beside the socket for registrations, the one for getting rid of them.
pub fn leaving(keeper: &Path) -> PathBuf {
    keeper.with_extension("leaving")
}

async fn ask(socket: &Path) -> io::Result<Keeper> {
    let asked = tokio::time::timeout(TO_ANSWER, async {
        let keeper = UnixStream::connect(socket).await?;
        let mut answer = Vec::new();
        keeper.take(LONGEST_ANSWER).read_to_end(&mut answer).await?;
        // The error would quote what it does not understand.
        serde_json::from_slice(&answer).map_err(|_| io::Error::other("its answer makes no sense"))
    });
    asked
        .await
        .unwrap_or_else(|_| Err(ErrorKind::TimedOut.into()))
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
