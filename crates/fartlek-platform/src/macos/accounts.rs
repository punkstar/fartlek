//! The users of a Mac, as the system's directory service knows them.
//!
//! It is asked through the C library, which also answers for users that are not in any file, and for a
//! group that is in another one. Nothing here changes anything.

use std::ffi::{CStr, CString, OsStr, c_char, c_int};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::ptr;
use std::sync::{Mutex, PoisonError};

use libc::{gid_t, uid_t};

use crate::process::OperatingSystem;
use crate::{Error, Group, Result, User};

/// More than any user of a Mac needs. Whoever is asked says if it is not enough.
const FIRST_BUFFER: usize = 4 * 1024;
const LARGEST_BUFFER: usize = 1024 * 1024;

type Uuid = [u8; 16];

// From `membership.h`, in the system's own library. They return 0 or the number of an error.
unsafe extern "C" {
    fn mbr_uid_to_uuid(uid: uid_t, uuid: *mut u8) -> c_int;
    fn mbr_gid_to_uuid(gid: gid_t, uuid: *mut u8) -> c_int;
    fn mbr_check_membership(user: *const u8, group: *const u8, is_member: *mut c_int) -> c_int;
}

/// What is known without asking which groups a user is in.
struct Entry {
    name: String,
    uid: u32,
    gid: u32,
    home: PathBuf,
}

/// Runs a question that can take its time, because a Mac may ask a server.
pub async fn ask<T: Send + 'static>(
    question: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> Result<T> {
    let answer = tokio::task::spawn_blocking(question).await;
    let answer = answer.unwrap_or_else(|gone| Err(io::Error::other(gone)));
    answer.map_err(|error| Error::Failed {
        what: "ask this Mac about its users".to_owned(),
        why: error.to_string(),
    })
}

pub fn user(name: &str) -> io::Result<Option<User>> {
    // No user has a name with a zero in it.
    let Ok(name) = CString::new(name) else {
        return Ok(None);
    };
    let found = look_up(|entry, buffer, size, found| {
        // SAFETY: `name` ends with a zero and lives until this returns. The rest is as `look_up` says.
        unsafe { libc::getpwnam_r(name.as_ptr(), entry, buffer, size, found) }
    })?;
    found.map(with_groups).transpose()
}

pub fn user_by_id(uid: u32) -> io::Result<Option<User>> {
    let found = look_up(|entry, buffer, size, found| {
        // SAFETY: as `look_up` says.
        unsafe { libc::getpwuid_r(uid, entry, buffer, size, found) }
    })?;
    found.map(with_groups).transpose()
}

pub fn administrators() -> io::Result<Vec<User>> {
    let mut users = vec![];
    for entry in everyone()? {
        let user = with_groups(entry)?;
        if user.administrator {
            users.push(user);
        }
    }
    users.sort_by(|a, b| a.name.cmp(&b.name));
    users.dedup_by(|a, b| a.name == b.name);
    Ok(users)
}

/// On a Mac it is also what makes somebody an administrator.
pub fn control_group() -> io::Result<Group> {
    let name = OperatingSystem::MacOs.control_group();
    let asked = CString::new(name)?;
    let mut size = FIRST_BUFFER;
    loop {
        let mut buffer: Vec<c_char> = vec![0; size];
        // SAFETY: a `group` is numbers and pointers, for which all zeroes is a value.
        let mut entry: libc::group = unsafe { std::mem::zeroed() };
        let mut found = ptr::null_mut();
        // SAFETY: every pointer is to something that lives until this returns, `size` is how long
        // `buffer` is, and `asked` ends with a zero.
        let error = unsafe {
            libc::getgrnam_r(
                asked.as_ptr(),
                &raw mut entry,
                buffer.as_mut_ptr(),
                size,
                &raw mut found,
            )
        };
        match error {
            0 if found.is_null() => {
                return Err(io::Error::other(format!("there is no group {name}")));
            }
            0 => {
                return Ok(Group {
                    name: name.to_owned(),
                    gid: entry.gr_gid,
                    makes_administrators: true,
                });
            }
            libc::ERANGE if size < LARGEST_BUFFER => size *= 4,
            libc::EINTR => {}
            error => return Err(io::Error::from_raw_os_error(error)),
        }
    }
}

