//! The Linux platform. Only saving a token, naming the machine, telling who asks and measuring free
//! space are implemented yet: macOS comes first (D-002).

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
    Hardware, Keychain, Layout, MachineSpec, Machines, ManagedUser, ManagedUsers, MountChanges,
    Output, Paths, Place, ProcessIds, Result, ServiceName, ServiceSpec, ServiceStatus, Sessions,
    Supervisor, User, Volumes, hardware, token_file::TokenFile,
};

pub struct Linux;

fn not_implemented<T>(what: &'static str) -> Result<T> {
    Err(Error::NotImplemented {
        platform: "Linux",
        what,
    })
}

impl Layout for Linux {
    fn paths(&self) -> Result<Paths> {
        not_implemented("say where its files go")
    }
}

impl Hardware for Linux {
    fn kind(&self) -> Result<MachineKind> {
        hardware::native()
    }

    fn cores(&self) -> Result<u32> {
        hardware::native_cores()
    }

    fn memory(&self) -> Result<u64> {
        let info = rustix::system::sysinfo();
        // Both are `unsigned long`, and a product that large is no machine's.
        #[allow(clippy::useless_conversion, reason = "it is smaller on some machines")]
        let total = u64::from(info.totalram);
        Ok(total.saturating_mul(u64::from(info.mem_unit)))
    }
}

/// Linux may have no keychain, so a token is saved in a file only the user can read (GH-3).
impl Keychain for Linux {
    fn place(&self) -> Result<Place> {
        token_file()?.place()
    }

    fn load(&self) -> Result<Option<Secret>> {
        token_file()?.load()
    }

    fn save(&self, token: &Secret) -> Result<()> {
        token_file()?.save(token)
    }

    fn delete(&self) -> Result<bool> {
        token_file()?.delete()
    }
}

/// In the user's own configuration directory, as the XDG Base Directory Specification says. It
/// also says to ignore a path that is not absolute.
fn token_file() -> Result<TokenFile> {
    let named = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    let home = || std::env::home_dir().map(|home| home.join(".config"));
    let config = named.filter(|path| path.is_absolute()).or_else(home);
    match config.filter(|path| path.is_absolute()) {
        Some(config) => Ok(TokenFile::at(config.join("fartlek/github-token"))),
        None => Err(Error::Failed {
            what: "find the saved token".to_owned(),
            why: "this user has no home directory".to_owned(),
        }),
    }
}

#[async_trait]
impl Sessions for Linux {
    async fn is_signed_in(&self, _uid: u32) -> Result<bool> {
        not_implemented("give a runner a desktop")
    }

    async fn asks_before_ui_tests(&self) -> Result<Option<bool>> {
        not_implemented("give a runner a desktop")
    }

    async fn after_a_restart(&self) -> Result<SignIn> {
        not_implemented("give a runner a desktop")
    }
}

/// Linux machines are for a Mac. Here a runner needs none.
#[async_trait]
impl Machines for Linux {
    async fn run(&self, _machine: MachineSpec) -> Result<()> {
        not_implemented("run a Linux machine")
    }

    async fn clone_disk(&self, image: &Path, to: &Path, size: u64) -> Result<()> {
        crate::machines::copy_disk(image, to, size)
            .map_err(|error| crate::machines::not_cloned(to, &error))
    }

    fn has_translator(&self) -> Result<bool> {
        Ok(false)
    }
}

#[async_trait]
impl Accounts for Linux {
    async fn user(&self, _name: &str) -> Result<Option<User>> {
        not_implemented("look up users")
    }

    async fn user_by_id(&self, _uid: u32) -> Result<Option<User>> {
        not_implemented("look up users")
    }

    async fn administrators(&self) -> Result<Vec<User>> {
        not_implemented("look up users")
    }

    async fn control_group(&self) -> Result<Group> {
        not_implemented("look up groups")
    }
}

#[async_trait]
impl ManagedUsers for Linux {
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
impl Directories for Linux {
    async fn give(&self, _path: &Path, _user: &User) -> Result<()> {
        not_implemented("give a directory to a user")
    }

    async fn give_file(&self, _path: &Path, _user: &str) -> Result<()> {
        not_implemented("give a file to a user")
    }

    async fn remove_empty(&self, _path: &Path) -> Result<bool> {
        not_implemented("remove a user's directory")
    }
}

#[async_trait]
impl Exec for Linux {
    async fn run(&self, _command: Command) -> Result<Output> {
        not_implemented("run programs as another user")
    }
}

#[async_trait]
impl Supervisor for Linux {
    async fn create(&self, _service: ServiceSpec) -> Result<()> {
        not_implemented("create services")
    }

    async fn start(&self, _name: &ServiceName) -> Result<()> {
        not_implemented("start services")
    }

    async fn stop(&self, _name: &ServiceName) -> Result<()> {
        not_implemented("stop services")
    }

    async fn remove(&self, _name: &ServiceName) -> Result<()> {
        not_implemented("remove services")
    }

    async fn inspect(&self, _name: &ServiceName) -> Result<Option<ServiceStatus>> {
        not_implemented("inspect services")
    }

    async fn list(&self) -> Result<Vec<ServiceName>> {
        not_implemented("list services")
    }
}

/// How many bytes somebody who is not root can still write where this path is.
fn free_bytes(path: &Path) -> rustix::io::Result<u64> {
    let volume = rustix::fs::statvfs(path)?;
    Ok(volume.f_bavail.saturating_mul(volume.f_frsize))
}

#[async_trait]
impl Volumes for Linux {
    async fn holding(&self, _path: &Path) -> Result<Option<Volume>> {
        not_implemented("say which volume a directory is on")
    }

    async fn free_space(&self, path: &Path) -> Result<u64> {
        require_absolute(path)?;
        let at = path.to_owned();
        // A volume that is going away may never answer, and this must not keep anybody else from working.
        let asked = tokio::task::spawn_blocking(move || free_bytes(&at)).await;
        let why = match asked {
            Ok(Ok(free)) => return Ok(free),
            Ok(Err(error)) => error.to_string(),
            Err(error) => error.to_string(),
        };
        Err(Error::Failed {
            what: format!("find out how much space is free at {path:?}"),
            why,
        })
    }

    async fn mounts_by_itself(&self, _path: &Path) -> Result<bool> {
        not_implemented("say whether a volume is mounted before anybody signs in")
    }

    async fn needs_unlocking(&self, _path: &Path) -> Result<bool> {
        not_implemented("say whether a volume has to be unlocked")
    }

    async fn access(&self, _dir: &Path, _user: Option<&str>) -> Result<Access> {
        not_implemented("find out who can use a volume")
    }

    fn changes(&self) -> Result<MountChanges> {
        not_implemented("tell when volumes are mounted")
    }
}

#[async_trait]
impl DaemonService for Linux {
    fn caller_is_root(&self) -> bool {
        ProcessIds::current().is_root()
    }

    async fn changeable_by_others(&self, _program: &Path) -> Result<Option<PathBuf>> {
        not_implemented("tell who can change a program")
    }

    async fn install(&self, _program: &Path, _version: &str) -> Result<()> {
        not_implemented("install the daemon")
    }

    async fn restart(&self) -> Result<()> {
        not_implemented("restart the daemon")
    }

    async fn stop(&self) -> Result<()> {
        not_implemented("stop the daemon")
    }

    async fn remove(&self) -> Result<()> {
        not_implemented("remove the daemon's service")
    }

    async fn inspect(&self) -> Result<Option<DaemonServiceStatus>> {
        not_implemented("look at the daemon's service")
    }
}
