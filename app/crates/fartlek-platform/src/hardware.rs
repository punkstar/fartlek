use fartlek_core::package::MachineKind;

use crate::{Error, Result};

/// What the machine is made of.
pub trait Hardware: Send + Sync {
    /// Its operating system and processor, which decide what GitHub's runner has to be built
    /// for (RUN-10).
    fn kind(&self) -> Result<MachineKind>;

    /// How many processor cores it has: how many things it can do at once (RUN-93).
    fn cores(&self) -> Result<u32>;

    /// How much memory it has, in bytes (LNX-3).
    fn memory(&self) -> Result<u64>;
}

/// How many cores the system lets this program use, which is all of them unless somebody set
/// a limit.
pub(crate) fn native_cores() -> Result<u32> {
    let cores = std::thread::available_parallelism().map_err(|error| Error::Failed {
        what: "count this machine's processor cores".to_owned(),
        why: error.to_string(),
    })?;
    Ok(u32::try_from(cores.get()).unwrap_or(u32::MAX))
}

/// The kind of machine this program was built for.
pub(crate) fn native() -> Result<MachineKind> {
    use std::env::consts::{ARCH, OS};
    match (OS, ARCH) {
        ("macos", "aarch64") => Ok(MachineKind::MacArm64),
        ("macos", "x86_64") => Ok(MachineKind::MacX64),
        ("linux", "aarch64") => Ok(MachineKind::LinuxArm64),
        ("linux", "x86_64") => Ok(MachineKind::LinuxX64),
        _ => Err(Error::Failed {
            what: "choose a runner for this machine".to_owned(),
            why: format!("Fartlek does not support a processor of the kind {ARCH}"),
        }),
    }
}
