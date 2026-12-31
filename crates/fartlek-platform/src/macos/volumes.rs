//! Which volume a path is on, how much room is left there, and whether runners can work on it.

use std::ffi::{CStr, CString, OsStr, c_char, c_void};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::mem::size_of;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use fartlek_core::storage::{Access, Volume};
use rustix::fs::{StatFs, statfs};
use rustix::io::Errno;

use super::launchctl::run;
use crate::error::require_absolute;
use crate::launchd::{is_true, was_never_set};
use crate::{Command, Environment, Result, RunAs};

pub fn holding(path: &Path) -> io::Result<Option<Volume>> {
    let found = match statfs(path) {
        Err(Errno::NOENT | Errno::NOTDIR) => return Ok(None),
        found => found?,
    };
    let mounted_at = text(&found.f_mntonname);
    let flags = found.f_flags;
    Ok(Some(Volume {
        // One without an identity of its own is known by what it was mounted from.
        id: match uuid(mounted_at)? {
            Some(uuid) => uuid,
            None => text(&found.f_mntfromname).to_string_lossy().into_owned(),
        },
        mounted_at: OsStr::from_bytes(mounted_at.to_bytes()).into(),
        filesystem: text(&found.f_fstypename).to_string_lossy().into_owned(),
        is_network: flags & libc::MNT_LOCAL.cast_unsigned() == 0,
        ignores_ownership: flags & libc::MNT_IGNORE_OWNERSHIP.cast_unsigned() != 0,
    }))
}

pub fn free_space(path: &Path) -> io::Result<u64> {
    let found: StatFs = statfs(path)?;
    Ok(found.f_bavail.saturating_mul(u64::from(found.f_bsize)))
}

const DISKUTIL: &str = "/usr/sbin/diskutil";
const DEFAULTS: &str = "/usr/bin/defaults";

/// Of a volume that is not the Mac's own. One on a disk inside the Mac is mounted at boot. Any other waits
/// for somebody to sign in, unless the whole Mac is set not to wait (STO-32).
pub async fn mounts_by_itself(mounted_at: &Path) -> io::Result<bool> {
    if says(mounted_at, "Internal").await? {
        return Ok(true);
    }
    let setting = "/Library/Preferences/SystemConfiguration/autodiskmount";
    let read = ["read", setting, "AutomountDisksWithoutUserLogin"];
    let (code, said) = run(DEFAULTS, &read).await?;
    match said.trim() {
        "1" if code == Some(0) => Ok(true),
        "0" if code == Some(0) => Ok(false),
        said if code == Some(1) && was_never_set(said) => Ok(false),
        _ => Err(no_answer(DEFAULTS)),
    }
}

/// `Encryption` would not do: every disk inside a Mac has that, and most need nobody.
pub async fn needs_unlocking(mounted_at: &Path) -> io::Result<bool> {
    says(mounted_at, "FileVault").await
}

/// What `diskutil` says about a volume, which is true or false.
async fn says(mounted_at: &Path, key: &str) -> io::Result<bool> {
    let Some(at) = mounted_at.to_str() else {
        return Err(io::Error::other("where it is mounted is not text"));
    };
    let (code, said) = run(DISKUTIL, &["info", "-plist", at]).await?;
    let answer = is_true(&said, key).filter(|_| code == Some(0));
    answer.ok_or_else(|| no_answer(DISKUTIL))
}

fn no_answer(program: &str) -> io::Error {
    io::Error::other(format!(
        "{program} said something that Fartlek does not know"
    ))
}

/// Tries it as the daemon, in a directory that only the daemon can change.
pub fn access(dir: &Path) -> io::Result<Access> {
    let attempt = || {
        for entry in fs::read_dir(dir)? {
            entry?;
        }
        // It goes when this ends.
        let mut file = tempfile::Builder::new().prefix(TRIED).tempfile_in(dir)?;
        file.write_all(HELLO)?;
        let mut read = vec![];
        File::open(file.path())?.read_to_end(&mut read)?;
        file.close()?;
        Ok(read == HELLO)
    };
    Ok(match attempt() {
        Ok(true) => Access::Works,
        Ok(false) => Access::Refused("what was written is not what was read".to_owned()),
        Err(error) => refusal(&error),
    })
}

