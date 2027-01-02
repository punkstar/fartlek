use std::time::SystemTime;

use super::*;
use crate::Target;
use crate::runner::{Failed, Identity, Mark, Run, RunnerName, Settings, State};

const ORDINARY: Rights = Rights {
    root: false,
    administrator: false,
    in_control_group: false,
};

fn adopted(name: &str) -> Account {
    Account {
        name: AccountName::parse(name).unwrap(),
        kind: crate::account::AccountKind::Existing,
        user: UserName::parse(name).unwrap(),
        path: None,
    }
}

fn managed(name: &str) -> Account {
    Account::new_managed(AccountName::parse(name).unwrap(), Mark::new(1))
}

/// A runner whose directory was given to the user id 501.
fn runner(name: &str, target: &str, account: &str, state: State) -> Runner {
    let identity = Identity::new(
        RunnerName::parse(name).unwrap(),
        Target::parse(target).unwrap(),
        AccountName::parse(account).unwrap(),
        None,
        None,
    );
    let settings = Settings::new([], [], Run::Running).unwrap();
    let now = SystemTime::UNIX_EPOCH;
    let mut runner = Runner::new(identity.unwrap(), Mark::new(1), settings, state, now, 1);
    runner.uid = Some(501);
    runner
}

fn idle(name: &str, target: &str, account: &str) -> Runner {
    runner(name, target, account, State::Idle)
}

fn user(uid: u32) -> UserFound {
    let rights = ORDINARY;
    UserFound::Present { uid, rights }
}

fn report(accounts: &[(&Account, UserFound)], runners: &[Runner]) -> Report {
    judge(&Facts {
        accounts: accounts.to_vec(),
        runners: runners.iter().collect(),
        administrators_homes: Some(vec![]),
        homes: vec![],
    })
}

/// The findings, when all could be checked. Each says all that it has to (CLI-10, CLI-53).
fn findings(accounts: &[(&Account, UserFound)], runners: &[Runner]) -> Vec<Finding> {
    let report = report(accounts, runners);
    assert_eq!(report.unchecked, []);
    for finding in &report.findings {
        assert!(!finding.about.is_empty(), "{finding:?}");
        for text in [&finding.what, &finding.why, &finding.next] {
            assert!(text.ends_with('.'), "{finding:?}");
        }
        assert!(
            finding.next.contains('`'),
            "it names no command: {finding:?}"
        );
        if let Some(command) = &finding.command {
            assert!(
                finding.next.contains(&format!("`{command}`")),
                "{finding:?}"
            );
        }
    }
    report.findings
}

fn about(finding: &Finding) -> Vec<String> {
    let name = |about: &About| match about {
        About::Account(name) => format!("account {name}"),
        About::Runner(name) => format!("runner {name}"),
        About::User(name) => format!("user {name}"),
        About::Storage(path) => format!("storage {path:?}"),
        About::Directory(path) => format!("directory {path:?}"),
    };
    finding.about.iter().map(name).collect()
}

/// The only one there is.
fn only(findings: Vec<Finding>, rule: &str) -> Finding {
    let [finding] = <[Finding; 1]>::try_from(findings).unwrap();
    assert_eq!(finding.rule, rule);
    finding
}

#[test]
fn acc_43_a_runner_s_account_with_too_many_rights_is_found() {
    let ci = adopted("ci");
    let web = [idle("web", "acme/web", "ci")];
    assert_eq!(findings(&[(&ci, user(501))], &web), []);
    for (rights, who) in [
        (
            Rights {
                administrator: true,
                ..ORDINARY
            },
            "who is an administrator",
        ),
        (
            Rights {
                root: true,
                ..ORDINARY
            },
            "who is an administrator",
        ),
        (
            Rights {
                in_control_group: true,
                ..ORDINARY
            },
            "who may use Fartlek's daemon",
        ),
    ] {
        let found = UserFound::Present { uid: 501, rights };
        let finding = only(findings(&[(&ci, found)], &web), "ACC-43");
        assert_eq!(finding.what, format!("Jobs of `web` run as `ci`, {who}."));
        assert_eq!(about(&finding), ["account ci", "runner web"]);
        assert!(finding.next.contains("`fartlek rm web`"), "{finding:?}");
        // Nothing runs as it.
        assert_eq!(findings(&[(&ci, found)], &[]), []);
    }
}

