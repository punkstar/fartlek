//! What root does with a directory that is an account's: making it, giving it away, and removing it
//! once it is empty.
//!
//! The caller has made sure that only root can change the directory that a path is in. So nobody can put
//! something else in its place between one step and the next.

use std::fs::{self, DirBuilder, OpenOptions, Permissions};
use std::io::{self, ErrorKind};
use std::os::unix::fs::{
    DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt, fchown, lchown,
};
use std::path::Path;

use rustix::fs::OFlags;

use crate::User;

pub fn give(path: &Path, user: &User) -> io::Result<()> {
    let refuse = |why: String| Err(io::Error::other(why));
    match DirBuilder::new().mode(0o700).create(path) {
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {
            // Not `metadata`, which would follow a link.
            let found = fs::symlink_metadata(path)?;
            if !found.is_dir() {
                return refuse("it is not a directory".to_owned());
            }
            match found.uid() {
                owner if owner == user.uid => return Ok(()),
                0 => {}
                owner => return refuse(format!("it belongs to user id {owner}")),
            }
            if fs::read_dir(path)?.next().is_some() {
                return refuse("it is root's, and it is not empty".to_owned());
            }
        }
        made => made?,
    }
    // While it is still root's, so that nobody has changed what is there.
    fs::set_permissions(path, Permissions::from_mode(0o700))?;
    lchown(path, Some(user.uid), Some(user.gid))
}

pub fn give_file(path: &Path, user: &User) -> io::Result<()> {
    // Without waiting for the other side of a pipe, if that is what it is.
    let flags = OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let file = OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .custom_flags(flags.bits().cast_signed())
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("it is not a file"));
    }
    file.set_permissions(Permissions::from_mode(0o600))?;
    fchown(&file, Some(user.uid), Some(user.gid))
}

pub fn remove_empty(path: &Path) -> io::Result<bool> {
    match fs::remove_dir(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(true),
        Err(error) if error.kind() == ErrorKind::DirectoryNotEmpty => Ok(false),
        Err(error) => Err(error),
    }
}
