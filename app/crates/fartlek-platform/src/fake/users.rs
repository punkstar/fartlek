//! The pretend machine's own record of the users that Fartlek made on it.
//!
//! They are in a file, so that a machine that is started again in the same directory still has them.
//! Every other user exists only in memory.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use fartlek_core::runner::Mark;
use serde::{Deserialize, Serialize};

use crate::{ManagedUser, ProcessIds, User};

const FILE: &str = "users.json";

/// The ids they get. They are below the ones of other users, so that those are the same whether or
/// not there are any of these. Which ones they get on a real Mac is for spike S-1 to find out.
const IDS: std::ops::Range<u32> = 300..500;

/// What a user is that Fartlek made, as far as the machine knows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MadeUser {
    pub uid: u32,
    /// Its primary group, which was made with it.
    pub gid: u32,
    /// The ids of the other groups that it is in.
    pub other_groups: Vec<u32>,
    /// Whether the login window leaves it out.
    pub hidden: bool,
    pub has_password: bool,
    pub can_sign_in: bool,
    pub home: PathBuf,
    mark: String,
}

pub type MadeUsers = BTreeMap<String, MadeUser>;

impl MadeUser {
    /// A user of this kind that is all it has to be (ACC-1, ACC-22).
    pub fn new(wanted: &ManagedUser, uid: u32) -> Self {
        Self {
            uid,
            gid: uid,
            other_groups: vec![],
            hidden: true,
            has_password: false,
            can_sign_in: false,
            home: wanted.home.clone(),
            mark: wanted.mark.to_string(),
        }
    }

    /// One that only just exists. Nothing but its mark, its name and its ids is as it has to be.
    pub fn half_made(wanted: &ManagedUser, uid: u32) -> Self {
        Self {
            other_groups: vec![20],
            hidden: false,
            has_password: true,
            can_sign_in: true,
            ..Self::new(wanted, uid)
        }
    }

    pub fn carries(&self, mark: &Mark) -> bool {
        self.mark == mark.as_str()
    }

    /// The user as the rest of the seam sees it.
    pub fn user(&self, name: &str) -> User {
        User {
            name: name.to_owned(),
            uid: self.uid,
            gid: self.gid,
            home: self.home.clone(),
            administrator: false,
            in_control_group: false,
        }
    }
}

/// An id that none of these users has.
pub fn free_id<'a>(users: impl Iterator<Item = &'a User> + Clone) -> Option<u32> {
    let mine = ProcessIds::current();
    let mut ids = IDS;
    ids.find(|id| {
        let is_taken = |user: &User| [user.uid, user.gid].contains(id);
        ![mine.uid, mine.gid].contains(id) && !users.clone().any(is_taken)
    })
}

pub fn read(machine: &Path) -> io::Result<MadeUsers> {
    let mut users: MadeUsers = match fs::read(machine.join(FILE)) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(MadeUsers::new()),
        read => serde_json::from_slice(&read?)?,
    };
    for user in users.values_mut() {
        user.home = machine.join(&user.home);
    }
    Ok(users)
}

/// In one piece, so that whoever is interrupted leaves the old file or the new one.
pub fn write(machine: &Path, users: &MadeUsers) -> io::Result<()> {
    let mut users = users.clone();
    for user in users.values_mut() {
        // As the machine's directory may have another name by the time that this is read.
        if let Ok(home) = user.home.strip_prefix(machine) {
            user.home = home.to_owned();
        }
    }
    let mut file = tempfile::NamedTempFile::new_in(machine)?;
    serde_json::to_writer(&mut file, &users)?;
    file.persist(machine.join(FILE))?;
    Ok(())
}