#[test]
fn acc_43_an_administrator_s_home_that_everybody_can_read_is_found() {
    let homes = |mode, path: &str| {
        judge(&Facts {
            administrators_homes: Some(vec![Home {
                user: "nick".to_owned(),
                path: path.into(),
                mode,
            }]),
            ..Facts::default()
        })
    };
    for closed in [0o700, 0o750, 0o711, 0o770] {
        assert_eq!(homes(Mode::Is(closed), "/Users/nick"), Report::default());
    }
    assert_eq!(homes(Mode::Absent, "/Users/nick"), Report::default());
    for open in [0o755, 0o704, 0o777] {
        let report = homes(Mode::Is(open), "/Users/nick");
        assert_eq!(report.unchecked, []);
        let finding = only(report.findings, "ACC-43");
        assert_eq!(about(&finding), ["user nick"]);
        assert_eq!(finding.command.as_deref(), Some("chmod o-rwx /Users/nick"));
    }
    // It can be given to a shell as it is.
    let odd = homes(Mode::Is(0o755), "/Users/nick's home;x").findings;
    let command = only(odd, "ACC-43").command.unwrap();
    assert_eq!(command, r"chmod o-rwx '/Users/nick'\''s home;x'");
}

#[test]
fn acc_44_an_account_whose_runners_have_different_targets_is_found() {
    let (ci, other) = (adopted("ci"), adopted("other"));
    let accounts = [(&ci, user(501)), (&other, user(502))];
    let mut apart = vec![
        idle("web", "acme/web", "ci"),
        // GitHub takes this for the same one.
        idle("web-2", "Acme/Web", "ci"),
        idle("api", "acme/api", "other"),
    ];
    apart[2].uid = Some(502);
    assert_eq!(findings(&accounts, &apart), []);

    // A repository and the organisation that it belongs to are different targets.
    let mut runners = apart;
    runners.push(idle("all", "acme", "ci"));
    let finding = only(findings(&accounts, &runners), "ACC-44");
    assert_eq!(
        finding.what,
        "The account `ci` is shared by runners for 2 targets: `acme/web` and `acme`."
    );
    let expected = ["account ci", "runner web", "runner web-2", "runner all"];
    assert_eq!(about(&finding), expected);
}

#[test]
fn acc_44_a_new_runner_for_another_target_is_worth_a_warning() {
    let warn = |runners| warn_of_sharing("ci", "acme/web", runners, false);
    assert_eq!(warn(&[]), None);
    assert_eq!(warn(&[("web", "acme/web"), ("web-2", "Acme/Web")]), None);
    let one = warn(&[("web", "acme/web"), ("api", "acme/api")]).unwrap();
    let begins = "The account `ci` already has a runner that is not for acme/web: `api`.";
    assert!(one.starts_with(begins), "{one}");
    assert!(one.contains("`fartlek account create <name>`"), "{one}");
    let two = warn(&[("api", "acme/api"), ("all", "acme")]).unwrap();
    assert!(
        two.contains("runners that are not for acme/web: `api` and `all`."),
        "{two}"
    );
}

#[test]
fn acc_45_a_runner_whose_directory_belongs_to_another_id_is_found() {
    let ci = adopted("ci");
    let failed = State::Failed {
        reason: Failed::KeepsDying,
        why: "it died".to_owned(),
    };
    for state in [failed.clone(), State::Stopped, State::Idle] {
        let web = [runner("web", "acme/web", "ci", state.clone())];
        assert_eq!(findings(&[(&ci, user(501))], &web), []);
        let finding = only(findings(&[(&ci, user(503))], &web), "ACC-45");
        assert_eq!(about(&finding), ["runner web", "account ci"]);
        assert_eq!(finding.command.as_deref(), Some("fartlek repair web"));
        assert!(finding.what.contains("501") && finding.what.contains("503"));
        // It is not refused (RUN-49).
        assert_eq!(web[0].check_repair(Some(503), false), Ok(()));
    }
    let job = Some("build".to_owned());
    let web = [runner("web", "acme/web", "ci", State::Busy { job })];
    let finding = only(findings(&[(&ci, user(503))], &web), "ACC-45");
    let command = finding.command.unwrap();
    assert_eq!(command, "fartlek repair web --now");
    assert!(finding.next.contains(&command), "{}", finding.next);
    assert!(finding.next.contains("`build`"), "{}", finding.next);
    // Nobody knows whether it runs a job, so this is refused without `--now` as well (RUN-99).
    let web = [runner("web", "acme/web", "ci", State::Busy { job: None })];
    let finding = only(findings(&[(&ci, user(503))], &web), "ACC-45");
    assert_eq!(finding.command.as_deref(), Some("fartlek repair web --now"));
    assert!(web[0].check_repair(Some(503), false).is_err());
    // One that never had a directory, or that has it made or deleted now.
    let mut without = runner("web", "acme/web", "ci", failed);
    without.uid = None;
    assert_eq!(findings(&[(&ci, user(503))], &[without]), []);
    for state in [State::Installing, State::Registering, State::Removing] {
        let web = [runner("web", "acme/web", "ci", state)];
        assert_eq!(findings(&[(&ci, user(503))], &web), []);
    }
}

