//! The packages that GitHub publishes its runner in: which one a machine needs, which checksum
//! GitHub published for it, and which versions are worth keeping (RUN-10 to RUN-13).

use std::fmt;

/// A kind of machine that GitHub publishes its runner for, and that Fartlek runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MachineKind {
    /// A Mac with Apple silicon.
    MacArm64,
    /// A Mac with an Intel processor.
    MacX64,
    LinuxArm64,
    LinuxX64,
}

impl MachineKind {
    pub const ALL: [Self; 4] = [
        Self::MacArm64,
        Self::MacX64,
        Self::LinuxArm64,
        Self::LinuxX64,
    ];

    /// GitHub's name for it, in the names of packages and in the notes of a release.
    pub const fn name(self) -> &'static str {
        match self {
            Self::MacArm64 => "osx-arm64",
            Self::MacX64 => "osx-x64",
            Self::LinuxArm64 => "linux-arm64",
            Self::LinuxX64 => "linux-x64",
        }
    }
}

/// A version of GitHub's runner, such as 2.339.0. The newer one is the greater one.
///
/// Its text names a directory and is part of an address, so [`parse`](Self::parse) accepts
/// nothing but three numbers, written in the one way that `Display` writes them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RunnerVersion([u32; 3]);

impl RunnerVersion {
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('.').map(|part| part.parse().ok());
        let version = Self([parts.next()??, parts.next()??, parts.next()??]);
        // Also refuses a fourth part, `+1` and `01`.
        (version.to_string() == text).then_some(version)
    }

    /// Reads the tag of a release, such as `v2.339.0`.
    pub fn from_tag(tag: &str) -> Option<Self> {
        Self::parse(tag.strip_prefix('v')?)
    }

    pub fn tag(self) -> String {
        format!("v{self}")
    }

    /// The name of the file that holds this version for a kind of machine.
    pub fn package(self, kind: MachineKind) -> String {
        format!("actions-runner-{}-{self}.tar.gz", kind.name())
    }
}

impl fmt::Display for RunnerVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self([major, minor, patch]) = self;
        write!(f, "{major}.{minor}.{patch}")
    }
}

/// The SHA-256 of a file.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Sha256(pub [u8; 32]);

impl Sha256 {
    /// Reads 64 hexadecimal digits.
    pub fn parse(text: &str) -> Option<Self> {
        let digits: Vec<u8> = text
            .chars()
            .map(|c| Some(c.to_digit(16)? as u8))
            .collect::<Option<_>>()?;
        if digits.len() != 64 {
            return None;
        }
        let mut bytes = [0; 32];
        for (byte, pair) in bytes.iter_mut().zip(digits.chunks(2)) {
            *byte = pair[0] << 4 | pair[1];
        }
        Some(Self(bytes))
    }
}

impl fmt::Display for Sha256 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for Sha256 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// Why a release has no checksum that a package can be held to. Completes "because …".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoChecksum {
    Missing,
    /// There is one, but it is not a SHA-256.
    Unreadable,
    /// There is more than one, so it is not clear which counts.
    Several,
    /// The release's notes and its list of files each have one, and they differ.
    Disagree,
}

impl fmt::Display for NoChecksum {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Missing => "GitHub published no checksum for it",
            Self::Unreadable => "the checksum that GitHub published for it makes no sense",
            Self::Several => "GitHub published more than one checksum for it",
            Self::Disagree => "GitHub published two checksums for it that differ",
        })
    }
}

/// Finds the checksum that GitHub published for one package (RUN-11).
///
/// `notes` are the release's own, which have it between two markers. `digest` is what the list
/// of the release's files says, such as `sha256:` and 64 digits. The notes always have to have
/// it. If there is a digest too, it has to be the same.
pub fn published_checksum(
    notes: &str,
    digest: Option<&str>,
    kind: MachineKind,
) -> Result<Sha256, NoChecksum> {
    let kind = kind.name();
    let (begin, end) = (
        format!("<!-- BEGIN SHA {kind} -->"),
        format!("<!-- END SHA {kind} -->"),
    );
    // The notes also list the titles of changes, which anyone can propose. So a second marker
    // is not passed over: it may be somebody's attempt to put another checksum first.
    let mut parts = notes.split(&*begin).skip(1);
    let after = parts.next().ok_or(NoChecksum::Missing)?;
    if parts.next().is_some() {
        return Err(NoChecksum::Several);
    }
    let (text, _) = after.split_once(&*end).ok_or(NoChecksum::Unreadable)?;
    let text = text.trim();
    if text.is_empty() {
        return Err(NoChecksum::Missing);
    }
    let checksum = Sha256::parse(text).ok_or(NoChecksum::Unreadable)?;
    if let Some(digest) = digest {
        let digest = digest.strip_prefix("sha256:").and_then(Sha256::parse);
        if digest.ok_or(NoChecksum::Unreadable)? != checksum {
            return Err(NoChecksum::Disagree);
        }
    }
    Ok(checksum)
}

