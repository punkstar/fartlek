//! What Linux runners need of this machine: a share of it, the key keeper, and an image
//! (LNX-3, LNX-4, LNX-7).
//!
//! On a pretend machine a Linux runner is the pretend runner that every other one is, without the key
//! keeper and without images (D-011). What becomes of its record is the same.

use std::fs::{self, OpenOptions};
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fartlek_core::runner::{
    Arch, Blocked, GroupName, Mac, Machine, MachineLimits, Runner, RunnerName,
};
use fartlek_core::{Invalid, Target};
use fartlek_github::Releases;
use fartlek_platform::Platform;
use rustix::fs::OFlags;

use crate::hub::Hub;
use crate::images::Images;
use crate::keeper::{self, Registered};
use crate::machine::{Plan, Waiting, no_room};
use crate::operations::Operations;
use crate::problem::Problem;
use crate::storage::Storage;

#[cfg(test)]
mod tests;

/// How often it is looked whether an image is to be fetched. The images themselves know when they last
/// were, and whether it is time again.
const LOOK_EVERY: std::time::Duration = std::time::Duration::from_secs(30);
/// How often the memory is shared out. It costs next to nothing: what the runners do is known already.
const SHARE_EVERY: std::time::Duration = std::time::Duration::from_secs(1);

/// Far more than a machine has to say, and little enough to read at every look.
const MOST_SAID: u64 = 4096;
/// The most that is repeated of it, in characters.
const LONGEST_WHY: usize = 300;

/// Clones are the same one.
#[derive(Clone)]
pub struct Linux(Arc<Inner>);

struct Inner {
    platform: Platform,
    hub: Hub,
    storage: Storage,
    /// `None` on a pretend machine.
    real: Option<Real>,
    services: PathBuf,
}

struct Real {
    keeper: keeper::Place,
    images: Images,
    /// Those for x64.
    images_x64: Images,
}

impl Real {
    fn images(&self, arch: Arch) -> &Images {
        match arch {
            Arch::Arm64 => &self.images,
            Arch::X64 => &self.images_x64,
        }
    }
}

impl Linux {
    /// `services` is where the services start.
    pub fn new(
        platform: Platform,
        hub: Hub,
        storage: Storage,
        real: Option<(keeper::Place, Releases)>,
        services: PathBuf,
    ) -> Self {
        let real = real.map(|(keeper, releases)| {
            let releases = Arc::new(releases);
            let images = |arch| Images::new(arch, releases.clone(), storage.clone());
            Real {
                keeper,
                images: images(Arch::Arm64),
                images_x64: images(Arch::X64),
            }
        });
        Self(Arc::new(Inner {
            platform,
            hub,
            storage,
            real,
            services,
        }))
    }

    /// What machines start from. `None` on a pretend machine.
    pub fn images(&self, arch: Arch) -> Option<&Images> {
        self.0.real.as_ref().map(|real| real.images(arch))
    }

    /// Whether this is a pretend machine.
    pub fn is_pretend(&self) -> bool {
        self.0.real.is_none()
    }

    /// Fetches newer images for as long as the daemon runs, if a GitHub App is connected (LNX-42).
    /// Without one nobody wants Linux runners here. The image for x64 is got only for a runner that needs
    /// it (LNX-65).
    pub fn keep_looking(&self, operations: &Operations) {
        let this = self.clone();
        operations.now_and_every(LOOK_EVERY, move || {
            let this = this.clone();
            async move {
                let Some(real) = &this.0.real else { return };
                if !real.keeper.is_connected() {
                    return;
                }
                let x64 = async {
                    if this.needs_x64() {
                        real.images_x64.look().await;
                    }
                };
                tokio::join!(real.images.look(), x64);
            }
        });
    }

    fn needs_x64(&self) -> bool {
        let runners = self.0.hub.runners();
        let mut archs = runners.iter().map(|runner| runner.identity().arch());
        archs.any(|arch| arch == Some(Arch::X64))
    }

