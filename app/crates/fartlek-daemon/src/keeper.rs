//! The key keeper: the one process that has the GitHub Apps' keys (LNX-30 to LNX-35, D-020).
//!
//! It runs as a hidden user of its own, as a service beside the runners'. It does two things, each on a
//! local socket of its own, for the Linux runner whose user is asking: it gives it a registration for one
//! job, and it has GitHub forget the ones that the runner has, unless one has a job (LNX-9). Who asks,
//! the operating system says. What it is registered for is in a file that only root can change. So
//! nobody can say anything to it, and there is nothing to read from a connection.
//!
//! Everything of it is in one directory on the Mac's own disk:
//!
//! - `apps.json`: which Apps there are, one for each owner (LNX-39), and the mark of the keeper's user.
//!   Root's.
//! - `<owner>.pem`: the key of this owner's App. Only the keeper's user can open it.
//! - `runners/<uid>.json`: what the Linux runner with this user is registered as. Root's, and the
//!   keeper's group can read it.
//! - `socket/keeper.sock` and `socket/keeper.leaving`: in a directory of the keeper's own, because it makes the sockets.
//! - `keeper.log`: what it prints.

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, OpenOptions, Permissions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt, chown};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use fartlek_core::runner::{Arch, GroupName, KEEPER, Label, Mark, RunnerName};
use fartlek_core::{Host, Target};
use fartlek_github::{App, AppKey, NoRegistration, Wanted};
use fartlek_platform::ProcessIds;
use rustix::fs::OFlags;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use tokio::net::{UnixListener, UnixStream};
use tokio::time::{Instant, sleep, timeout};

use crate::log::{self, LogFormat};
use crate::machine::{self, Keeper as Answer};
use crate::shim::NotStarted;

mod connecting;
#[cfg(test)]
mod tests;

pub use connecting::{Connection, NotConnected};
pub use fartlek_github::FoundApp;

/// Tells the key keeper's process where its directory is.
pub const KEEPER_IN: &str = "FARTLEK_KEEPER";

/// At most one registration for a user in this time (LNX-33).
const PAUSE: Duration = Duration::from_secs(10);
/// Whoever would have to wait longer than this is turned away. So one user can hold only a few
/// connections.
const LONGEST_WAIT: Duration = Duration::from_secs(25);
/// Less than a machine waits for its answer.
const TO_REGISTER: Duration = Duration::from_secs(45);
const TO_TAKE_IT: Duration = Duration::from_secs(5);
/// More than any file here is long.
const MOST_READ: u64 = 64 * 1024;

/// Where everything of the key keeper is.
#[derive(Clone, Debug)]
pub struct Place(PathBuf);

impl Place {
    /// The one in this state directory.
    pub fn new(state_dir: &Path) -> Self {
        Self(state_dir.join("linux"))
    }

    pub fn dir(&self) -> &Path {
        &self.0
    }

    fn apps(&self) -> PathBuf {
        self.0.join("apps.json")
    }

    /// Whether a GitHub App is connected, for anybody.
    pub fn is_connected(&self) -> bool {
        read::<Recorded>(&self.apps()).is_ok_and(|recorded| !recorded.apps.is_empty())
    }

    /// Whether the App of this owner is connected.
    pub fn is_connected_for(&self, owner: &str) -> bool {
        read::<Recorded>(&self.apps()).is_ok_and(|recorded| recorded.apps.contains_key(&key(owner)))
    }

    /// Where the key of this owner's App is. The owner is an account's name on GitHub, which has no
    /// dot and no slash in it.
    fn key(&self, owner: &str) -> PathBuf {
        self.0.join(format!("{}.pem", key(owner)))
    }

    fn runners(&self) -> PathBuf {
        self.0.join("runners")
    }

    fn socket_dir(&self) -> PathBuf {
        self.0.join("socket")
    }

    /// Where a Linux runner gets its registrations.
    pub fn socket(&self) -> PathBuf {
        self.socket_dir().join("keeper.sock")
    }

    /// Where it gets rid of them.
    fn leaving(&self) -> PathBuf {
        machine::leaving(&self.socket())
    }

