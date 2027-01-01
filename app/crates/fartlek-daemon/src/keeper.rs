//! The key keeper: the one process that has the GitHub App's key (LNX-30 to LNX-35, D-020).
//!
//! It runs as a hidden user of its own, as a service beside the runners'. It answers one thing on a
//! local socket: a registration for one job, for the Linux runner whose user is asking. Who that is,
//! the operating system says. What it is registered for is in a file that only root can change. So
//! nobody can say anything to it, and there is nothing to read from a connection.
//!
//! Everything of it is in one directory on the Mac's own disk:
//!
//! - `app.json`: which App it is, and the mark of the keeper's user. Root's.
//! - `key.pem`: the key. Only the keeper's user can open it.
//! - `runners/<uid>.json`: what the Linux runner with this user is registered as. Root's, and the
//!   keeper's group can read it.
//! - `socket/keeper.sock`: in a directory of the keeper's own, because it makes the socket.
//! - `keeper.log`: what it prints.

use std::collections::HashMap;
use std::fs::{self, OpenOptions, Permissions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt, chown};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use fartlek_core::runner::{GroupName, KEEPER, Label, Mark, RunnerName};
use fartlek_core::{Host, Target};
use fartlek_github::{App, AppKey, Wanted};
use fartlek_platform::ProcessIds;
use rustix::fs::OFlags;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use tokio::net::{UnixListener, UnixStream};
use tokio::time::{Instant, sleep, timeout};

use crate::log::{self, LogFormat};
use crate::machine::Keeper as Answer;
use crate::shim::NotStarted;

mod connecting;
#[cfg(test)]
mod tests;

pub use connecting::{Connection, NotConnected};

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

    fn app(&self) -> PathBuf {
        self.0.join("app.json")
    }

    /// Whether a GitHub App is connected.
    pub fn is_connected(&self) -> bool {
        self.app().exists()
    }

    fn key(&self) -> PathBuf {
        self.0.join("key.pem")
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

    /// The Linux runners that there are.
    fn allowed(&self) -> io::Result<Vec<String>> {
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
                names.push(read::<Registered>(&path)?.name);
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
}

/// Which App it is, and whose the keeper's process is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Recorded {
    /// The App's client id.
    app: String,
    /// The mark on the keeper's user.
    mark: String,
    /// The fake GitHub's socket, on a pretend machine.
    pretend_github: Option<PathBuf>,
}

impl Recorded {
    fn app(&self, key: AppKey) -> App {
        match &self.pretend_github {
            Some(socket) => App::fake(socket, self.app.clone(), key),
            None => App::new(Host::GitHubCom, self.app.clone(), key),
        }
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
        next: "Connect the GitHub App again with `sudo fartlek linux connect --app <client id>`."
            .to_owned(),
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
        read(&place.app()).map_err(|error| failed(format!("its App is not known: {error}")))?;
    let key = read_text(&place.key())
        .map_err(|error| failed(format!("the key cannot be read: {error}")))?;
    let key = AppKey::from_pem(&key).map_err(|why| failed(format!("the key is no use: {why}")))?;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .and_then(|runtime| {
            runtime.block_on(async {
                let listener = listen(&place.socket())?;
                tracing::info!("The key keeper is listening.");
                Arc::new(Serving::new(recorded.app(key), place))
                    .serve(listener)
                    .await
            })
        })
        .map_err(|error| failed(format!("its socket failed: {error}")))?;
    Ok(1)
}

/// The directory is this process's own, and the service manager runs only one.
fn listen(socket: &Path) -> io::Result<UnixListener> {
    gone(fs::remove_file(socket))?;
    let listener = UnixListener::bind(socket)?;
    // Anybody may ask. Who gets something is decided by who asks.
    fs::set_permissions(socket, Permissions::from_mode(0o666))?;
    Ok(listener)
}

struct Serving {
    app: App,
    place: Place,
    /// When each user may have the next registration.
    next: Mutex<HashMap<u32, Instant>>,
}

impl Serving {
    fn new(app: App, place: Place) -> Self {
        Self {
            app,
            place,
            next: Mutex::default(),
        }
    }

    async fn serve(self: Arc<Self>, listener: UnixListener) -> io::Result<()> {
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
            tokio::spawn(async move { this.answer(connection).await });
        }
    }

    async fn answer(&self, mut connection: UnixStream) {
        // Who was there when the connection was made, and not who has it now (LNX-32).
        let Ok(peer) = connection.peer_cred() else {
            return;
        };
        let answer = match self.register(peer.uid()).await {
            Ok(registration) => Answer::Registration(registration),
            Err(why) => Answer::Refused(why),
        };
        if let Ok(answer) = serde_json::to_vec(&answer) {
            // Whoever does not take it does without.
            let _ = timeout(TO_TAKE_IT, connection.write_all(&answer)).await;
        }
    }

    /// The error completes "because …".
    async fn register(&self, uid: u32) -> Result<String, String> {
        let path = self.place.runner(uid);
        let runner: Registered = read(&path).map_err(|error| match error.kind() {
            ErrorKind::NotFound => format!("no Linux runner has the user with the id {uid}"),
            _ => format!("what it is registered as cannot be read: {error}"),
        })?;
        self.turn(uid).await?;
        let registered = timeout(TO_REGISTER, self.ask_github(&runner)).await;
        let registered =
            registered.unwrap_or_else(|_| Err("GitHub took too long to answer".to_owned()));
        match &registered {
            Ok(_) => tracing::info!(runner = runner.name, "Registered a machine for one job."),
            Err(why) => tracing::warn!(runner = runner.name, why, "There is no registration."),
        }
        registered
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
            labels: &runner.labels,
        };
        let registration = self.app.register(&wanted).await;
        let registration =
            registration.map_err(|refused| refused.to_string().trim_end_matches('.').to_owned())?;
        Ok(registration.expose().to_owned())
    }
}