/// What the name of a file begins with that is only there to be tried.
const TRIED: &str = ".fartlek-access-";
const HELLO: &[u8] = b"fartlek\n";

/// Does the same with the directory that it is given.
const ATTEMPT: &str = "file=\"$1/.fartlek-access-$$\"
umask 077
set -C
/bin/ls \"$1\" >/dev/null && echo fartlek >\"$file\" || exit 1
/bin/cat \"$file\" >/dev/null
code=$?
/bin/rm \"$file\" && exit $code";

/// Tries it as a user, in a directory that is theirs. The privacy protection asks which program is
/// responsible for what another does. Here it is the daemon's, and for a runner it is the shim that its
/// service runs, which is the same file (D-014).
pub async fn access_of(dir: &Path, user: &str) -> Result<Access> {
    require_absolute(dir)?;
    let args = [OsStr::new("-c"), ATTEMPT.as_ref(), "sh".as_ref()];
    let output = super::exec::run(Command {
        user: RunAs::User(user.to_owned()),
        program: "/bin/sh".into(),
        args: args
            .into_iter()
            .chain([dir.as_os_str()])
            .map(Into::into)
            .collect(),
        env: Environment::new(),
        working_dir: "/".into(),
    })
    .await?;
    if output.success() {
        return Ok(Access::Works);
    }
    // Programs say it last, after the name of the file.
    let said = String::from_utf8_lossy(&output.stderr);
    let last = said.lines().next_back().unwrap_or_default();
    let why = last.rsplit(": ").next().unwrap_or_default().trim();
    Ok(match why {
        "" => Access::Refused("it did not say why".to_owned()),
        // `EPERM`, in the words of a program that was told no language.
        "Operation not permitted" => Access::RefusedByPrivacy,
        why => Access::Refused(why.to_owned()),
    })
}

/// Rights that a file does not give are `EACCES`. `EPERM` is what the privacy protection answers.
fn refusal(error: &io::Error) -> Access {
    match error.raw_os_error() {
        Some(libc::EPERM) => Access::RefusedByPrivacy,
        _ => Access::Refused(error.to_string()),
    }
}

/// The system fills these in with text that ends with a zero.
fn text(field: &[c_char]) -> &CStr {
    let end = field.iter().position(|c| *c == 0);
    let bytes = &field[..end.map_or(0, |end| end + 1)];
    // SAFETY: a `c_char` is a byte, and this is as many of them as there are.
    let bytes = unsafe { std::slice::from_raw_parts(bytes.as_ptr().cast::<u8>(), bytes.len()) };
    CStr::from_bytes_with_nul(bytes).unwrap_or_default()
}

/// What the volume is known by wherever it is mounted, if its filesystem keeps such a thing.
fn uuid(mounted_at: &CStr) -> io::Result<Option<String>> {
    #[repr(C)]
    struct Answer {
        length: u32,
        uuid: [u8; 16],
    }
    let mounted_at = CString::from(mounted_at);
    // SAFETY: an `attrlist` is numbers, for which all zeroes is a value.
    let mut wanted: libc::attrlist = unsafe { std::mem::zeroed() };
    wanted.bitmapcount = libc::ATTR_BIT_MAP_COUNT;
    wanted.volattr = libc::ATTR_VOL_INFO | libc::ATTR_VOL_UUID;
    let mut answer = Answer {
        length: 0,
        uuid: [0; 16],
    };
    // SAFETY: the path ends with a zero, `wanted` says what is asked for, and `answer` has the room that
    // it is said to have.
    let result = unsafe {
        libc::getattrlist(
            mounted_at.as_ptr(),
            (&raw mut wanted).cast::<c_void>(),
            (&raw mut answer).cast::<c_void>(),
            size_of::<Answer>(),
            0,
        )
    };
    if result != 0 {
        return match io::Error::last_os_error() {
            error if matches!(error.raw_os_error(), Some(libc::EINVAL | libc::ENOTSUP)) => Ok(None),
            error => Err(error),
        };
    }
    if answer.length as usize != size_of::<Answer>() || answer.uuid == [0; 16] {
        return Ok(None);
    }
    let hex: String = answer
        .uuid
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect();
    let parts = [
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..],
    ];
    Ok(Some(parts.join("-")))
}
