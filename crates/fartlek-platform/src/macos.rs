//! The macOS platform. What is not implemented yet says so. It is built in the order that
//! `specs/plan.md` gives for the macOS track.

use std::io;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use fartlek_core::Secret;
use fartlek_core::finding::desktops::SignIn;
use fartlek_core::package::MachineKind;
use fartlek_core::runner::Mark;
use fartlek_core::storage::{Access, Volume};

use crate::error::require_absolute;
use crate::{
    Accounts, Command, DaemonService, DaemonServiceStatus, Directories, Error, Exec, Group,
    Hardware, Keychain, Layout, ManagedUser, ManagedUsers, MountChanges, Output, Paths, Place,
    ProcessIds, Result, ServiceName, ServiceSpec, ServiceStatus, Sessions, Supervisor, User,
    Volumes, hardware,
};

mod accounts;
mod daemon;
mod directories;
mod exec;
mod launchctl;
mod mounts;
mod services;
mod sessions;
mod volumes;

pub struct MacOs;

fn not_implemented<T>(what: &'static str) -> Result<T> {
    Err(Error::NotImplemented {
        platform: "macOS",
        what,
    })
}

/// A volume can keep whoever asks waiting for as long as it likes, when it is failing.
async fn ask_of_volume<T: Send + 'static>(
    path: &Path,
    question: fn(&Path) -> io::Result<T>,
) -> Result<T> {
    require_absolute(path)?;
    let asked = path.to_owned();
    let answer = tokio::task::spawn_blocking(move || question(&asked)).await;
    let answer = answer.unwrap_or_else(|gone| Err(io::Error::other(gone)));
    answer.map_err(cannot_look_at(path))
}

fn cannot_look_at(path: &Path) -> impl FnOnce(io::Error) -> Error {
    let what = format!("look at the volume that {path:?} is on");
    move |error| Error::Failed {
        what,
        why: error.to_string(),
    }
}

fn existing(volume: Option<Volume>, path: &Path) -> Result<Volume> {
    volume.ok_or_else(|| cannot_look_at(path)(io::Error::other("there is nothing")))
}

impl Layout for MacOs {
    fn paths(&self) -> Result<Paths> {
        Ok(Paths {
            state_dir: "/var/db/fartlek".into(),
            socket: "/var/run/fartlek/daemon.sock".into(),
            daemon_log: Some("/var/log/fartlek/daemon.log".into()),
            // Only root can change it and every directory above it, on every Mac.
            daemon_program: "/Library/Application Support/Fartlek/fartlek".into(),
        })
    }
}

impl Hardware for MacOs {
    fn kind(&self) -> Result<MachineKind> {
        hardware::native()
    }

    fn cores(&self) -> Result<u32> {
        hardware::native_cores()
    }
}

impl Keychain for MacOs {
    fn place(&self) -> Result<Place> {
        not_implemented("use the keychain")
    }

    fn load(&self) -> Result<Option<Secret>> {
        not_implemented("use the keychain")
    }

    fn save(&self, _token: &Secret) -> Result<()> {
        not_implemented("use the keychain")
    }

    fn delete(&self) -> Result<bool> {
        not_implemented("use the keychain")
    }
}

#[async_trait]
impl Sessions for MacOs {
    async fn is_signed_in(&self, uid: u32) -> Result<bool> {
        let there = launchctl::Domain::Session(uid).is_there().await;
        there.map_err(|error| Error::Failed {
            what: "find out who is signed in".to_owned(),
            why: error.to_string(),
        })
    }

    async fn asks_before_ui_tests(&self) -> Result<Option<bool>> {
        let asks = sessions::asks_before_ui_tests().await;
        asks.map_err(|error| Error::Failed {
            what: "find out whether UI tests need a password".to_owned(),
            why: error.to_string(),
        })
    }

    async fn after_a_restart(&self) -> Result<SignIn> {
        let sign_in = sessions::after_a_restart().await;
        sign_in.map_err(|error| Error::Failed {
            what: "find out who signs in after a restart".to_owned(),
            why: error.to_string(),
        })
    }
}

#[async_trait]
impl Accounts for MacOs {
    async fn user(&self, name: &str) -> Result<Option<User>> {
        let name = name.to_owned();
        accounts::ask(move || accounts::user(&name)).await
    }

    async fn user_by_id(&self, uid: u32) -> Result<Option<User>> {
        accounts::ask(move || accounts::user_by_id(uid)).await
    }

    async fn administrators(&self) -> Result<Vec<User>> {
        accounts::ask(accounts::administrators).await
    }

    async fn control_group(&self) -> Result<Group> {
        accounts::ask(accounts::control_group).await
    }
}

#[async_trait]
impl ManagedUsers for MacOs {
    async fn ensure(&self, _user: &ManagedUser) -> Result<User> {
        not_implemented("create users")
    }

    async fn find(&self, _name: &str, _mark: &Mark) -> Result<Option<User>> {
        not_implemented("look up users")
    }

    async fn list(&self) -> Result<Vec<String>> {
        not_implemented("list the users it made")
    }

