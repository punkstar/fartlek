use std::path::PathBuf;

use async_trait::async_trait;
use fartlek_core::runner::Mark;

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

    /// Every user with administrator rights, ordered by name, root included (ACC-43).
    async fn administrators(&self) -> Result<Vec<User>>;

    /// The group whose members may use the daemon's socket (DMN-21).
    async fn control_group(&self) -> Result<Group>;
}

/// The users that Fartlek makes for its managed accounts. They are apart from [`Accounts`], so that
/// whoever is given only that cannot change a user (ACC-2).
///
/// Such a user carries a mark, which the caller has chosen at random and written down before the user
/// exists. By that, and not by its name, it is known to be Fartlek's own (ACC-21).
#[async_trait]
pub trait ManagedUsers: Send + Sync {
    /// Makes sure that there is a user like this, and returns it.
    ///
    /// The user has no administrator's rights, is in no group but a primary group of its own, has no
    /// password, cannot sign in, cannot use `sudo` and is not shown in the login window (ACC-1,
    /// ACC-22). Its home is only named. Nothing is made there.
    ///
    /// The mark is on the user from the first moment that it exists. So one with this name and this
    /// mark was made by an earlier call, which may have been interrupted at any point, and is
    /// finished (ACC-25). It keeps its id. One with this name and without the mark is
    /// [`Error::UserExists`](crate::Error::UserExists), and is left as it is.
    async fn ensure(&self, user: &ManagedUser) -> Result<User>;

    /// Finds the user with this name if it carries this mark. `None` means that there is no such user,
    /// or that Fartlek did not make the one there is.
    async fn find(&self, name: &str, mark: &Mark) -> Result<Option<User>>;

    /// The names of all the users that carry one of Fartlek's marks, in order. Anybody may ask, also
    /// after the store with the marks was deleted (CLI-55).
    async fn list(&self) -> Result<Vec<String>>;

    /// Deletes the user with this name if it carries this mark, and the group that was made with it.
    /// Its home stays. Also deletes what is left of one that an interrupted call has deleted in part.
    ///
    /// Returns whether no such user is left. `false` means that there is one with this name that
    /// does not carry the mark. That one is left as it is.
    async fn delete(&self, name: &str, mark: &Mark) -> Result<bool>;
}

/// A user to be made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManagedUser {
    pub name: String,
    pub mark: Mark,
    /// An absolute path.
    pub home: PathBuf,
    /// The id that it gets if it has to be made. It is an error if another user has that. Without
    /// one, it gets any that no user has.
    pub uid: Option<u32>,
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
