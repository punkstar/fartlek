use std::path::PathBuf;

use async_trait::async_trait;

use crate::Result;

/// The operating system's users. It only reads: nothing here changes a user, so whoever is
/// given this and no more cannot either (ACC-2).
#[async_trait]
pub trait Accounts: Send + Sync {
    /// Finds a user by name. `None` means there is no such user.
    async fn user(&self, name: &str) -> Result<Option<User>>;

    /// Finds a user by id, such as the one on the other end of the socket. `None` means
    /// there is no such user.
    async fn user_by_id(&self, uid: u32) -> Result<Option<User>>;

    /// The group whose members may use the daemon's socket (DMN-21).
    async fn control_group(&self) -> Result<Group>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct User {
    pub name: String,
    pub uid: u32,
    /// The user's primary group.
    pub gid: u32,
    pub home: PathBuf,
    /// Whether the user has administrator rights: `admin` on macOS, `sudo` or `wheel` on
    /// Linux (ACC-11).
    pub administrator: bool,
    /// Whether the user is in the control group, however the membership comes about.
    pub in_control_group: bool,
}

impl User {
    pub fn is_root(&self) -> bool {
        self.uid == 0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub name: String,
    pub gid: u32,
    /// Whether being in it is also what makes someone an administrator. That is so on macOS,
    /// where the control group is `admin` (ACC-12).
    pub makes_administrators: bool,
}
