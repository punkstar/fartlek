//! Installing the key keeper, and removing it (LNX-30). `fartlek linux connect` does this as root,
//! with or without a daemon.
//!
//! Each step looks at what is there and does what is missing, so that doing it again finishes what was
//! interrupted. The mark of the keeper's user is written down before the user is made (ACC-25).

use fartlek_core::runner::Mark;
use fartlek_platform::{Environment, ManagedUser, Platform, ServiceName, ServiceSpec, User};
use tokio::io::AsyncReadExt;

use super::*;
use crate::files::own_directory;
use crate::runners::new_mark;

/// Not `_fartlek-`, with which the users of accounts begin. So no account has this one.
const USER: &str = "_fartlek_keeper";

/// How long it gets until it answers.
const TO_START: Duration = Duration::from_secs(30);

/// Why it was not done.
#[derive(Debug, PartialEq, Eq)]
pub enum NotConnected {
    /// There still are Linux runners, with these names.
    InUse(Vec<String>),
    /// Completes "because …".
    Failed(String),
}

impl<E: std::error::Error> From<E> for NotConnected {
    fn from(error: E) -> Self {
        Self::Failed(error.to_string().trim_end_matches('.').to_owned())
    }
}

fn failed(what: &str, error: impl std::fmt::Display) -> NotConnected {
    let error = error.to_string();
    NotConnected::Failed(format!("{what} failed: {}", error.trim_end_matches('.')))
}

/// Installs the key keeper, and removes it.
pub struct Connection {
    platform: Platform,
    place: Place,
}

impl Connection {
    pub fn new(platform: Platform) -> fartlek_platform::Result<Self> {
        let place = Place::new(&platform.layout.paths()?.state_dir);
        Ok(Self { platform, place })
    }

    /// The client id of the App that is connected, if one is.
    pub fn app(&self) -> Result<Option<String>, NotConnected> {
        Ok(self.recorded()?.map(|recorded| recorded.app))
    }

    /// The Linux runners that need the key keeper.
    pub fn used_by(&self) -> Result<Vec<String>, NotConnected> {
        let used = self.place.allowed();
        used.map_err(|error| failed("looking for Linux runners", error))
    }

