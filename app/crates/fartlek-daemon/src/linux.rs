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

use fartlek_core::Invalid;
use fartlek_core::runner::{Blocked, GroupName, Mac, Machine, MachineLimits, Runner, RunnerName};
use fartlek_platform::Platform;
use rustix::fs::OFlags;

use crate::hub::Hub;
use crate::images::Images;
use crate::keeper::{self, Registered};
use crate::machine::{Plan, Waiting};
use crate::operations::Operations;
use crate::problem::Problem;
use crate::storage::Storage;

#[cfg(test)]
mod tests;

/// How often it is looked whether an image is to be fetched. The images themselves know when they last
/// were, and whether it is time again.
const LOOK_EVERY: std::time::Duration = std::time::Duration::from_secs(30);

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
    /// Held from the moment that somebody asks how much memory is left until it is given out.
    sharing: tokio::sync::Mutex<()>,
}

struct Real {
    keeper: keeper::Place,
    images: Images,
}

impl Linux {
    /// `services` is where the services start.
    pub fn new(
        platform: Platform,
        hub: Hub,
        storage: Storage,
        real: Option<(keeper::Place, Images)>,
        services: PathBuf,
    ) -> Self {
        Self(Arc::new(Inner {
            platform,
            hub,
            storage,
            real: real.map(|(keeper, images)| Real { keeper, images }),
            services,
            sharing: tokio::sync::Mutex::default(),
        }))
    }

    /// What machines start from. `None` on a pretend machine.
    pub fn images(&self) -> Option<&Images> {
        self.0.real.as_ref().map(|real| &real.images)
    }

    /// Whether this is a pretend machine.
    pub fn is_pretend(&self) -> bool {
        self.0.real.is_none()
    }

    /// Fetches newer images for as long as the daemon runs, if a GitHub App is connected (LNX-42).
    /// Without one nobody wants Linux runners here.
    pub fn keep_looking(&self, operations: &Operations) {
        let this = self.clone();
        operations.now_and_every(LOOK_EVERY, move || {
            let this = this.clone();
            async move {
                if let Some(real) = &this.0.real
                    && real.keeper.is_connected()
                {
                    real.images.look().await;
                }
            }
        });
    }

    /// Makes sure that a Linux runner can work here (LNX-7).
    pub fn check_ready(&self) -> Result<(), Problem> {
        let Some(real) = &self.0.real else {
            return Ok(());
        };
        if !real.keeper.is_connected() {
            return Err(Problem::NotReady {
                why: "no GitHub App is connected, which registers a Linux machine for each job"
                    .to_owned(),
                next: "Make one on GitHub and connect it with `sudo fartlek linux connect --app \
                       <client id> < <key file>`. The README says how."
                    .to_owned(),
            });
        }
        if real.images.current().is_some() {
            return Ok(());
        }
        Err(match real.images.trouble() {
            Some(why) => Problem::NotReady {
                why: format!("there is no image for its machines to start from, because {why}"),
                next: "The daemon tries again every 5 minutes. Run the command again after that."
                    .to_owned(),
            },
            None => Problem::NotReady {
                why: "the image that its machines start from is not here yet".to_owned(),
                next: "The daemon is fetching it, which takes a few minutes. Run the command \
                       again then."
                    .to_owned(),
            },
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

    /// Whoever gives out memory holds this from before the check until it is recorded.
    pub async fn sharing(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.0.sharing.lock().await
    }

    /// Makes sure that there is room for these machines beside those of the other Linux runners
    /// (LNX-4).
    pub fn check_share(&self, name: &RunnerName, machine: &Machine) -> Result<(), Problem> {
        let mac = self.mac()?;
        let runners = self.0.hub.runners();
        let others = runners
            .iter()
            .filter(|runner| runner.identity().linux() && runner.name() != name);
        let others = others.map(|runner| runner.settings.machine.limits(mac).memory);
        machine.check_on(mac, others.sum())?;
        Ok(())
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
        let plan = Plan {
            cpus: limits.cpus,
            memory: limits.memory,
            disk: limits.disk,
            time_limit: limits.time_limit.as_secs(),
            images: real.images.dir(),
            keeper: real.keeper.socket(),
            work: self.0.storage.root().runner(runner.name()),
            waiting: self.waiting(runner.name()),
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

    /// Deletes both of a runner that is being removed.
    pub fn remove_files(&self, name: &RunnerName) -> io::Result<()> {
        keeper::gone(fs::remove_file(self.plan(name)))?;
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

/// The runner's user wrote it, so nothing of it is believed but which of three reasons it is, and the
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
