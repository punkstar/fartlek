//! What this process is and what it runs on. This is the real answer in simulation too.

/// An operating system Fartlek runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperatingSystem {
    MacOs,
    Linux,
}

impl OperatingSystem {
    /// The one this was built for.
    pub const CURRENT: Self = if cfg!(target_os = "macos") {
        Self::MacOs
    } else {
        Self::Linux
    };

    /// The name of the group whose members may use the daemon (DMN-21).
    pub const fn control_group(self) -> &'static str {
        match self {
            Self::MacOs => "admin",
            Self::Linux => "fartlek",
        }
    }

    /// The command that puts the person who runs it in the control group. There is none where that
    /// would make them an administrator (CLI-14).
    pub const fn join_control_group(self) -> Option<&'static str> {
        match self {
            Self::MacOs => None,
            Self::Linux => Some("sudo usermod -aG fartlek $USER"),
        }
    }
}

/// The user and group whose rights a process has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProcessIds {
    pub uid: u32,
    pub gid: u32,
}

impl ProcessIds {
    /// This process's.
    pub fn current() -> Self {
        Self {
            uid: rustix::process::geteuid().as_raw(),
            gid: rustix::process::getegid().as_raw(),
        }
    }

    pub fn is_root(self) -> bool {
        self.uid == 0
    }
}