/// How many versions are kept (RUN-13).
const KEPT: usize = 2;

/// Which of these versions are not worth keeping: all but the newest two.
pub fn outdated(mut versions: Vec<RunnerVersion>) -> Vec<RunnerVersion> {
    versions.sort_unstable();
    versions.dedup();
    versions.truncate(versions.len().saturating_sub(KEPT));
    versions
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAC: MachineKind = MachineKind::MacArm64;

    fn version(text: &str) -> RunnerVersion {
        RunnerVersion::parse(text).unwrap()
    }

    /// As the notes of a real release have it.
    fn line(kind: MachineKind, checksum: &str) -> String {
        let name = kind.name();
        format!(
            "- actions-runner-{name}-2.339.0.tar.gz <!-- BEGIN SHA {name} -->{checksum}<!-- END SHA {name} -->\n"
        )
    }

    #[test]
    fn run_10_a_version_is_three_numbers_and_nothing_else() {
        assert_eq!(
            RunnerVersion::from_tag("v2.339.0"),
            Some(version("2.339.0"))
        );
        assert_eq!(version("2.339.0").tag(), "v2.339.0");
        for wrong in [
            "",
            "2",
            "2.339",
            "2.339.0.1",
            "2.339.",
            "v2.339.0",
            "02.339.0",
            "+2.339.0",
            "2.339.0-rc1",
            "2.339.4294967296",
            "../2.339.0",
            "2.339.0/",
            " 2.339.0",
        ] {
            assert_eq!(RunnerVersion::parse(wrong), None, "{wrong:?}");
        }
        assert_eq!(RunnerVersion::from_tag("2.339.0"), None);
    }

    #[test]
    fn run_10_each_kind_of_machine_has_its_package() {
        let names = MachineKind::ALL.map(|kind| version("2.339.0").package(kind));
        assert_eq!(
            names,
            [
                "actions-runner-osx-arm64-2.339.0.tar.gz",
                "actions-runner-osx-x64-2.339.0.tar.gz",
                "actions-runner-linux-arm64-2.339.0.tar.gz",
                "actions-runner-linux-x64-2.339.0.tar.gz",
            ]
        );
    }

    #[test]
    fn run_11_the_checksum_is_the_one_between_this_machine_s_markers() {
        let (ours, theirs) = ("0a".repeat(32), "0b".repeat(32));
        let notes = line(MachineKind::MacX64, &theirs) + &line(MAC, &ours);
        let expected = Sha256::parse(&ours);
        assert_eq!(expected.unwrap().to_string(), ours);
        assert_eq!(published_checksum(&notes, None, MAC).ok(), expected);
        let digest = format!("sha256:{ours}");
        let both = published_checksum(&notes, Some(&digest), MAC);
        assert_eq!(both.ok(), expected);
    }

    #[test]
    fn run_11_without_one_clear_checksum_there_is_none() {
        let checksum = "0a".repeat(32);
        let digest = format!("sha256:{checksum}");
        let found =
            |notes: &str, digest: Option<&str>| published_checksum(notes, digest, MAC).unwrap_err();
        // The digest alone is not enough.
        assert_eq!(found("", Some(&digest)), NoChecksum::Missing);
        assert_eq!(found(&line(MAC, " "), None), NoChecksum::Missing);
        let theirs = line(MachineKind::MacX64, &checksum);
        assert_eq!(found(&theirs, None), NoChecksum::Missing);

        let long = format!("{checksum}0a");
        for wrong in ["<OSX_ARM64_SHA>", &checksum[1..], &long, &"é".repeat(32)] {
            assert_eq!(found(&line(MAC, wrong), None), NoChecksum::Unreadable);
        }
        let open = format!("<!-- BEGIN SHA osx-arm64 -->{checksum}");
        assert_eq!(found(&open, None), NoChecksum::Unreadable);

        let notes = line(MAC, &checksum);
        assert_eq!(found(&notes.repeat(2), None), NoChecksum::Several);
        for wrong in ["", &*checksum, "sha512:00"] {
            assert_eq!(found(&notes, Some(wrong)), NoChecksum::Unreadable);
        }
        let other = format!("sha256:{}", "0b".repeat(32));
        assert_eq!(found(&notes, Some(&other)), NoChecksum::Disagree);
    }

    #[test]
    fn run_13_the_two_newest_are_kept_by_number_and_not_by_text() {
        let versions = |texts: &[&str]| texts.iter().map(|text| version(text)).collect();
        let outdated = |texts| outdated(versions(texts));
        assert_eq!(
            outdated(&["2.100.0", "2.99.1", "2.9.0", "2.99.0"]),
            versions(&["2.9.0", "2.99.0"])
        );
        assert_eq!(outdated(&["2.9.0", "2.10.0"]), []);
        assert_eq!(outdated(&[]), []);
    }
}
