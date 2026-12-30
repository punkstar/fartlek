use fartlek_core::package::MachineKind;

use crate::{Error, Result};

/// What the machine is made of.
pub trait Hardware: Send + Sync {
    /// Its operating system and processor, which decide what GitHub's runner has to be built
    /// for (RUN-10).
    fn kind(&self) -> Result<MachineKind>;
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
