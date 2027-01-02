//! Linux runners: what their machines may use of the Mac (LNX-1 to LNX-4).

use std::time::Duration;

use super::RunnerName;
use crate::account::AccountName;
use crate::{Invalid, duration_in_words};

const MIB: u64 = 1 << 20;
pub const GIB: u64 = 1 << 30;

/// GitHub allows 64 characters, and each machine adds `-` and 8 digits to the runner's name (LNX-16).
const LONGEST_NAME: usize = 55;

/// Docker and GitHub's runner need about this much before a job does anything.
const LEAST_MEMORY: u64 = 2 * GIB;
const LEAST_DISK: u64 = 20 * GIB;
const MOST_DISK: u64 = 4096 * GIB;
const DEFAULT_DISK: u64 = 60 * GIB;
const LEAST_TIME: Duration = Duration::from_secs(60);
/// As long as GitHub lets a job run on a runner of one's own.
const MOST_TIME: Duration = Duration::from_secs(5 * 24 * 60 * 60);
const DEFAULT_TIME: Duration = Duration::from_secs(24 * 60 * 60);

/// What the jobs of a Linux runner are built for (LNX-60).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Arch {
    /// What the Mac itself is.
    #[default]
    Arm64,
    /// Intel. macOS translates it, so it needs a translator and is slower (LNX-63, LNX-66).
    X64,
}

impl Arch {
    pub const ALL: [Self; 2] = [Self::Arm64, Self::X64];

    /// Its name for people, for GitHub's labels and in the store. It never changes.
    pub fn name(self) -> &'static str {
        match self {
            Self::Arm64 => "arm64",
            Self::X64 => "x64",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|arch| arch.name() == name)
    }

    /// What to know before a runner is for this (LNX-66). Whole sentences.
    pub fn warning(self) -> Option<&'static str> {
        match self {
            Self::Arm64 => None,
            Self::X64 => Some(
                "Jobs for x64 take longer than on Arm, because macOS translates their programs. Those \
                 that start many programs take much longer.",
            ),
        }
    }

    /// Makes sure that a Mac has what runners for this need (LNX-64).
    pub fn check_on(self, has_translator: bool) -> Result<(), Invalid> {
        if self == Self::Arm64 || has_translator {
            return Ok(());
        }
        Err(Invalid {
            field: "arch",
            why: "this Mac has no translator for programs that are for Intel, which a runner for x64 \
                  needs"
                .to_owned(),
            next: "Run `softwareupdate --install-rosetta`, or update to macOS 27 or later, which \
                   always has it. Then try again."
                .to_owned(),
        })
    }

    /// Reads what a person wrote.
    pub fn parse(text: &str) -> Result<Self, Invalid> {
        Self::from_name(text).ok_or_else(|| Invalid {
            field: "arch",
            why: format!("{text:?} is not something that a Linux runner can be for"),
            next: "Write `arm64` or `x64`.".to_owned(),
        })
    }
}

/// What a person wants the machines of a Linux runner to have. What they did not say is `None`, and
/// depends on the Mac (LNX-3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Machine {
    pub cpus: Option<u32>,
    /// In bytes, like `disk`.
    pub memory: Option<u64>,
    pub disk: Option<u64>,
    pub time_limit: Option<Duration>,
}

/// What a Mac has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mac {
    pub cores: u32,
    /// In bytes.
    pub memory: u64,
}

/// What each machine of a runner gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MachineLimits {
    pub cpus: u32,
    pub memory: u64,
    pub disk: u64,
    pub time_limit: Duration,
}

impl Machine {
    /// What its machines get on this Mac.
    pub fn limits(&self, mac: Mac) -> MachineLimits {
        let quarter = mac.memory / 4;
        MachineLimits {
            cpus: self.cpus.unwrap_or(mac.cores / 2).max(1),
            // In whole mebibytes, as the framework wants it.
            memory: self.memory.unwrap_or(quarter - quarter % MIB),
            disk: self.disk.unwrap_or(DEFAULT_DISK),
            time_limit: self.time_limit.unwrap_or(DEFAULT_TIME),
        }
    }

