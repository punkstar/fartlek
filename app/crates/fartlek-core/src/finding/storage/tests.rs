use super::*;
use crate::storage::{Marker, StorageId, StorageRecord};

fn root() -> StorageRoot {
    StorageRoot::parse("/Volumes/Data/fartlek").unwrap()
}

fn volume() -> Volume {
    Volume {
        id: "5E1F".to_owned(),
        mounted_at: "/Volumes/Data".into(),
        filesystem: "apfs".to_owned(),
        is_network: false,
        ignores_ownership: false,
    }
}

/// A machine on which all is well.
fn healthy(root: &StorageRoot) -> Facts<'_> {
    Facts {
        root,
        machine: MachineKind::MacArm64,
        available: Ok(()),
        volume: Ok(volume()),
        mounts_by_itself: Ok(true),
        needs_unlocking: Ok(false),
        free: Ok(412_000_000_000),
        daemon: Ok(Access::Works),
        accounts: vec![],
    }
}

const CHECKS: [&str; 6] = ["STO-30", "STO-31", "STO-32", "STO-33", "STO-34", "STO-35"];

/// The rules of the checks that ended like this.
fn that(checks: &[Check], outcome: Outcome) -> Vec<&'static str> {
    let such = checks.iter().filter(|check| check.outcome() == outcome);
    such.map(|check| check.rule).collect()
}

/// The one finding there is. All other checks passed.
fn only_finding(facts: &Facts<'_>, rule: &str) -> Finding {
    let checks = judge(facts);
    assert_eq!(that(&checks, Outcome::Failed), [rule]);
    assert_eq!(that(&checks, Outcome::NotChecked), [""; 0]);
    let mut found = checks.into_iter().flat_map(|check| check.report.findings);
    let finding = found.next().unwrap();
    assert_eq!((finding.rule, found.next()), (rule, None));
    for text in [&finding.what, &finding.why, &finding.next] {
        assert!(text.ends_with('.'), "{text}");
    }
    finding
}

#[test]
fn sto_30_to_sto_35_a_machine_on_which_all_is_well_passes_every_check() {
    let root = root();
    let checks = judge(&healthy(&root));
    assert_eq!(that(&checks, Outcome::Passed), CHECKS);
    let answers: Vec<_> = checks.iter().map(|check| &*check.answer).collect();
    assert_eq!(answers, ["yes", "yes", "yes", "yes", "412 GB", "yes"]);
    let spec = include_str!("../../../../../../specs/storage/spec.md");
    let in_spec = spec
        .lines()
        .filter_map(|line| line.strip_prefix("- **STO-3"));
    // `STO-3` is a rule of its own.
    let in_spec = in_spec.filter(|line| !line.starts_with('*'));
    let in_spec: Vec<_> = in_spec.map(|line| format!("STO-3{}", &line[..1])).collect();
    assert_eq!(in_spec, CHECKS);
}

/// Nothing is said about a volume that is not there, and nothing is taken for fine.
#[test]
fn sto_30_a_storage_root_that_is_not_there_is_found_and_the_rest_is_not_checked() {
    let root = root();
    let record = StorageRecord {
        id: StorageId::new(1),
        root: root.clone(),
        volume: "5E1F".to_owned(),
    };
    let gone = record.availability(&Marker::Absent).unwrap_err();
    let checks = judge(&Facts::unavailable(&root, MachineKind::MacArm64, gone));
    assert_eq!(that(&checks, Outcome::Failed), ["STO-30"]);
    assert_eq!(that(&checks, Outcome::NotChecked), CHECKS[1..]);
    let finding = &checks[0].report.findings[0];
    assert!(
        finding.what.contains("/Volumes/Data/fartlek"),
        "{finding:?}"
    );
    assert!(finding.what.starts_with("Fartlek's"), "{finding:?}");
    assert!(finding.next.contains("connect that volume"), "{finding:?}");
    assert_eq!(finding.about, [About::Storage(root.path().to_owned())]);
}

#[test]
fn sto_31_acc_43_a_volume_that_does_not_keep_ownership_is_found() {
    let root = root();
    for filesystem in ["apfs", "exfat"] {
        for machine in MachineKind::ALL {
            let facts = Facts {
                machine,
                volume: Ok(Volume {
                    ignores_ownership: true,
                    filesystem: filesystem.to_owned(),
                    ..volume()
                }),
                ..healthy(&root)
            };
            let finding = only_finding(&facts, "STO-31");
            assert!(finding.what.contains("/Volumes/Data"), "{finding:?}");
            assert!(finding.why.contains("Every account"), "{finding:?}");
            let is_mac = matches!(machine, MachineKind::MacArm64 | MachineKind::MacX64);
            let says_how = finding.next.contains("enableOwnership /Volumes/Data`");
            assert_eq!(says_how, is_mac && filesystem == "apfs", "{finding:?}");
        }
    }
}