    /// Lets machines wait for a job only while there is memory for one, for as long as the daemon runs
    /// (LNX-8).
    pub fn keep_sharing(&self, operations: &Operations) {
        let this = self.clone();
        operations.now_and_every(SHARE_EVERY, move || {
            let this = this.clone();
            async move { this.share() }
        });
    }

    fn share(&self) {
        if self.is_pretend() {
            return;
        }
        let Ok(mac) = self.mac() else { return };
        let runners = self.0.hub.runners();
        let linux = || runners.iter().filter(|runner| runner.identity().linux());
        let memory = |runner: &Runner| runner.settings.machine.limits(mac).memory;
        let working = linux().filter(|runner| runner.state().is_busy());
        let working = working.map(|runner| memory(runner)).sum();
        for runner in linux() {
            // What runs a job keeps it, and one that is stopped has nothing to wait for.
            let waits = runner.is_live() && !runner.state().is_busy();
            let full = waits && !mac.has_room(working, memory(runner));
            let file = no_room(&self.plan(runner.name()));
            let told = match full {
                _ if full == file.exists() => continue,
                true => fs::write(&file, ""),
                false => keeper::gone(fs::remove_file(&file)),
            };
            if let Err(error) = told {
                tracing::error!(runner = %runner.name(), "{file:?} could not be changed: {error}");
            }
        }
    }

    /// Makes sure that a Linux runner for this target can be registered (LNX-7). Its image may come later.
    pub fn check_ready(&self, target: &Target) -> Result<(), Problem> {
        let owner = target.owner();
        match &self.0.real {
            Some(real) if !real.keeper.is_connected_for(owner) => Err(Problem::NotReady {
                why: format!(
                    "no GitHub App of {owner} is connected, which registers a Linux machine for each job"
                ),
                next: format!(
                    "Connect one with `fartlek linux connect {target}`, then run this again."
                ),
            }),
            _ => Ok(()),
        }
    }

    /// Whether programs for Intel can run in a machine. It can change while the daemon runs.
    pub fn has_translator(&self) -> fartlek_platform::Result<bool> {
        self.0.platform.machines.has_translator()
    }

    /// Makes sure that macOS has what a runner for this needs (LNX-64).
    pub fn check_translator(&self, arch: Option<Arch>) -> Result<(), Problem> {
        if arch != Some(Arch::X64) || self.has_translator()? {
            return Ok(());
        }
        Err(Problem::NotReady {
            why: "this Mac has no translator for programs that are for Intel, which a runner for x64 needs"
                .to_owned(),
            next: "Run `softwareupdate --install-rosetta`, or update to macOS 27 or later, which always \
                   has it. Then run this again."
                .to_owned(),
        })
    }

    fn mac(&self) -> fartlek_platform::Result<Mac> {
        let hardware = &self.0.platform.hardware;
        Ok(Mac {
            cores: hardware.cores()?,
            memory: hardware.memory()?,
        })
    }

    /// What a runner's next machine gets. `None` if it is no Linux runner, or if nobody can say.
    pub fn limits(&self, runner: &Runner) -> Option<MachineLimits> {
        let linux = runner.identity().linux();
        let mac = linux.then(|| self.mac().ok())??;
        Some(runner.settings.machine.limits(mac))
    }

    /// Makes sure that a machine like this can run here (LNX-4).
    pub fn check_share(&self, machine: &Machine) -> Result<(), Problem> {
        Ok(machine.check_on(self.mac()?)?)
    }

    /// Lets a runner's user have registrations for it (LNX-32).
    pub fn allow(&self, runner: &Runner, uid: u32) -> io::Result<()> {
        let Some(real) = &self.0.real else {
            return Ok(());
        };
        let identity = runner.identity();
        let labels = runner.settings.labels.iter();
        let registered = Registered {
            name: identity.name().to_string(),
            target: identity.target().to_string(),
            group: identity.group().map(GroupName::to_string),
            mark: runner.mark().to_string(),
            labels: labels.map(ToString::to_string).collect(),
            x64: identity.arch() == Some(Arch::X64),
        };
        real.keeper.allow(uid, &registered)
    }