#[test]
fn acc_46_accounts_whose_users_have_one_id_are_found() {
    let (a, b, c) = (adopted("a"), adopted("b"), managed("c"));
    let apart = [(&a, user(501)), (&b, user(502)), (&c, user(300))];
    assert_eq!(findings(&apart, &[]), []);

    let finding = only(
        findings(&[(&a, user(501)), (&b, user(501)), (&c, user(300))], &[]),
        "ACC-46",
    );
    assert_eq!(about(&finding), ["account a", "account b"]);
    assert!(finding.what.contains("`a` and `b`") && finding.what.contains("501"));
    assert_eq!(finding.command.as_deref(), Some("fartlek account rm b"));

    // Removing the managed one would end the jobs of the other and delete the user of both.
    let same = [(&b, user(501)), (&c, user(501))];
    let finding = only(findings(&same, &[idle("web", "acme/web", "b")]), "ACC-46");
    assert_eq!(finding.command, None, "the runner is in the way");
    for command in ["`fartlek rm web`", "`fartlek account rm b`"] {
        assert!(finding.next.contains(command), "{finding:?}");
    }
}

/// Nobody is told that all is well when nobody could look.
#[test]
fn acc_43_acc_45_acc_46_what_could_not_be_looked_at_is_said() {
    let ci = adopted("ci");
    let web = [idle("web", "acme/web", "ci"), idle("api", "acme/api", "ci")];
    let unknown = report(&[(&ci, UserFound::Unknown)], &web);
    // This one does not depend on the user.
    only(unknown.findings, "ACC-44");
    assert_eq!(unknown.unchecked.len(), 1);
    assert_eq!(unknown.unchecked[0].rules, ["ACC-43", "ACC-45", "ACC-46"]);
    assert_eq!(
        unknown.unchecked[0].about,
        [About::Account(ci.name.clone())]
    );

    assert_eq!(judge(&Facts::default()).unchecked[0].rules, ["ACC-43"]);
    let home = Home {
        user: "nick".to_owned(),
        path: "/Users/nick".into(),
        mode: Mode::Unknown("it did not answer".to_owned()),
    };
    let report = judge(&Facts {
        administrators_homes: Some(vec![home]),
        ..Facts::default()
    });
    assert_eq!(report.findings, []);
    assert!(
        report.unchecked[0]
            .why
            .contains("because it did not answer.")
    );

    // A user who is gone is known to be gone, and the runner says so itself (ACC-13).
    let gone = self::report(&[(&ci, UserFound::Missing)], &web[..1]);
    assert_eq!(gone, Report::default());
}

#[test]
fn acc_28_a_home_on_another_volume_is_found_once_a_runner_fills_it() {
    let ci = adopted("ci");
    let judged = |is_on_storage_volume, runners: &[Runner]| {
        judge(&Facts {
            accounts: vec![(&ci, user(501))],
            runners: runners.iter().collect(),
            administrators_homes: Some(vec![]),
            homes: vec![AccountHome {
                account: &ci,
                path: "/Users/ci".into(),
                is_on_storage_volume,
            }],
        })
    };
    let runners = [idle("web", "acme/web", "ci"), idle("api", "acme/web", "ci")];
    let found = only(judged(Ok(false), &runners).findings, "ACC-28");
    assert_eq!(about(&found), ["account ci", "runner web", "runner api"]);
    assert!(found.what.contains("\"/Users/ci\""), "{found:?}");
    for command in ["`fartlek rm web api`", "`fartlek account create <name>`"] {
        assert!(found.next.contains(command), "{found:?}");
    }
    assert_eq!(judged(Ok(true), &runners), Report::default());
    let doubt = judged(Err("It did not say.".to_owned()), &runners);
    assert_eq!(doubt.findings, []);
    assert_eq!(doubt.unchecked[0].rules, ["ACC-28"]);
    assert!(doubt.unchecked[0].why.ends_with(" It did not say."));
    // Nothing fills the home of an account that no runner uses.
    for answer in [Ok(false), Err("It did not say.".to_owned())] {
        assert_eq!(judged(answer, &[]), Report::default());
    }
}