    async fn delete(&self, _name: &str, _mark: &Mark) -> Result<bool> {
        not_implemented("delete users")
    }
}

#[async_trait]
impl Directories for MacOs {
    async fn give(&self, path: &Path, user: &User) -> Result<()> {
        require_absolute(path)?;
        if user.is_root() {
            return Err(Error::RunsAsRoot(user.name.clone()));
        }
        directories::give(path, user).map_err(|error| Error::Failed {
            what: format!("give {path:?} to {:?}", user.name),
            why: error.to_string(),
        })
    }

    async fn give_file(&self, path: &Path, user: &str) -> Result<()> {
        require_absolute(path)?;
        let Some(user) = self.user(user).await? else {
            return Err(Error::NoSuchUser(user.to_owned()));
        };
        if user.is_root() {
            return Err(Error::RunsAsRoot(user.name));
        }
        directories::give_file(path, &user).map_err(|error| Error::Failed {
            what: format!("give {path:?} to {:?}", user.name),
            why: error.to_string(),
        })
    }

    async fn remove_empty(&self, path: &Path) -> Result<bool> {
        require_absolute(path)?;
        directories::remove_empty(path).map_err(|error| Error::Failed {
            what: format!("remove {path:?}"),
            why: error.to_string(),
        })
    }
}

#[async_trait]
impl Exec for MacOs {
    async fn run(&self, command: Command) -> Result<Output> {
        exec::run(command).await
    }
}

#[async_trait]
impl Supervisor for MacOs {
    async fn create(&self, service: ServiceSpec) -> Result<()> {
        service.check()?;
        match self.user(&service.user).await? {
            None => return Err(Error::NoSuchUser(service.user)),
            Some(user) if user.is_root() => return Err(Error::RunsAsRoot(service.user)),
            // In a session everything runs as whoever is signed in there.
            Some(user) if service.session.is_some_and(|uid| uid != user.uid) => {
                return Err(Error::Failed {
                    what: format!("create the service of {}", service.name),
                    why: format!("the session is not that of {}", service.user),
                });
            }
            Some(_) => {}
        }
        services::create(service).await
    }

    async fn start(&self, name: &ServiceName) -> Result<()> {
        services::start(name).await
    }

    async fn stop(&self, name: &ServiceName) -> Result<()> {
        services::stop(name).await
    }

    async fn remove(&self, name: &ServiceName) -> Result<()> {
        services::remove(name).await
    }

    async fn inspect(&self, name: &ServiceName) -> Result<Option<ServiceStatus>> {
        services::inspect(name).await
    }

    async fn list(&self) -> Result<Vec<ServiceName>> {
        services::list()
    }
}

#[async_trait]
impl Volumes for MacOs {
    async fn holding(&self, path: &Path) -> Result<Option<Volume>> {
        ask_of_volume(path, volumes::holding).await
    }

    async fn free_space(&self, path: &Path) -> Result<u64> {
        ask_of_volume(path, volumes::free_space).await
    }

    async fn mounts_by_itself(&self, path: &Path) -> Result<bool> {
        let volume = existing(self.holding(path).await?, path)?;
        // The Mac's own disk, which it cannot start without.
        let own = self.holding(Path::new("/System/Volumes/Data")).await?;
        if own.is_some_and(|own| own.id == volume.id) {
            return Ok(true);
        }
        let answer = volumes::mounts_by_itself(&volume.mounted_at).await;
        answer.map_err(cannot_look_at(path))
    }

    async fn needs_unlocking(&self, path: &Path) -> Result<bool> {
        let volume = existing(self.holding(path).await?, path)?;
        let answer = volumes::needs_unlocking(&volume.mounted_at).await;
        answer.map_err(cannot_look_at(path))
    }

    async fn access(&self, dir: &Path, user: Option<&str>) -> Result<Access> {
        match user {
            None => ask_of_volume(dir, volumes::access).await,
            Some(user) => volumes::access_of(dir, user).await,
        }
    }

    fn changes(&self) -> Result<MountChanges> {
        mounts::changes().map_err(|error| Error::Failed {
            what: "ask to be told when something is mounted".to_owned(),
            why: error.to_string(),
        })
    }
}

#[async_trait]
impl DaemonService for MacOs {
    fn caller_is_root(&self) -> bool {
        ProcessIds::current().is_root()
    }

    async fn changeable_by_others(&self, program: &Path) -> Result<Option<PathBuf>> {
        require_absolute(program)?;
        let found = daemon::changeable_by_others(program).await;
        found.map_err(|error| Error::Failed {
            what: format!("find out who can change {program:?}"),
            why: error.to_string(),
        })
    }

    async fn install(&self, program: &Path, version: &str) -> Result<()> {
        require_absolute(program)?;
        daemon::install(&self.paths()?, program, version).await
    }

    async fn restart(&self) -> Result<()> {
        daemon::restart().await
    }

    async fn stop(&self) -> Result<()> {
        daemon::stop().await
    }

    async fn remove(&self) -> Result<()> {
        daemon::remove(&self.paths()?).await
    }

    async fn inspect(&self) -> Result<Option<DaemonServiceStatus>> {
        daemon::inspect().await
    }
}
