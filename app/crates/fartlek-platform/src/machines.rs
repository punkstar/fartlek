//! Linux machines on a Mac (D-021).

use std::io;
use std::net::Ipv4Addr;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};

use async_trait::async_trait;

use crate::Result;

/// One Linux machine. What is not in here it does not have (LNX-20).
#[derive(Debug)]
pub struct MachineSpec {
    pub kernel: PathBuf,
    pub initrd: PathBuf,
    pub command_line: String,
    pub cpus: u32,
    /// In bytes, and whole megabytes.
    pub memory: u64,
    /// The first disk, which the guest may write to.
    pub disk: PathBuf,
    /// The second disk, which it can only read.
    pub settings: PathBuf,
    /// One end of a pair of datagram sockets. Every frame of the guest's goes in there.
    pub network: OwnedFd,
    pub network_address: [u8; 6],
    /// Whether it is given this Mac's translator for Intel programs, as a shared directory that is tagged
    /// `translator`. There is nothing else in that directory (LNX-63).
    pub translator: bool,
    /// What the guest prints goes in there. Nothing is ever read from it.
    pub console: OwnedFd,
}

/// Runs Linux machines.
#[async_trait]
pub trait Machines: Send + Sync {
    /// Runs a machine until the guest ends it. An error says why it did not start, or what
    /// stopped it.
    ///
    /// A process can do this once. The machine ends with the process, however that ends, and not
    /// before it: dropping the future does not stop it.
    async fn run(&self, machine: MachineSpec) -> Result<()>;

    /// Makes a disk of `size` bytes at `to` that begins as `image` is. `to` is not there yet. It
    /// belongs to this process's user and nobody else can read it. It takes up space only as it
    /// comes to differ from the image, where the two are on one volume that can do that.
    async fn clone_disk(&self, image: &Path, to: &Path, size: u64) -> Result<()>;

    /// Whether this Mac can let a Linux machine run programs for Intel (LNX-64).
    fn has_translator(&self) -> Result<bool>;
}

/// Every IPv4 address that this machine has now, on any interface.
pub fn own_addresses() -> io::Result<Vec<Ipv4Addr>> {
    let mut first = std::ptr::null_mut();
    // SAFETY: `first` is a place for the list, which is there only if this returns 0.
    if unsafe { libc::getifaddrs(&raw mut first) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let mut addresses = Vec::new();
    let mut next = first;
    while !next.is_null() {
        // SAFETY: each entry of the list is valid until the list is freed below.
        let entry = unsafe { &*next };
        next = entry.ifa_next;
        if entry.ifa_addr.is_null() {
            continue;
        }
        // SAFETY: an address that is not null begins with its family.
        if i32::from(unsafe { (*entry.ifa_addr).sa_family }) != libc::AF_INET {
            continue;
        }
        // SAFETY: an address of this family is a `sockaddr_in`. It is copied without relying on
        // how it is aligned.
        let address: libc::sockaddr_in = unsafe { std::ptr::read_unaligned(entry.ifa_addr.cast()) };
        addresses.push(Ipv4Addr::from(u32::from_be(address.sin_addr.s_addr)));
    }
    // SAFETY: the list came from `getifaddrs`, and nothing points into it any more.
    unsafe { libc::freeifaddrs(first) };
    Ok(addresses)
}

/// What [`Machines::clone_disk`] does where files cannot be cloned, and on a pretend machine.
pub(crate) fn copy_disk(image: &Path, to: &Path, size: u64) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut from = std::fs::File::open(image)?;
    let mut disk = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(to)?;
    io::copy(&mut from, &mut disk)?;
    grow(&disk, size)
}

pub(crate) fn grow(disk: &std::fs::File, size: u64) -> io::Result<()> {
    if size < disk.metadata()?.len() {
        return Err(io::Error::other("the image is larger than the disk"));
    }
    disk.set_len(size)
}

pub(crate) fn not_cloned(to: &Path, why: &io::Error) -> crate::Error {
    crate::Error::Failed {
        what: format!("make the disk {to:?}"),
        why: why.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lnx_23_this_machine_knows_its_own_addresses() {
        let own = own_addresses().expect("a list");
        assert!(own.contains(&Ipv4Addr::LOCALHOST), "{own:?}");
    }

    #[test]
    fn lnx_26_a_disk_has_the_size_that_was_asked_for() {
        let dir = tempfile::tempdir().expect("a directory");
        let (image, disk) = (dir.path().join("image"), dir.path().join("disk"));
        std::fs::write(&image, b"linux").expect("an image");
        copy_disk(&image, &disk, 1 << 20).expect("a disk");
        let made = std::fs::read(&disk).expect("the disk");
        assert_eq!((made.len(), &made[..6]), (1 << 20, &b"linux\0"[..]));
        // It never takes the place of another.
        assert!(copy_disk(&image, &disk, 1 << 20).is_err());
        assert!(copy_disk(&image, &dir.path().join("small"), 2).is_err());
    }
}