    /// Checks what can be known without a Mac.
    pub fn check(&self) -> Result<(), Invalid> {
        let invalid = |field, why: String, next: String| Err(Invalid { field, why, next });
        if self.cpus == Some(0) {
            return invalid(
                "cpus",
                "a machine cannot work without a processor core".to_owned(),
                "Give it 1 or more.".to_owned(),
            );
        }
        for (field, size, least, most) in [
            ("memory", self.memory, LEAST_MEMORY, u64::MAX),
            ("disk", self.disk, LEAST_DISK, MOST_DISK),
        ] {
            let Some(size) = size else { continue };
            if size < least {
                return invalid(
                    field,
                    format!("{} is too little", size_in_words(size)),
                    format!("Give it {} or more.", size_in_words(least)),
                );
            }
            if size > most {
                return invalid(
                    field,
                    format!("{} is too much", size_in_words(size)),
                    format!("Give it {} or less.", size_in_words(most)),
                );
            }
            if size % MIB != 0 {
                return invalid(
                    field,
                    "it is not a whole number of megabytes".to_owned(),
                    "Write it like `8GB` or `6144MB`.".to_owned(),
                );
            }
        }
        match self.time_limit {
            Some(limit) if !(LEAST_TIME..=MOST_TIME).contains(&limit) => invalid(
                "time_limit",
                format!("a job cannot be given {}", duration_in_words(limit)),
                "Give it between 1 minute and 5 days, which is the longest that GitHub lets a job \
                 run."
                    .to_owned(),
            ),
            _ => Ok(()),
        }
    }

    /// Checks the rest: that this Mac has as much, and that a machine fits in what the working ones may
    /// have together (LNX-4).
    pub fn check_on(&self, mac: Mac) -> Result<(), Invalid> {
        self.check()?;
        let MachineLimits { cpus, memory, .. } = self.limits(mac);
        if cpus > mac.cores {
            return Err(Invalid {
                field: "cpus",
                why: format!("this Mac has {} processor cores", mac.cores),
                next: format!("Give it {} or fewer.", mac.cores),
            });
        }
        let most = mac.memory_for_linux();
        if memory <= most {
            return Ok(());
        }
        Err(Invalid {
            field: "memory",
            why: format!(
                "Linux runners may use {} of this Mac's {} of memory, and it would get {}",
                size_in_words(most),
                size_in_words(mac.memory),
                size_in_words(memory),
            ),
            next: format!("Give it {} or less.", size_in_words(most)),
        })
    }
}

impl Mac {
    /// What the Linux runners that run a job may have together, in bytes (LNX-4).
    pub fn memory_for_linux(self) -> u64 {
        self.memory / 2
    }

    /// Whether a machine has room for a job beside those that run one. `working` is what they have, in
    /// bytes (LNX-8).
    pub fn has_room(self, working: u64, memory: u64) -> bool {
        working.saturating_add(memory) <= self.memory_for_linux()
    }
}

/// A size as it can be typed, in the largest unit that leaves a whole number, or nearly that.
pub fn size_in_words(size: u64) -> String {
    match size {
        size if size % GIB == 0 && size > 0 => format!("{}GB", size / GIB),
        size => format!("{}MB", size / MIB),
    }
}

/// Reads a size such as `8GB` or `6144MB`.
pub fn parse_size(field: &'static str, text: &str) -> Result<u64, Invalid> {
    let number = text.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let unit = match text[number.len()..].to_ascii_uppercase().as_str() {
        "G" | "GB" | "GIB" => Some(GIB),
        "M" | "MB" | "MIB" => Some(MIB),
        _ => None,
    };
    let number = number.trim_end();
    let digits = !number.is_empty() && number.bytes().all(|c| c.is_ascii_digit());
    let size = unit
        .filter(|_| digits)
        .and_then(|unit| number.parse::<u64>().ok()?.checked_mul(unit));
    size.ok_or_else(|| Invalid {
        field,
        why: format!("{text:?} is not a size"),
        next: "Write it like `8GB` or `6144MB`.".to_owned(),
    })
}

