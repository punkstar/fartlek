//! The macOS platform. Only naming the machine is implemented yet: the rest waits for the
//! spikes in `specs/spikes/`.

use std::path::Path;

use async_trait::async_trait;
use fartlek_core::Secret;
use fartlek_core::package::MachineKind;

use crate::{
    Accounts, Command, Directories, Error, Exec, Group, Hardware, Keychain, Layout, Output, Paths,
    Place, Result, ServiceName, ServiceSpec, ServiceStatus, Supervisor, User, hardware,
};

pub struct MacOs;

fn not_implemented<T>(what: &'static str) -> Result<T> {
    Err(Error::NotImplemented {
        platform: "macOS",
        what,
    })
}

impl Layout for MacOs {
    fn paths(&self) -> Result<Paths> {
        not_implemented("say where its files go")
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
impl Accounts for MacOs {
    async fn user(&self, _name: &str) -> Result<Option<User>> {
        not_implemented("look up users")
    }

    async fn user_by_id(&self, _uid: u32) -> Result<Option<User>> {
        not_implemented("look up users")
    }

    async fn control_group(&self) -> Result<Group> {
        not_implemented("look up groups")
    }
}

#[async_trait]
impl Directories for MacOs {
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
impl Exec for MacOs {
    async fn run(&self, _command: Command) -> Result<Output> {
        not_implemented("run programs as another user")
    }
}

#[async_trait]
impl Supervisor for MacOs {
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