    fn log(&self) -> PathBuf {
        self.0.join("keeper.log")
    }

    fn runner(&self, uid: u32) -> PathBuf {
        self.runners().join(format!("{uid}.json"))
    }

    /// Lets the user with this id have registrations for this runner, and no others.
    pub fn allow(&self, uid: u32, runner: &Registered) -> io::Result<()> {
        write_whole(&self.runner(uid), &serde_json::to_vec(runner)?, 0o644)
    }

    /// Lets the user with this id have no more registrations.
    pub fn forget(&self, uid: u32) -> io::Result<()> {
        gone(fs::remove_file(self.runner(uid)))
    }

    /// The Linux runners that there are, of everybody or of this owner.
    fn allowed(&self, owner: Option<&str>) -> io::Result<Vec<String>> {
        let found = match fs::read_dir(self.runners()) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(vec![]),
            found => found?,
        };
        let mut names = vec![];
        for entry in found {
            let path = entry?.path();
            if path
                .extension()
                .is_some_and(|extension| extension == "json")
            {
                let runner: Registered = read(&path)?;
                // One whose target says nothing may be anybody's.
                let of = Target::parse(&runner.target).ok();
                let is_theirs = |owner: &str| {
                    of.as_ref()
                        .is_none_or(|of| of.owner().eq_ignore_ascii_case(owner))
                };
                if owner.is_none_or(is_theirs) {
                    names.push(runner.name);
                }
            }
        }
        names.sort();
        Ok(names)
    }
}

/// What a Linux runner is registered as.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Registered {
    pub name: String,
    pub target: String,
    pub group: Option<String>,
    pub mark: String,
    pub labels: Vec<String>,
    /// Whether its jobs are for x64. It is written only if they are, so that a keeper of an earlier
    /// version can go on to read all others.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub x64: bool,
}

/// GitHub does not tell capital letters apart in an account's name.
fn key(owner: &str) -> String {
    owner.to_ascii_lowercase()
}

/// A GitHub App that is connected.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Connected {
    /// The account or organisation that it belongs to, and that it registers runners for.
    pub owner: String,
    /// Its client id.
    pub app: String,
}

/// Which Apps there are, and whose the keeper's process is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Recorded {
    /// By owner, in small letters.
    apps: BTreeMap<String, Connected>,
    /// The mark on the keeper's user.
    mark: String,
    /// The fake GitHub's socket, on a pretend machine.
    pretend_github: Option<PathBuf>,
}

impl Recorded {
    /// Every App, by owner, or why it cannot be used, which completes "because …".
    fn ready(&self, place: &Place) -> HashMap<String, Result<App, String>> {
        let ready = |owner: &str, connected: &Connected| {
            let key = read_text(&place.key(owner));
            let key =
                key.map_err(|error| format!("the key of its GitHub App cannot be read: {error}"))?;
            let key = AppKey::from_pem(&key)
                .map_err(|why| format!("the key of its GitHub App is no use: {why}"))?;
            Ok(app(&connected.app, key, self.pretend_github.as_deref()))
        };
        let apps = self.apps.iter();
        apps.map(|(owner, connected)| (owner.clone(), ready(owner, connected)))
            .collect()
    }
}

fn app(id: &str, key: AppKey, pretend_github: Option<&Path>) -> App {
    match pretend_github {
        Some(socket) => App::fake(socket, id.to_owned(), key),
        None => App::new(Host::GitHubCom, id.to_owned(), key),
    }
}