/// The same runner with a desktop.
fn with_desktop(name: &str, target: &str, account: &str) -> Runner {
    let identity = Identity::new(
        RunnerName::parse(name).unwrap(),
        Target::parse(target).unwrap(),
        AccountName::parse(account).unwrap(),
        None,
        None,
    );
    let settings = Settings::new([], [], Run::Running).unwrap();
    let now = SystemTime::UNIX_EPOCH;
    let identity = identity.unwrap().with_gui(true);
    let mut runner = Runner::new(identity, Mark::new(1), settings, State::Idle, now, 1);
    runner.uid = Some(501);
    runner
}

const ADOPT: &str = "`fartlek account adopt <name> --user <user>`";

#[test]
fn acc_47_no_finding_sends_a_runner_with_a_desktop_to_an_account_that_has_none() {
    let (ci, twin) = (adopted("ci"), adopted("twin"));
    let administrator = UserFound::Present {
        uid: 501,
        rights: Rights {
            administrator: true,
            ..ORDINARY
        },
    };
    let both = [
        with_desktop("mac", "acme/mac", "ci"),
        idle("web", "acme/web", "ci"),
    ];
    let on_twin = [with_desktop("mac", "acme/mac", "twin")];
    let none = [idle("api", "acme/api", "ci"), idle("web", "acme/web", "ci")];

    let shared = |runners: &[Runner]| only(findings(&[(&ci, user(501))], runners), "ACC-44");
    let too_many = |runners: &[Runner]| {
        let found = findings(&[(&ci, administrator)], &runners[..1]);
        only(found, "ACC-43")
    };
    let same = only(
        findings(&[(&ci, user(501)), (&twin, user(501))], &on_twin),
        "ACC-46",
    );
    for finding in [shared(&both), too_many(&both), same] {
        let next = &finding.next;
        assert!(next.contains("no desktop, which `mac` has now."), "{next}");
        assert!(
            next.contains("UI tests of Mac apps need a desktop."),
            "{next}"
        );
        assert!(next.contains(ADOPT), "{next}");
    }
    for finding in [shared(&none), too_many(&none)] {
        assert!(!finding.next.contains("desktop"), "{finding:?}");
    }
}

#[test]
fn acc_28_acc_47_a_desktop_is_no_way_to_another_disk() {
    let ci = adopted("ci");
    let next = |runners: &[Runner]| {
        let report = judge(&Facts {
            accounts: vec![(&ci, user(501))],
            runners: runners.iter().collect(),
            administrators_homes: Some(vec![]),
            homes: vec![AccountHome {
                account: &ci,
                path: "/Users/ci".into(),
                is_on_storage_volume: Ok(false),
            }],
        });
        only(report.findings, "ACC-28").next
    };
    let mac = |name| with_desktop(name, "acme/mac", "ci");
    let several = next(&[mac("mac"), mac("mac-2"), idle("web", "acme/mac", "ci")]);
    assert!(
        several.contains("which `mac` and `mac-2` have now."),
        "{several}"
    );
    // The home of another user would be on that disk too.
    assert!(!several.contains(ADOPT), "{several}");
    assert!(
        several.contains("see to it that the other disk has room."),
        "{several}"
    );
    assert!(!next(&[idle("web", "acme/mac", "ci")]).contains("desktop"));
}

#[test]
fn acc_47_the_warning_for_a_new_runner_with_a_desktop_names_an_account_that_can_have_one() {
    let warn = |gui| warn_of_sharing("ci", "acme/web", &[("api", "acme/api")], gui).unwrap();
    assert!(!warn(false).contains("desktop"));
    assert!(warn(true).contains(ADOPT), "{}", warn(true));
}
