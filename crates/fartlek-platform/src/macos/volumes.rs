//! Which volume a path is on, and how much room is left there.

use std::ffi::{CStr, CString, OsStr, c_char, c_void};
use std::io;
use std::mem::size_of;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use fartlek_core::storage::Volume;
use rustix::fs::{StatFs, statfs};
use rustix::io::Errno;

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