/// The account that Fartlek makes for a Linux runner, and that no other runner can use (LNX-2).
pub fn own_account(name: &RunnerName) -> Result<AccountName, Invalid> {
    if name.as_str().len() > LONGEST_NAME {
        return Err(Invalid {
            field: "name",
            why: format!(
                "the name of a Linux runner has at most {LONGEST_NAME} characters, because each of \
                 its machines adds some for GitHub"
            ),
            next: "Choose a shorter one.".to_owned(),
        });
    }
    AccountName::parse(&format!("linux-{name}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Target;
    use crate::runner::Identity;

    const MAC: Mac = Mac {
        cores: 12,
        memory: 24 * GIB,
    };

    #[test]
    fn lnx_3_what_nobody_said_depends_on_the_mac() {
        let limits = Machine::default().limits(MAC);
        let expected = MachineLimits {
            cpus: 6,
            memory: 6 * GIB,
            disk: 60 * GIB,
            time_limit: Duration::from_secs(24 * 60 * 60),
        };
        assert_eq!(limits, expected);
        let own = Machine {
            cpus: Some(2),
            time_limit: Some(Duration::from_secs(3600)),
            ..Machine::default()
        };
        let expected = MachineLimits {
            cpus: 2,
            time_limit: Duration::from_secs(3600),
            ..expected
        };
        assert_eq!(own.limits(MAC), expected);
        let small = Mac {
            cores: 1,
            memory: 8 * GIB + 1,
        };
        let limits = Machine::default().limits(small);
        assert_eq!((limits.cpus, limits.memory), (1, 2 * GIB));
    }

    #[test]
    fn lnx_3_what_makes_no_machine_is_refused() {
        let none = Machine::default();
        for (machine, field) in [
            (
                Machine {
                    cpus: Some(0),
                    ..none
                },
                "cpus",
            ),
            (
                Machine {
                    cpus: Some(13),
                    ..none
                },
                "cpus",
            ),
            (
                Machine {
                    memory: Some(GIB),
                    ..none
                },
                "memory",
            ),
            (
                Machine {
                    memory: Some(4 * GIB + 1),
                    ..none
                },
                "memory",
            ),
            (
                Machine {
                    disk: Some(GIB),
                    ..none
                },
                "disk",
            ),
            (
                Machine {
                    disk: Some(5000 * GIB),
                    ..none
                },
                "disk",
            ),
            (
                Machine {
                    time_limit: Some(Duration::ZERO),
                    ..none
                },
                "time_limit",
            ),
            (
                Machine {
                    time_limit: Some(Duration::MAX),
                    ..none
                },
                "time_limit",
            ),
        ] {
            assert_eq!(machine.check_on(MAC).unwrap_err().field, field);
        }
        assert_eq!(none.check_on(MAC), Ok(()));
    }

    #[test]
    fn lnx_4_none_gets_more_than_half_of_the_memory() {
        let wants = |memory| Machine {
            memory: Some(memory),
            ..Machine::default()
        };
        assert_eq!(wants(12 * GIB).check_on(MAC), Ok(()));
        let refused = wants(13 * GIB).check_on(MAC).unwrap_err();
        assert_eq!(refused.field, "memory");
        assert!(
            refused.why.contains("12GB of this Mac's 24GB"),
            "{}",
            refused.why
        );
        assert!(refused.next.contains("12GB or less"), "{}", refused.next);
    }

    #[test]
    fn lnx_4_lnx_8_the_working_ones_have_half_of_the_memory_together() {
        for (working, memory, has_room) in
            [(0, 12, true), (6, 6, true), (6, 7, false), (12, 2, false)]
        {
            assert_eq!(
                MAC.has_room(working * GIB, memory * GIB),
                has_room,
                "{working} {memory}"
            );
        }
        assert!(!MAC.has_room(u64::MAX, GIB));
    }

    #[test]
    fn lnx_3_a_size_is_read_as_it_is_written() {
        for (text, size) in [
            ("8GB", 8 * GIB),
            ("8g", 8 * GIB),
            ("6144 MB", 6 * GIB),
            ("2500MiB", 2500 * MIB),
        ] {
            assert_eq!(parse_size("memory", text), Ok(size), "{text}");
            assert_eq!(parse_size("memory", &size_in_words(size)), Ok(size));
        }
        for text in [
            "",
            "8",
            "GB",
            "-1GB",
            "1.5GB",
            "99999999999999GB",
            "8 TB",
            "8é",
        ] {
            assert!(parse_size("memory", text).is_err(), "{text}");
        }
    }

    #[test]
    fn lnx_60_only_a_linux_runner_can_be_for_x64_and_it_is_for_arm64_unless_it_says_so() {
        let name = RunnerName::parse("scan").unwrap();
        let target = Target::parse("pretend-person/app").unwrap();
        let linux = Identity::new_linux(name.clone(), target.clone(), None, None).unwrap();
        assert_eq!(linux.arch(), Some(Arch::Arm64));
        let x64 = linux.for_arch(Arch::X64).unwrap();
        assert_eq!(x64.arch(), Some(Arch::X64));

        let account = AccountName::parse("ci").unwrap();
        let other = Identity::new(name, target, account, None, None).unwrap();
        assert_eq!(other.arch(), None);
        for arch in Arch::ALL {
            assert_eq!(other.clone().for_arch(arch).unwrap_err().field, "arch");
            assert_eq!(Arch::parse(arch.name()), Ok(arch));
        }
        assert!(
            Arch::X64
                .check_on(false)
                .unwrap_err()
                .next
                .contains("softwareupdate")
        );
        assert_eq!(Arch::X64.check_on(true), Ok(()));
        assert_eq!(Arch::Arm64.check_on(false), Ok(()));
        for text in ["", "X64", "amd64", "intel"] {
            assert_eq!(Arch::parse(text).unwrap_err().field, "arch", "{text}");
        }
    }

    #[test]
    fn lnx_2_lnx_16_a_linux_runner_has_an_account_of_its_own_and_a_short_name() {
        let name = |length| RunnerName::parse(&"a".repeat(length)).unwrap();
        let account = own_account(&RunnerName::parse("scan").unwrap()).unwrap();
        assert_eq!(account.as_str(), "linux-scan");
        assert!(own_account(&name(55)).is_ok());
        assert_eq!(own_account(&name(56)).unwrap_err().field, "name");
    }
}