    fn recorded(&self) -> Result<Option<Recorded>, NotConnected> {
        match read(&self.place.app()) {
            Ok(recorded) => Ok(Some(recorded)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(failed("reading which App is connected", error)),
        }
    }

    /// Makes sure that GitHub takes this key for this App, and says the App's name. `pretend_github` is
    /// the fake GitHub's socket.
    pub async fn check(
        app: &str,
        pem: &str,
        pretend_github: Option<&Path>,
    ) -> Result<String, NotConnected> {
        let key = AppKey::from_pem(pem).map_err(|why| NotConnected::Failed(why.to_owned()))?;
        let recorded = Recorded {
            app: app.to_owned(),
            mark: String::new(),
            pretend_github: pretend_github.map(Path::to_owned),
        };
        Ok(recorded.app(key).check().await?)
    }

    /// Has a key keeper that uses this key, in place of one that is there. `program` is what its
    /// service runs. The key has been [checked](Self::check).
    pub async fn connect(
        &self,
        app: &str,
        pem: &str,
        program: &Path,
        pretend_github: Option<PathBuf>,
    ) -> Result<(), NotConnected> {
        let mark = match self.recorded()? {
            Some(recorded) => recorded.mark,
            None => new_mark()
                .map_err(|_| NotConnected::Failed("the system gives no random numbers".to_owned()))?
                .to_string(),
        };
        let recorded = Recorded {
            app: app.to_owned(),
            mark,
            pretend_github,
        };
        let Self { platform, place } = self;
        let service = service()?;
        self.remove_service(&service).await?;
        own_directory(place.dir(), 0o755).map_err(|error| failed("making its directory", error))?;
        write_whole(&place.app(), &serde_json::to_vec(&recorded)?, 0o644)?;
        let user = self.user(&recorded).await?;
        self.runners_directory(&user)?;
        let socket_dir = place.socket_dir();
        platform.directories.give(&socket_dir, &user).await?;
        // Its parent is root's, so this is no link.
        fs::set_permissions(&socket_dir, Permissions::from_mode(0o755))?;
        for file in [place.key(), place.log()] {
            gone(fs::remove_file(&file))?;
            platform.directories.give_file(&file, &user.name).await?;
        }
        let flags = OFlags::NOFOLLOW.bits().cast_signed();
        let mut options = OpenOptions::new();
        let mut file = options.write(true).custom_flags(flags).open(place.key())?;
        file.write_all(pem.as_bytes())?;
        file.sync_all()?;

        let mut env = Environment::default();
        env.set(KEEPER_IN, place.dir().to_string_lossy());
        let spec = ServiceSpec {
            name: service.clone(),
            user: user.name,
            session: None,
            program: program.to_owned(),
            args: vec!["key-keeper".into()],
            env,
            working_dir: place.dir().to_owned(),
            output: place.log(),
        };
        platform.supervisor.create(spec).await?;
        platform.supervisor.start(&service).await?;
        // A command on a pretend machine starts no process that outlives it, and nothing there needs
        // this one: a pretend Linux runner gets its jobs as every pretend runner does.
        if recorded.pretend_github.is_none() {
            self.answers().await?;
        }
        Ok(())
    }

    /// Removes the key keeper, its user and the key. Returns whether there was anything.
    pub async fn disconnect(&self) -> Result<bool, NotConnected> {
        let Self { platform, place } = self;
        let used = self.used_by()?;
        if !used.is_empty() {
            return Err(NotConnected::InUse(used));
        }
        self.remove_service(&service()?).await?;
        let Some(recorded) = self.recorded()? else {
            // Only one that was never finished has a directory now.
            return Ok(directory_gone(fs::remove_dir(place.dir()))?);
        };
        gone(fs::remove_file(place.key()))?;
        let mark = mark(&recorded)?;
        if !platform.managed_users.delete(USER, &mark).await? {
            return Err(NotConnected::Failed(format!(
                "there is a user `{USER}` that Fartlek did not make"
            )));
        }
        // Nobody can put anything there any more, now that the user is gone.
        gone(fs::remove_file(place.socket()))?;
        directory_gone(fs::remove_dir(place.socket_dir()))?;
        directory_gone(fs::remove_dir(place.runners()))?;
        gone(fs::remove_file(place.log()))?;
        // Last, because it has the mark.
        gone(fs::remove_file(place.app()))?;
        directory_gone(fs::remove_dir(place.dir()))?;
        Ok(true)
    }

    async fn remove_service(&self, service: &ServiceName) -> Result<(), NotConnected> {
        let supervisor = &self.platform.supervisor;
        if supervisor.inspect(service).await?.is_some() {
            supervisor.remove(service).await?;
        }
        Ok(())
    }

    async fn user(&self, recorded: &Recorded) -> Result<User, NotConnected> {
        let user = ManagedUser {
            name: USER.to_owned(),
            mark: mark(recorded)?,
            // It has none, and this is a directory in which it can write nothing.
            home: self.place.dir().to_owned(),
            uid: None,
        };
        Ok(self.platform.managed_users.ensure(&user).await?)
    }

    /// Only root can write there, and only the key keeper can look: it says which private
    /// repositories there are.
    fn runners_directory(&self, user: &User) -> Result<(), NotConnected> {
        let path = self.place.runners();
        own_directory(&path, 0o750).map_err(|error| failed("making its directory", error))?;
        if ProcessIds::current().is_root() {
            chown(&path, None, Some(user.gid))?;
        }
        Ok(())
    }

    /// Waits until it answers. Root has no Linux runner, so the answer is a refusal.
    async fn answers(&self) -> Result<(), NotConnected> {
        let socket = self.place.socket();
        let given_up = Instant::now() + TO_START;
        loop {
            let asked = timeout(Duration::from_secs(5), ask(&socket)).await;
            if let Ok(Ok(true)) = asked {
                return Ok(());
            }
            if Instant::now() > given_up {
                let log = self.place.log();
                return Err(NotConnected::Failed(format!(
                    "the key keeper was started and does not answer. Its log, {}, may say why",
                    log.display()
                )));
            }
            sleep(Duration::from_millis(100)).await;
        }
    }
}

async fn ask(socket: &Path) -> io::Result<bool> {
    let mut answer = String::new();
    let connection = UnixStream::connect(socket).await?;
    let mut connection = connection.take(MOST_READ);
    connection.read_to_string(&mut answer).await?;
    Ok(!answer.is_empty())
}

fn service() -> Result<ServiceName, NotConnected> {
    Ok(KEEPER.parse()?)
}

fn mark(recorded: &Recorded) -> Result<Mark, NotConnected> {
    let mark = Mark::parse(&recorded.mark);
    mark.ok_or_else(|| NotConnected::Failed("the mark of its user is damaged".to_owned()))
}

fn directory_gone(removed: io::Result<()>) -> io::Result<bool> {
    match removed {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}