/// Calls one of the functions that look up a user with all it needs: a place for the entry, a buffer
/// with its size for what the entry points to, and a place for whether there is one. All of that lives
/// until the function returns.
fn look_up(
    ask: impl Fn(*mut libc::passwd, *mut c_char, usize, *mut *mut libc::passwd) -> c_int,
) -> io::Result<Option<Entry>> {
    let mut size = FIRST_BUFFER;
    loop {
        let mut buffer: Vec<c_char> = vec![0; size];
        // SAFETY: a `passwd` is numbers and pointers, for which all zeroes is a value.
        let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
        let mut found = ptr::null_mut();
        match ask(&raw mut entry, buffer.as_mut_ptr(), size, &raw mut found) {
            0 if found.is_null() => return Ok(None),
            // SAFETY: it was filled in, and what it points to is in `buffer`, which still lives.
            0 => return unsafe { read(&entry) }.map(Some),
            // What macOS says for a user that is not there, depending on who was asked.
            libc::ENOENT | libc::ESRCH => return Ok(None),
            libc::ERANGE if size < LARGEST_BUFFER => size *= 4,
            libc::EINTR => {}
            error => return Err(io::Error::from_raw_os_error(error)),
        }
    }
}

/// Everybody whom the Mac lists.
fn everyone() -> io::Result<Vec<Entry>> {
    // There is one list for the whole process, and one place in it. Nothing else here uses it.
    static LIST: Mutex<()> = Mutex::new(());
    let _list = LIST.lock().unwrap_or_else(PoisonError::into_inner);
    let mut all = vec![];
    // SAFETY: nobody else goes through the list, because of the lock.
    unsafe { libc::setpwent() };
    let result = loop {
        // SAFETY: as above.
        let entry = unsafe { libc::getpwent() };
        if entry.is_null() {
            break Ok(());
        }
        // SAFETY: it is not null, and stays as it is until the next call, which comes after this.
        match unsafe { read(&*entry) } {
            Ok(entry) => all.push(entry),
            Err(error) => break Err(error),
        }
    };
    // SAFETY: as above.
    unsafe { libc::endpwent() };
    result.map(|()| all)
}

/// # Safety
///
/// The entry's name and home are null, or point to text that ends with a zero.
unsafe fn read(entry: &libc::passwd) -> io::Result<Entry> {
    if entry.pw_name.is_null() || entry.pw_dir.is_null() {
        return Err(io::Error::other("a user has no name or no home"));
    }
    // SAFETY: they are not null, and so the caller says that they are text.
    let (name, home) = unsafe { (CStr::from_ptr(entry.pw_name), CStr::from_ptr(entry.pw_dir)) };
    let name = name.to_str().map_err(io::Error::other)?;
    Ok(Entry {
        name: name.to_owned(),
        uid: entry.pw_uid,
        gid: entry.pw_gid,
        home: OsStr::from_bytes(home.to_bytes()).into(),
    })
}

fn with_groups(entry: Entry) -> io::Result<User> {
    let controls = is_member(entry.uid, control_group()?.gid)?;
    Ok(User {
        administrator: controls || entry.uid == 0,
        in_control_group: controls,
        name: entry.name,
        uid: entry.uid,
        gid: entry.gid,
        home: entry.home,
    })
}

/// Whether a user is in a group, also by being in a group that is in it.
fn is_member(uid: uid_t, gid: gid_t) -> io::Result<bool> {
    let (mut user, mut group): (Uuid, Uuid) = Default::default();
    let mut is_member: c_int = 0;
    // SAFETY: both have room for a UUID, which is 16 bytes.
    check(unsafe { mbr_uid_to_uuid(uid, user.as_mut_ptr()) })?;
    // SAFETY: as above.
    check(unsafe { mbr_gid_to_uuid(gid, group.as_mut_ptr()) })?;
    // SAFETY: both are UUIDs, and the answer has a place.
    check(unsafe { mbr_check_membership(user.as_ptr(), group.as_ptr(), &raw mut is_member) })?;
    Ok(is_member != 0)
}

fn check(error: c_int) -> io::Result<()> {
    match error {
        0 => Ok(()),
        error => Err(io::Error::from_raw_os_error(error)),
    }
}