#[test]
fn sto_32_a_volume_that_waits_for_somebody_to_sign_in_is_found() {
    let root = root();
    let facts = Facts {
        mounts_by_itself: Ok(false),
        ..healthy(&root)
    };
    let finding = only_finding(&facts, "STO-32");
    let command = "`sudo defaults write /Library/Preferences/SystemConfiguration/autodiskmount \
                   AutomountDisksWithoutUserLogin -bool true`";
    assert!(finding.next.contains(command), "{finding:?}");
    assert!(finding.next.contains("every external disk"), "{finding:?}");
    let on_linux = Facts {
        machine: MachineKind::LinuxX64,
        ..facts
    };
    let finding = only_finding(&on_linux, "STO-32");
    assert!(!finding.next.contains("defaults"), "{finding:?}");
}

#[test]
fn sto_33_whoever_cannot_read_and_write_is_named() {
    let root = root();
    let refusals = [
        (Access::RefusedByPrivacy, "privacy protection"),
        (
            Access::Refused("Read-only file system".to_owned()),
            "Read-only",
        ),
    ];
    let [ci, builds] = ["ci", "builds"].map(|name| AccountName::parse(name).unwrap());
    let [web, api] = ["web", "api"].map(|name| RunnerName::parse(name).unwrap());
    for (access, says) in refusals {
        let facts = Facts {
            daemon: Ok(access.clone()),
            ..healthy(&root)
        };
        let finding = only_finding(&facts, "STO-33");
        assert!(finding.what.starts_with("The daemon"), "{finding:?}");
        assert!(finding.why.contains(says), "{finding:?}");
        let names_it = finding.next.contains("Full Disk Access")
            && finding.next.contains(privacy::PROGRAM_ON_A_MAC);
        assert_eq!(names_it, access == Access::RefusedByPrivacy, "{finding:?}");

        let facts = Facts {
            accounts: vec![
                AccountAccess {
                    account: &builds,
                    runners: vec![&api],
                    access: Ok(Access::Works),
                },
                AccountAccess {
                    account: &ci,
                    runners: vec![&web],
                    access: Ok(access),
                },
            ],
            ..healthy(&root)
        };
        let finding = only_finding(&facts, "STO-33");
        assert!(finding.what.contains("`ci`"), "{finding:?}");
        assert!(finding.why.contains(says), "{finding:?}");
        assert!(finding.why.contains("`web`"), "{finding:?}");
        let about = [About::Account(ci.clone()), About::Runner(web.clone())];
        assert_eq!(finding.about, about);
    }
    // One that nobody knows about is not fine because the others are.
    let facts = Facts {
        accounts: vec![AccountAccess {
            account: &ci,
            runners: vec![&web],
            access: Err("Nobody said.".to_owned()),
        }],
        ..healthy(&root)
    };
    let checks = judge(&facts);
    assert_eq!(that(&checks, Outcome::NotChecked), ["STO-33"]);
    assert_eq!(checks[3].answer, "not checked");
}

#[test]
fn sto_34_less_than_20_gb_is_too_little() {
    let root = root();
    let spec = include_str!("../../../../../../specs/storage/spec.md");
    assert!(spec.contains(&format!("{} by default", short_size(LEAST_FREE))));
    let with = |free| Facts {
        free: Ok(free),
        ..healthy(&root)
    };
    assert_eq!(that(&judge(&with(LEAST_FREE)), Outcome::Failed), [""; 0]);
    for free in [0, 3_100_000_000, LEAST_FREE - 1] {
        let finding = only_finding(&with(free), "STO-34");
        assert!(finding.what.contains(&short_size(free)), "{finding:?}");
    }
}

#[test]
fn sto_35_a_volume_that_a_person_has_to_unlock_is_found() {
    let root = root();
    let facts = Facts {
        needs_unlocking: Ok(true),
        ..healthy(&root)
    };
    let finding = only_finding(&facts, "STO-35");
    assert!(finding.what.contains("encrypted"), "{finding:?}");
    assert!(finding.next.contains("not encrypted"), "{finding:?}");
    assert!(!finding.next.contains("fdesetup"), "{finding:?}");
    // The Mac's own disk is mounted in one of these places.
    for own in ["/", "/System/Volumes/Data"] {
        let facts = Facts {
            volume: Ok(Volume {
                mounted_at: own.into(),
                ..volume()
            }),
            ..facts.clone()
        };
        let finding = only_finding(&facts, "STO-35");
        let command = "`sudo fdesetup authrestart`";
        assert!(finding.next.contains(command), "{finding:?}");
    }
}

/// A real system may not say.
#[test]
fn sto_31_to_sto_35_acc_43_what_nobody_could_find_out_is_not_fine() {
    fn no<T>() -> Answer<T> {
        Err("Nobody said.".to_owned())
    }
    let root = root();
    let facts = Facts {
        volume: no(),
        mounts_by_itself: no(),
        needs_unlocking: no(),
        free: no(),
        daemon: no(),
        ..healthy(&root)
    };
    let checks = judge(&facts);
    assert_eq!(that(&checks, Outcome::Passed), ["STO-30"]);
    assert_eq!(that(&checks, Outcome::NotChecked), CHECKS[1..]);
    let unchecked = checks.iter().flat_map(|check| &check.report.unchecked);
    let rules: Vec<_> = unchecked.flat_map(|unchecked| &unchecked.rules).collect();
    assert!(rules.contains(&&"ACC-43"), "{rules:?}");
}