    /// Lets a user have no more registrations.
    pub fn forget(&self, uid: u32) -> io::Result<()> {
        match &self.0.real {
            Some(real) => real.keeper.forget(uid),
            None => Ok(()),
        }
    }

    /// Writes down what a runner's machines get, and returns where. `None` on a pretend machine.
    pub fn write_plan(&self, runner: &Runner) -> Result<Option<PathBuf>, String> {
        let Some(real) = &self.0.real else {
            return Ok(None);
        };
        let limits = self.limits(runner);
        let limits = limits
            .ok_or("the memory and the number of processors of this Mac could not be read")?;
        let arch = runner.identity().arch().unwrap_or_default();
        let plan = Plan {
            cpus: limits.cpus,
            memory: limits.memory,
            disk: limits.disk,
            time_limit: limits.time_limit.as_secs(),
            images: real.images(arch).dir(),
            keeper: real.keeper.socket(),
            work: self.0.storage.root().runner(runner.name()),
            waiting: self.waiting(runner.name()),
            x64: arch == Arch::X64,
        };
        let path = self.plan(runner.name());
        let text = serde_json::to_vec(&plan).map_err(|error| error.to_string())?;
        let written = keeper::write_whole(&path, &text, 0o644);
        written.map_err(|error| format!("{path:?} could not be written: {error}"))?;
        Ok(Some(path))
    }

    fn plan(&self, name: &RunnerName) -> PathBuf {
        // A name has no slash, and nothing else here ends like this.
        self.0.services.join(format!("{name}.machine"))
    }

    /// The file in which a runner's service says why it has no machine.
    pub fn waiting(&self, name: &RunnerName) -> PathBuf {
        self.0.services.join(format!("{name}.waiting"))
    }

    /// Deletes what is there of a runner that is being removed.
    pub fn remove_files(&self, name: &RunnerName) -> io::Result<()> {
        keeper::gone(fs::remove_file(self.plan(name)))?;
        keeper::gone(fs::remove_file(no_room(&self.plan(name))))?;
        keeper::gone(fs::remove_file(self.waiting(name)))
    }

    /// Why a runner has no machine, if it says that it has none. `None` if nobody can tell at the
    /// moment, as while it is writing that down.
    pub fn waits(&self, runner: &Runner) -> Option<Option<(Blocked, String)>> {
        if self.is_pretend() || !runner.identity().linux() {
            return None;
        }
        read_waiting(&self.waiting(runner.name())).ok()
    }
}

/// The runner's user wrote it, so nothing of it is believed but which of the reasons it is, and the
/// rest is only shown.
fn read_waiting(path: &Path) -> io::Result<Option<(Blocked, String)>> {
    let flags = (OFlags::NOFOLLOW | OFlags::NONBLOCK).bits().cast_signed();
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(flags)
        .open(path)?;
    let mut text = vec![];
    file.take(MOST_SAID).read_to_end(&mut text)?;
    if text.is_empty() {
        return Ok(None);
    }
    let waiting: Waiting = serde_json::from_slice(&text)?;
    let by = match &waiting {
        Waiting::RegistrationUnavailable(_) => Blocked::RegistrationUnavailable,
        Waiting::NoSpace(_) => Blocked::NoSpace,
        Waiting::ImageMissing(_) => Blocked::ImageMissing,
        Waiting::NoMemory(_) => Blocked::NoMemory,
        Waiting::NoTranslator(_) => Blocked::NoTranslator,
    };
    let why = waiting.why().chars().filter(|c| !c.is_control());
    Ok(Some((by, why.take(LONGEST_WHY).collect())))
}

/// What to say when something for Linux runners alone is asked of another.
pub fn not_linux(name: &RunnerName) -> Problem {
    Invalid {
        field: "machine",
        why: format!("`{name}` is no Linux runner, so it has no machines"),
        next: "Only a runner that was added with `--linux` has limits. Its kind never changes."
            .to_owned(),
    }
    .into()
}
