//! Whether what Linux runners start from is recent (LNX-45).

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::{About, Finding, Report};
use crate::name::some_of;
use crate::runner::{Arch, RunnerName};

/// A new image is made each week (LNX-40), so an older one than this has missed a few.
const OLD: Duration = Duration::from_secs(30 * 24 * 60 * 60);

#[derive(Clone, Debug)]
pub struct Facts<'a> {
    /// Which of the two images it is about (LNX-65).
    pub arch: Arch,
    /// The Linux runners for that. Without one, nobody needs an image.
    pub runners: Vec<&'a RunnerName>,
    /// The version of the image that the next machine starts from. Without one they are blocked, and
    /// that is said there.
    pub image: Option<u64>,
    /// Why there is no newer one, as far as is known. It completes "because …".
    pub trouble: Option<String>,
    pub now: SystemTime,
}

pub fn judge(facts: &Facts<'_>) -> Report {
    let mut report = Report::default();
    let built = facts.image.and_then(built_at);
    let age = built.and_then(|built| facts.now.duration_since(built).ok());
    let Some(age) = age.filter(|age| *age > OLD && !facts.runners.is_empty()) else {
        return report;
    };
    let names: Vec<_> = facts.runners.iter().map(|name| name.as_str()).collect();
    let next = match &facts.trouble {
        Some(why) => format!(
            "The daemon could not get a newer one, because {why}. It tries again by itself. Make sure \
             that this Mac can reach github.com. If it can, install the newest version of Fartlek."
        ),
        None => "The daemon looks for a newer one every hour and found none. Install the newest \
                 version of Fartlek, and report it if that does not help."
            .to_owned(),
    };
    report.findings.push(Finding {
        rule: "LNX-45",
        about: (facts.runners.iter())
            .map(|name| About::Runner((*name).clone()))
            .collect(),
        what: format!(
            "The image that Linux machines {}start from is {} days old.",
            match facts.arch {
                Arch::Arm64 => "",
                Arch::X64 => "for x64 ",
            },
            age.as_secs() / (24 * 60 * 60)
        ),
        why: format!(
            "It lacks the security updates since then, and GitHub stops giving jobs to a runner that is \
             too old. That concerns {}.",
            some_of(&names)
        ),
        next,
        command: None,
        accept: None,
    });
    report
}

/// When an image was built. Its version is that moment in UTC, such as 20270101143000.
fn built_at(version: u64) -> Option<SystemTime> {
    let part = |below: u64, size: u64| version / below % size;
    let (year, month, day) = (
        version / 10_000_000_000,
        part(100_000_000, 100),
        part(1_000_000, 100),
    );
    let (hour, minute, second) = (part(10_000, 100), part(100, 100), part(1, 100));
    let is_date = (1970..10_000).contains(&year) && (1..=12).contains(&month);
    if !is_date || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    // Years that begin in March have the leap day at their end.
    let (year, month) = if month > 2 {
        (year, month - 3)
    } else {
        (year - 1, month + 9)
    };
    let days = year * 365 + year / 4 - year / 100 + year / 400 + (month * 153 + 2) / 5 + day - 1;
    // From 1 March of the year 0 to 1 January 1970.
    let days = days.checked_sub(719_468)?;
    Some(UNIX_EPOCH + Duration::from_secs(((days * 24 + hour) * 60 + minute) * 60 + second))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(seconds: u64) -> Option<SystemTime> {
        Some(UNIX_EPOCH + Duration::from_secs(seconds))
    }

    #[test]
    fn lnx_45_a_version_says_when_the_image_was_built() {
        assert_eq!(built_at(19_700_101_000_000), at(0));
        assert_eq!(built_at(20_000_229_120_000), at(951_825_600));
        assert_eq!(built_at(20_270_101_143_000), at(1_798_813_800));
        for no_date in [
            0,
            7,
            20_271_301_000_000,
            20_270_100_000_000,
            20_270_101_240_000,
            u64::MAX,
        ] {
            assert_eq!(built_at(no_date), None, "{no_date}");
        }
    }

    #[test]
    fn lnx_45_an_image_of_more_than_30_days_is_a_finding_while_a_runner_needs_it() {
        let scan = RunnerName::parse("scan").unwrap();
        let built = built_at(20_270_101_143_000).unwrap();
        let facts = |days: u64| Facts {
            arch: Arch::Arm64,
            runners: vec![&scan],
            image: Some(20_270_101_143_000),
            trouble: None,
            now: built + Duration::from_secs(days * 24 * 60 * 60),
        };
        assert_eq!(judge(&facts(30)), Report::default());
        let found = judge(&facts(31)).findings;
        assert_eq!(found.len(), 1);
        assert!(found[0].what.contains("31 days old"), "{found:?}");
        assert!(found[0].next.contains("found none"), "{found:?}");

        let arch = Arch::X64;
        let found = judge(&Facts { arch, ..facts(31) }).findings;
        assert!(
            found[0].what.contains("machines for x64 start"),
            "{found:?}"
        );

        let trouble = Some("github.com did not answer".to_owned());
        let found = judge(&Facts {
            trouble,
            ..facts(31)
        })
        .findings;
        assert!(
            found[0]
                .next
                .contains("because github.com did not answer. It"),
            "{found:?}"
        );

        for nothing_to_say in [
            Facts {
                runners: vec![],
                ..facts(31)
            },
            Facts {
                image: None,
                ..facts(31)
            },
            Facts {
                now: UNIX_EPOCH,
                ..facts(31)
            },
        ] {
            assert_eq!(judge(&nothing_to_say), Report::default());
        }
    }
}
