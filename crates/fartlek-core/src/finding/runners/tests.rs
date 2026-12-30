use std::os::unix::ffi::OsStringExt;

use super::*;
use crate::Target;
use crate::account::AccountName;
use crate::runner::{Failed, Identity, Mark, Run, RunnerName, Settings};

const THEN: SystemTime = SystemTime::UNIX_EPOCH;
const LONG: Duration = Duration::from_secs(60 * 60);

fn runner(state: State) -> Runner {
    let identity = Identity::new(
        RunnerName::parse("web").unwrap(),
        Target::parse("acme/web").unwrap(),
        AccountName::parse("ci").unwrap(),
        None,
        None,
    );
    let settings = Settings::new([], [], Run::Running).unwrap();
    Runner::new(identity.unwrap(), Mark::new(1), settings, state, THEN, 1)
}

/// What is found this long after the runner entered its state.
fn found_after(runner: &Runner, for_so_long: Duration) -> Vec<Finding> {
    look(runner, for_so_long, vec![])
}

/// Each finding says all that it has to (CLI-10, CLI-53).
fn look(runner: &Runner, for_so_long: Duration, strangers: Vec<OsString>) -> Vec<Finding> {
    let report = judge(&Facts {
        runners: vec![runner],
        now: THEN + for_so_long,
        root: &StorageRoot::parse("/data").unwrap(),
        strangers: Ok(strangers),
    });
    assert_eq!(report.unchecked, []);
    for finding in &report.findings {
        assert!(!finding.about.is_empty(), "{finding:?}");
        for text in [&finding.what, &finding.why, &finding.next] {
            assert!(text.ends_with('.'), "{finding:?}");
        }
        if let Some(command) = &finding.command {
            let quoted = format!("`{command}`");
            assert!(finding.next.contains(&quoted), "{finding:?}");
        }
    }
    report.findings
}

#[test]
fn run_5_a_runner_that_waits_for_somebody_is_found() {
    let failed = |reason| State::Failed {
        reason,
        why: "it broke".to_owned(),
    };
    for (state, command) in [
        (failed(Failed::RegistrationLost), "fartlek repair web"),
        (failed(Failed::KeepsDying), "fartlek start web"),
        (State::Blocked(Blocked::AccountMissing), "fartlek stop web"),
    ] {
        let found = found_after(&runner(state.clone()), Duration::ZERO);
        assert_eq!((found.len(), found[0].rule), (1, "RUN-5"), "{state:?}");
        assert_eq!(found[0].command.as_deref(), Some(command));
        assert!(found[0].what.contains(state.why().unwrap()));
    }
    for state in [
        State::Installing,
        State::Registering,
        State::Stopped,
        State::Starting,
        State::Idle,
        State::Busy {
            job: Some("build".into()),
        },
        State::Draining {
            job: Some("build".into()),
        },
        // The storage root is a finding, and one is enough.
        State::Blocked(Blocked::StorageUnavailable),
    ] {
        assert_eq!(found_after(&runner(state.clone()), LONG), [], "{state:?}");
    }
}

#[test]
fn run_66_a_removal_that_did_not_end_is_found() {
    let runner = runner(State::Removing);
    let just_before = REMOVED_WITHIN - Duration::from_secs(1);
    assert_eq!(found_after(&runner, just_before), []);
    let found = found_after(&runner, REMOVED_WITHIN);
    assert_eq!((found.len(), found[0].rule), (1, "RUN-66"));
    assert_eq!(found[0].command.as_deref(), Some("fartlek rm web"));
}

#[test]
fn run_82_a_runner_whose_output_means_nothing_is_found() {
    let mut strange = runner(State::Starting);
    assert_eq!(found_after(&strange, LONG), [], "it has printed nothing");
    strange.has_printed();
    // For a moment it is so after every start.
    let just_before = SETTLES_WITHIN - Duration::from_secs(1);
    assert_eq!(found_after(&strange, just_before), []);
    let found = found_after(&strange, SETTLES_WITHIN);
    assert_eq!((found.len(), found[0].rule), (1, "RUN-82"));
    assert_eq!(found[0].command.as_deref(), Some("fartlek logs web"));

    let mut known = strange.clone();
    known.does(None, THEN, false);
    assert_eq!(found_after(&known, LONG), []);
    // What it printed before it was stopped does not matter any more.
    strange.enter(State::Stopped, THEN);
    assert_eq!(found_after(&strange, LONG), []);
}

#[test]
fn run_46_a_directory_of_no_runner_is_found_whatever_its_name() {
    let idle = runner(State::Idle);
    assert_eq!(look(&idle, LONG, vec![]), []);
    let names = [
        "old".into(),
        "Not a runner".into(),
        OsString::from_vec(vec![0xff]),
    ];
    let found = look(&idle, LONG, names.to_vec());
    let next: Vec<_> = found.iter().map(|found| &*found.next).collect();
    assert!(next[0].contains("`sudo rm -r '/data/runners/Not a runner'`"));
    assert!(next[1].contains("`sudo rm -r /data/runners/old`"));
    assert!(!next[2].contains('`'), "nobody could type it: {}", next[2]);
    for found in &found {
        assert_eq!(found.rule, "RUN-46");
        assert_eq!(found.command, None, "somebody has to look first");
    }
}

#[test]
fn run_46_directories_that_nobody_could_list_are_not_fine() {
    let report = judge(&Facts {
        runners: vec![],
        now: THEN,
        root: &StorageRoot::parse("/data").unwrap(),
        strangers: Err("Nobody knows.".to_owned()),
    });
    assert_eq!(report.findings, []);
    assert_eq!(report.unchecked[0].rules, ["RUN-46"]);
    assert_eq!(report.unchecked[0].why, "Nobody knows.");
}
