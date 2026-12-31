use fartlek_core::finding::About;
use fartlek_core::finding::storage::Outcome;
use fartlek_core::runner::Run;
use fartlek_core::storage::{Access, Volume};
use fartlek_platform::fake::{Call, Condition};

use super::*;
use crate::adding::tests::{Daemon, Machine};
use crate::removing::tests::machine_with_runner;

impl Machine {
    pub fn checks(&self, daemon: &Daemon) -> Checks {
        Checks {
            storage: daemon.storage.clone(),
            platform: self.fake.platform(),
            hub: daemon.operations.hub().clone(),
        }
    }

    /// The rules of the checks that ended like this.
    async fn that(&self, daemon: &Daemon, outcome: Outcome) -> Vec<&'static str> {
        let checks = self.checks(daemon).look().await.unwrap();
        let such = checks.iter().filter(|check| check.outcome() == outcome);
        such.map(|check| check.rule).collect()
    }
}

/// Each is told of a machine on which it is so and of one on which it is not, and `doctor` hears of the
/// same through the findings.
#[tokio::test]
async fn sto_31_to_sto_35_acc_43_each_check_fails_when_its_condition_does() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    let well = Condition::default;
    let refused = |who: Option<&str>| Condition {
        refused: [(who.map(str::to_owned), Access::RefusedByPrivacy)].into(),
        ..well()
    };
    for (rule, condition) in [
        (
            "STO-32",
            Condition {
                mounts_by_itself: false,
                ..well()
            },
        ),
        ("STO-33", refused(None)),
        ("STO-33", refused(Some("ci"))),
        ("STO-34", Condition { free: 1, ..well() }),
        (
            "STO-35",
            Condition {
                needs_unlocking: true,
                ..well()
            },
        ),
    ] {
        machine.fake.set_condition(condition);
        assert_eq!(machine.that(&daemon, Outcome::Failed).await, [rule]);
        assert_eq!(machine.rules(&daemon).await, [rule]);
        machine.fake.set_condition(well());
        assert_eq!(machine.that(&daemon, Outcome::Passed).await.len(), 6);
        assert_eq!(machine.rules(&daemon).await, [""; 0]);
    }
    let volume = |ignores_ownership| Volume {
        // The one that the home of `ci` is on.
        id: "pretend-disk".to_owned(),
        mounted_at: machine.data(),
        filesystem: "apfs".to_owned(),
        is_network: false,
        ignores_ownership,
    };
    machine.fake.put_volume(volume(true));
    assert_eq!(machine.rules(&daemon).await, ["STO-31"]);
    machine.fake.put_volume(volume(false));
    assert_eq!(machine.rules(&daemon).await, [""; 0]);
}

#[tokio::test]
async fn sto_30_without_the_storage_root_one_check_fails_and_the_rest_cannot_be_made() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    machine.unplug();
    let files = machine.everything();
    assert_eq!(machine.that(&daemon, Outcome::Failed).await, ["STO-30"]);
    assert_eq!(machine.that(&daemon, Outcome::NotChecked).await.len(), 5);
    let report = machine.look(&daemon).await;
    assert_eq!(report.findings[0].rule, "STO-30");
    let path = machine.data();
    assert_eq!(report.findings[0].about, [About::Storage(path)]);
    // It is said once, and not for each of them.
    let [rest] = &report.unchecked[..] else {
        panic!("{:?}", report.unchecked);
    };
    let rules = [
        "ACC-28", "STO-31", "ACC-43", "STO-32", "STO-33", "STO-34", "STO-35", "RUN-46",
    ];
    assert_eq!(rest.rules, rules);
    assert_eq!(machine.everything(), files);
    machine.plug_in();
    assert_eq!(machine.rules(&daemon).await, [""; 0]);
}

/// A real system may not say, and Fartlek may not know how to ask it.
#[tokio::test]
async fn sto_31_to_sto_35_a_system_that_does_not_answer_is_no_clean_bill() {
    let (machine, daemon) = machine_with_runner(Run::Running).await;
    for (call, rules) in [
        (Call::HoldingVolume, &["STO-31", "ACC-43"][..]),
        (Call::MountsByItself, &["STO-32"]),
        (Call::Access, &["STO-33"]),
        (Call::FreeSpace, &["STO-34"]),
        (Call::NeedsUnlocking, &["STO-35"]),
    ] {
        machine.fake.fail_always(call);
        let report = machine.look(&daemon).await;
        assert_eq!(report.findings, [], "{call:?}");
        assert!(!report.unchecked.is_empty(), "{call:?}");
        for unchecked in &report.unchecked {
            // Of the home of `ci`, the same is asked.
            if call == Call::HoldingVolume && unchecked.rules == ["ACC-28"] {
                continue;
            }
            assert_eq!(unchecked.rules, rules, "{call:?}");
        }
        let not_checked = machine.that(&daemon, Outcome::NotChecked).await;
        assert_eq!(not_checked, rules[..1], "{call:?}");
        machine.fake.recover(call);
    }
    let cannot = fartlek_platform::Error::NotImplemented {
        platform: "Linux",
        what: "find out whether a volume mounts by itself",
    };
    let said = answer(async { Err::<bool, _>(cannot) }).await;
    let said = said.unwrap_err();
    assert_eq!(said, "Fartlek cannot find that out on Linux yet.");
}

/// Only accounts that have something there are asked about, and each only once.
#[tokio::test]
async fn sto_33_an_account_is_tried_in_a_directory_of_its_own() {
    let (machine, daemon) = machine_with_runner(Run::Stopped).await;
    assert_eq!(daemon.create_account().await, None);
    let runners = daemon.operations.hub().runners();
    let accounts = machine.checks(&daemon).accounts(&runners).await;
    let [ci] = &accounts[..] else {
        panic!("{accounts:?}");
    };
    assert_eq!((ci.account.as_str(), ci.runners.len()), ("ci", 1));
    assert_eq!(ci.access, Ok(Access::Works));
    // Who its user is, nobody says.
    machine.fake.fail_always(Call::User);
    let not_checked = machine.that(&daemon, Outcome::NotChecked).await;
    assert_eq!(not_checked, ["STO-33"]);
    machine.fake.recover(Call::User);
    // Its user is gone, or is another one by now. Both are said elsewhere.
    machine.fake.remove_user("ci");
    assert_eq!(machine.checks(&daemon).accounts(&runners).await.len(), 0);
    machine.fake.add_user("somebody");
    machine.fake.add_user("ci");
    assert_eq!(machine.checks(&daemon).accounts(&runners).await.len(), 0);
}
