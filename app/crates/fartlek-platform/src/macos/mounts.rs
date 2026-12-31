//! Being told when something is mounted or unmounted.
//!
//! The system tells whoever has registered for a name (`notify(3)`). It keeps no list for them, and says
//! nothing about what changed.

use std::ffi::{CStr, c_char, c_int, c_uint};
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd};
use std::thread;

use tokio::sync::watch;

use crate::MountChanges;

/// `kNotifyVFSMount` and `kNotifyVFSUnmount` in `notify_keys.h`.
const NAMES: [&CStr; 2] = [
    c"com.apple.system.kernel.mount",
    c"com.apple.system.kernel.unmount",
];

const NOTIFY_STATUS_OK: c_uint = 0;
/// Has a name use the descriptor that another one has already.
const NOTIFY_REUSE: c_int = 1;

unsafe extern "C" {
    fn notify_register_file_descriptor(
        name: *const c_char,
        descriptor: *mut c_int,
        flags: c_int,
        token: *mut c_int,
    ) -> c_uint;
}

/// Without it, the daemon still looks every few seconds.
pub fn changes() -> io::Result<MountChanges> {
    let mut news = register()?;
    let (tell, changes) = watch::channel(());
    let listen = move || {
        // The number that the system gave the name.
        let mut token = [0; size_of::<c_int>()];
        while news.read_exact(&mut token).is_ok() && !tell.is_closed() {
            tell.send_replace(());
        }
    };
    // It waits in the system for as long as the daemon runs.
    thread::Builder::new()
        .name("mounts".to_owned())
        .spawn(listen)?;
    Ok(MountChanges::new(changes))
}

/// A pipe that the system writes to each time.
fn register() -> io::Result<File> {
    let mut pipe: Option<File> = None;
    for name in NAMES {
        let mut descriptor = pipe.as_ref().map_or(-1, AsRawFd::as_raw_fd);
        let flags = if pipe.is_some() { NOTIFY_REUSE } else { 0 };
        let mut token = 0;
        // SAFETY: the name ends with a zero, and the call writes one number to each of the two others.
        // With `NOTIFY_REUSE` it reads the descriptor first, which is one that it opened.
        let status = unsafe {
            notify_register_file_descriptor(
                name.as_ptr(),
                &raw mut descriptor,
                flags,
                &raw mut token,
            )
        };
        if status != NOTIFY_STATUS_OK {
            return Err(io::Error::other(format!(
                "it answered {status} when asked for {name:?}"
            )));
        }
        if pipe.is_none() {
            // SAFETY: the call has just opened it, and nobody else has it.
            pipe = Some(unsafe { File::from_raw_fd(descriptor) });
        }
    }
    pipe.ok_or_else(|| io::Error::other("there is nothing to ask for"))
}