pub(crate) fn gone(removed: io::Result<()>) -> io::Result<()> {
    match removed {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Puts a file in place in one piece. Only for a directory that only root can change.
pub(crate) fn write_whole(path: &Path, text: &[u8], mode: u32) -> io::Result<()> {
    let new = path.with_extension("new");
    gone(fs::remove_file(&new))?;
    let mut options = OpenOptions::new();
    let mut file = options
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&new)?;
    file.write_all(text)?;
    file.set_permissions(Permissions::from_mode(mode))?;
    file.sync_all()?;
    fs::rename(new, path)
}

fn read_text(path: &Path) -> io::Result<String> {
    let mut options = OpenOptions::new();
    let flags = OFlags::NOFOLLOW.bits().cast_signed();
    let file = options.read(true).custom_flags(flags).open(path)?;
    let mut text = String::new();
    file.take(MOST_READ).read_to_string(&mut text)?;
    Ok(text)
}

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> io::Result<T> {
    Ok(serde_json::from_str(&read_text(path)?)?)
}

/// Runs the key keeper. It returns only if it cannot go on.
pub fn run() -> Result<u8, NotStarted> {
    log::start(LogFormat::Text);
    let failed = |why: String| NotStarted {
        why,
        next: "Connect the GitHub App again with `fartlek linux connect`.".to_owned(),
    };
    if ProcessIds::current().is_root() {
        return Err(NotStarted {
            why: "it would run as root, which it never needs".to_owned(),
            next: "Do not run this yourself. `fartlek linux connect` installs it.".to_owned(),
        });
    }
    let dir = std::env::var_os(KEEPER_IN)
        .ok_or_else(|| failed("only its service can run it".to_owned()))?;
    let place = Place(dir.into());
    let recorded: Recorded =
        read(&place.apps()).map_err(|error| failed(format!("its Apps are not known: {error}")))?;
    let apps = recorded.ready(&place);
    for (owner, app) in &apps {
        if let Err(why) = app {
            tracing::error!(owner, why, "There will be no registrations.");
        }
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .and_then(|runtime| {
            runtime.block_on(async {
                let leaving = listen(&place.leaving())?;
                let listener = listen(&place.socket())?;
                tracing::info!("The key keeper is listening.");
                let serving = Arc::new(Serving::new(apps, place));
                tokio::try_join!(
                    serving.clone().serve(listener, Wish::Registration),
                    serving.serve(leaving, Wish::Leave),
                )
                .map(drop)
            })
        })
        .map_err(|error| failed(format!("its socket failed: {error}")))?;
    Ok(1)
}

/// Completes "because …".
fn said(refused: &NoRegistration) -> String {
    refused.to_string().trim_end_matches('.').to_owned()
}

/// The directory is this process's own, and the service manager runs only one.
fn listen(socket: &Path) -> io::Result<UnixListener> {
    gone(fs::remove_file(socket))?;
    let listener = UnixListener::bind(socket)?;
    // Anybody may ask. Who gets something is decided by who asks.
    fs::set_permissions(socket, Permissions::from_mode(0o666))?;
    Ok(listener)
}

/// What is asked for on a socket.
#[derive(Clone, Copy)]
enum Wish {
    Registration,
    Leave,
}

struct Serving {
    /// By owner, in small letters.
    apps: HashMap<String, Result<App, String>>,
    place: Place,
    /// When each user may ask GitHub for the next thing.
    next: Mutex<HashMap<u32, Instant>>,
}

impl Serving {
    fn new(apps: HashMap<String, Result<App, String>>, place: Place) -> Self {
        Self {
            apps,
            place,
            next: Mutex::default(),
        }
    }

    async fn serve(self: Arc<Self>, listener: UnixListener, wish: Wish) -> io::Result<()> {
        loop {
            let connection = match listener.accept().await {
                Ok((connection, _)) => connection,
                Err(error) => {
                    tracing::warn!(%error, "Could not accept a connection. Trying again.");
                    sleep(Duration::from_millis(100)).await;
                    continue;
                }
            };
            let this = self.clone();
            tokio::spawn(async move { this.answer(connection, wish).await });
        }
    }

    async fn answer(&self, mut connection: UnixStream, wish: Wish) {
        // Who was there when the connection was made, and not who has it now (LNX-32).
        let Ok(peer) = connection.peer_cred() else {
            return;
        };
        let answer = match wish {
            Wish::Registration => self.register(peer.uid()).await,
            Wish::Leave => self.leave(peer.uid()).await,
        };
        let answer = answer.unwrap_or_else(Answer::Refused);
        if let Ok(answer) = serde_json::to_vec(&answer) {
            // Whoever does not take it does without.
            let _ = timeout(TO_TAKE_IT, connection.write_all(&answer)).await;
        }
    }

    /// The error completes "because …".
    async fn register(&self, uid: u32) -> Result<Answer, String> {
        let runner = self.runner(uid)?;
        self.turn(uid).await?;
        let registered = timeout(TO_REGISTER, self.ask_github(&runner)).await;
        let registered =
            registered.unwrap_or_else(|_| Err("GitHub took too long to answer".to_owned()));
        match &registered {
            Ok(_) => tracing::info!(runner = runner.name, "Registered a machine for one job."),
            Err(why) => tracing::warn!(runner = runner.name, why, "There is no registration."),
        }
        registered.map(Answer::Registration)
    }

    /// The error completes "because …".
    async fn leave(&self, uid: u32) -> Result<Answer, String> {
        let runner = self.runner(uid)?;
        self.turn(uid).await?;
        let target = Target::parse(&runner.target).map_err(|invalid| invalid.why)?;
        let mark = Mark::parse(&runner.mark).ok_or("its mark is damaged")?;
        let left = timeout(TO_REGISTER, self.app(&target)?.leave(&target, &mark)).await;
        let left = left.map_err(|_| "GitHub took too long to answer".to_owned())?;
        match left {
            Ok(true) => {
                tracing::info!(runner = runner.name, "GitHub let a waiting machine go.");
                Ok(Answer::Left)
            }
            Ok(false) => Ok(Answer::Works),
            Err(refused) => {
                let why = said(&refused);
                tracing::warn!(runner = runner.name, why, "A waiting machine could not go.");
                Err(why)
            }
        }
    }

    fn runner(&self, uid: u32) -> Result<Registered, String> {
        read(&self.place.runner(uid)).map_err(|error| match error.kind() {
            ErrorKind::NotFound => format!("no Linux runner has the user with the id {uid}"),
            _ => format!("what it is registered as cannot be read: {error}"),
        })
    }

    /// The one of this target's owner, and nobody else's (LNX-39).
    fn app(&self, target: &Target) -> Result<&App, String> {
        let owner = target.owner();
        let app = self.apps.get(&key(owner));
        let app = app.ok_or_else(|| format!("no GitHub App of {owner} is connected"))?;
        app.as_ref().map_err(String::clone)
    }

    /// Waits until this user may have another one (LNX-33).
    async fn turn(&self, uid: u32) -> Result<(), String> {
        let wait = {
            let mut next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
            let now = Instant::now();
            next.retain(|_, next| *next > now);
            let turn = next.get(&uid).copied().unwrap_or(now);
            let wait = turn.duration_since(now);
            if wait > LONGEST_WAIT {
                return Err("its user asks for them too often".to_owned());
            }
            next.insert(uid, turn + PAUSE);
            wait
        };
        sleep(wait).await;
        Ok(())
    }

    async fn ask_github(&self, runner: &Registered) -> Result<String, String> {
        let invalid = |invalid: fartlek_core::Invalid| invalid.why;
        let name = RunnerName::parse(&runner.name).map_err(invalid)?;
        let target = Target::parse(&runner.target).map_err(invalid)?;
        let group = runner.group.as_deref().map(GroupName::parse).transpose();
        let group = group.map_err(invalid)?;
        let mark = Mark::parse(&runner.mark).ok_or("its mark is damaged")?;
        for label in &runner.labels {
            Label::parse(label).map_err(invalid)?;
        }
        let random = getrandom::u32()
            .map_err(|error| format!("the system gave no random number: {error}"))?;
        // GitHub wants each to have a name of its own (LNX-16).
        let name = format!("{name}-{random:08x}");
        let wanted = Wanted {
            target: &target,
            group: group.as_ref().map_or("", GroupName::as_str),
            name: &name,
            mark: &mark,
            arch: match runner.x64 {
                true => Arch::X64,
                false => Arch::Arm64,
            },
            labels: &runner.labels,
        };
        let registration = self.app(&target)?.register(&wanted).await;
        let registration = registration.map_err(|refused| said(&refused))?;
        Ok(registration.expose().to_owned())
    }
}
