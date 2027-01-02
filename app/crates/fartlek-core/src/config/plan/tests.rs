use super::*;
use crate::account::UserName;
use crate::runner::{GIB, Mac, PoolName};

const FILE: &str = "version = 1\n[accounts.ci]\nkind = \"managed\"\n";

fn file(more: &str) -> File {
    File::read(&format!("{FILE}{more}")).unwrap_or_else(|wrong| panic!("{wrong:?}"))
}

/// A runner in a file, with these lines too.
fn runner(name: &str, lines: &str) -> String {
    let target = if lines.contains("org =") {
        ""
    } else {
        "repo = \"acme/web\"\n"
    };
    format!("[[runners]]\nname = \"{name}\"\naccount = \"ci\"\n{target}{lines}\n")
}

/// The machine that a file describes.
fn machine(file: &File) -> Machine {
    let accounts = file.accounts.iter().map(|account| KnownAccount {
        name: account.name.clone(),
        user: account.user.clone(),
        path: account.path.clone(),
        state: AccountState::Ready,
    });
    let runners = file.runners.iter().map(|runner| KnownRunner {
        identity: runner.identity.clone(),
        settings: runner.settings.clone(),
        condition: Condition::Whole,
    });
    Machine {
        mac: Mac {
            cores: 12,
            memory: 24 * GIB,
        },
        has_translator: true,
        simulated: false,
        storage_root: StorageRoot::parse("/data").unwrap(),
        metrics: file.metrics.unwrap_or(Metrics::Off),
        accounts: accounts.collect(),
        runners: runners.collect(),
    }
}

fn plan(file: &File, machine: &Machine) -> Plan {
    Plan::new(file, machine, false, &[]).unwrap()
}

fn pruned(file: &File, machine: &Machine) -> Plan {
    Plan::new(file, machine, true, &[]).unwrap()
}

/// Every change in one line, in order.
fn lines(plan: &Plan) -> Vec<String> {
    let line = |change: &Change| {
        let (kind, thing) = (change.kind().word(), change.thing());
        let line =
            format!("{kind} {} {}: ", thing.word(), thing.name()) + &change.details().join("; ");
        line.trim_end_matches(": ").to_owned()
    };
    plan.changes.iter().map(line).collect()
}

/// No name in these tests needs anything but itself.
fn name(thing: &Thing) -> &str {
    match thing {
        Thing::Metrics(_) => "metrics",
        Thing::Storage(root) => root.path().to_str().unwrap(),
        Thing::Account(name) => name.as_str(),
        Thing::Runner(name) => name.as_str(),
    }
}

fn impossible(plan: &Plan) -> Vec<(&str, &str)> {
    let all = plan.impossible.iter();
    all.map(|one| (name(&one.thing), &*one.why)).collect()
}

fn left(plan: &Plan) -> Vec<&str> {
    plan.left_alone.iter().map(|one| name(&one.thing)).collect()
}

#[test]
fn cfg_22_a_runner_that_the_machine_lacks_is_created() {
    let there = machine(&file(""));
    let more = "group = \"G\"\norg = \"acme\"\nrun = \"stopped\"\nlabels = [\"b\", \"a\"]\nenv.K = \"hunter2\"";
    let wanted = file(&(runner("web", "count = 2") + &runner("mini", more)));
    let plan = plan(&wanted, &there);
    assert_eq!(
        lines(&plan),
        [
            "create runner web-1: for acme/web; as the account `ci`",
            "create runner web-2: for acme/web; as the account `ci`",
            "create runner mini: for acme; as the account `ci`; in the group `G`; labels `a`, `b`; \
             variables `K`; stopped",
        ]
    );
    assert!(plan.changes.iter().all(|change| !change.asks()));
    let targets: Vec<_> = plan.targets().iter().map(ToString::to_string).collect();
    assert_eq!(targets, ["acme/web", "acme"]);
}

#[test]
fn cfg_21_cfg_33_a_machine_that_is_as_the_file_says_needs_nothing() {
    let more =
        runner("web", "count = 2\nlabels = [\"b\", \"a\"]\nenv.K = \"1\"") + &runner("api", "");
    let wanted = file(&more);
    let mut there = machine(&wanted);
    assert_eq!(plan(&wanted, &there), Plan::default());
    assert_eq!(pruned(&wanted, &there), Plan::default());
    // The order of the machine means nothing, and neither does whether two runners were made together.
    there.runners.reverse();
    let apart = more
        .replace("count = 2\n", "")
        .replace("\"web\"", "\"web-1\"");
    let apart = file(&(apart + &runner("web-2", "labels = [\"a\", \"b\"]\nenv.K = \"1\"")));
    assert_eq!(plan(&apart, &there), Plan::default());
    // GitHub ignores case in names.
    let shouting = file(&more.replace("acme/web", "Acme/WEB"));
    assert_eq!(plan(&shouting, &there), Plan::default());
}

#[test]
fn cfg_22_labels_env_and_run_change_in_place() {
    let there = machine(&file(&runner(
        "web",
        "labels = [\"a\"]\nenv = { KEEP = \"1\", OLD = \"hunter2\", GONE = \"3\" }",
    )));
    let changes = |lines_: &str| {
        let plan = plan(&file(&runner("web", lines_)), &there);
        assert!(plan.targets().is_empty(), "GitHub need not be asked");
        assert!(plan.changes.iter().all(|change| !change.asks()));
        lines(&plan)
    };
    let env = "env = { KEEP = \"1\", OLD = \"hunter2\", GONE = \"3\" }";
    assert_eq!(
        changes(&format!("labels = [\"b\"]\n{env}")),
        ["change runner web: labels `b` instead of `a`"]
    );
    assert_eq!(
        changes(env),
        ["change runner web: labels none instead of `a`"]
    );
    assert_eq!(
        changes("labels = [\"a\"]\nenv = { KEEP = \"1\", OLD = \"hunter3\", NEW = \"4\" }"),
        ["change runner web: set `NEW`, `OLD`; take away `GONE`"]
    );
    let stop = format!("labels = [\"a\"]\n{env}\nrun = \"stopped\"");
    assert_eq!(changes(&stop), ["change runner web: stop it"]);
    let stopped = machine(&file(&runner("web", &stop)));
    let start = plan(
        &file(&runner("web", &format!("labels = [\"a\"]\n{env}"))),
        &stopped,
    );
    assert_eq!(lines(&start), ["change runner web: start it"]);
}

#[test]
fn cfg_22_run_2_another_target_account_or_group_replaces_a_runner() {
    let two = "[accounts.other]\nkind = \"managed\"\n";
    let there = machine(&file(&format!("{two}{}", runner("web", "org = \"acme\""))));
    for (lines_, because) in [
        ("org = \"other\"", "for other instead of acme"),
        ("", "for acme/web instead of acme"),
        (
            "org = \"acme\"\ngroup = \"G\"",
            "in the group `G` instead of the default group",
        ),
    ] {
        let plan = plan(&file(&format!("{two}{}", runner("web", lines_))), &there);
        assert_eq!(lines(&plan), [format!("replace runner web: {because}")]);
        assert!(plan.changes[0].asks());
        assert_eq!(plan.targets().len(), 1);
    }
    let other = runner("web", "org = \"acme\"").replace("\"ci\"", "\"other\"");
    let plan = plan(&file(&format!("{two}{other}")), &there);
    assert_eq!(
        lines(&plan),
        ["replace runner web: as the account `other` instead of `ci`"]
    );
}

#[test]
fn cfg_22_cfg_23_what_the_file_lacks_goes_only_with_prune() {
    let two = "[accounts.old]\nkind = \"existing\"\nuser = \"me\"\n[accounts.older]\nkind = \"managed\"\n";
    let there = machine(&file(&format!(
        "{two}{}{}",
        runner("web", ""),
        runner("api", "")
    )));
    let wanted = file(&runner("web", ""));
    let stays = plan(&wanted, &there);
    assert_eq!(stays.changes, []);
    assert_eq!(left(&stays), ["api", "old", "older"]);
    assert!(stays.left_alone.iter().all(|one| one.why.is_none()));

    let goes = pruned(&wanted, &there);
    assert_eq!(
        lines(&goes),
        [
            "remove runner api",
            "remove account old: its user stays",
            "remove account older: with its user and its home",
        ]
    );
    assert!(goes.changes.iter().all(Change::asks));
    assert_eq!(goes.left_alone, []);
}

#[test]
fn cfg_22_acc_14_an_account_that_a_runner_uses_is_not_removed() {
    let old = "[accounts.old]\nkind = \"managed\"\n";
    let uses = |account: &str| runner("web", "").replace("\"ci\"", &format!("{account:?}"));
    let there = machine(&file(&format!("{old}{}", uses("old"))));
    // The file has the runner, and leaves its account to the machine.
    let plan = pruned(&file(&uses("old")), &there);
    assert_eq!(plan.changes, []);
    let why = plan.left_alone[0].why.as_deref();
    assert_eq!(
        (left(&plan), why),
        (vec!["old"], Some("the runner `web` uses it"))
    );
    // Once nothing uses it, it goes, and after the runner.
    let plan = pruned(&file(&uses("ci")), &there);
    let kinds: Vec<_> = plan.changes.iter().map(Change::kind).collect();
    assert_eq!(kinds, [Kind::Replace, Kind::Remove]);
    // The runner stays, because nothing can be registered with its new target.
    let elsewhere = uses("ci").replace("acme/web", "acme/gone");
    let unusable = [Unusable {
        target: Target::parse("acme/gone").unwrap(),
        why: "there is none".to_owned(),
        next: "Look again.".to_owned(),
    }];
    let plan = Plan::new(&file(&elsewhere), &there, true, &unusable).unwrap();
    assert_eq!(plan.changes, []);
    assert_eq!(impossible(&plan), [("web", "there is none")]);
    assert_eq!(left(&plan), ["old"]);
}

#[test]
fn cfg_22_an_account_that_the_machine_lacks_is_created_or_adopted() {
    let there = Machine {
        accounts: vec![],
        ..machine(&file(""))
    };
    let wanted = file("[accounts.me]\nkind = \"existing\"\nuser = \"me\"\npath = \"/bin\"\n");
    assert_eq!(
        lines(&plan(&wanted, &there)),
        [
            "create account ci: managed, with a user of its own",
            "create account me: for the user `me`; `PATH` /bin",
        ]
    );
}

#[test]
fn cfg_22_an_account_s_path_changes_in_place() {
    let with = |path: &str| {
        let text = format!("version = 1\n[accounts.ci]\nkind = \"managed\"\n{path}");
        File::read(&text).unwrap()
    };
    let (none, bin) = (with(""), with("path = \"/bin\""));
    let set = plan(&bin, &machine(&none));
    assert_eq!(lines(&set), ["change account ci: `PATH` /bin"]);
    let reset = plan(&none, &machine(&bin));
    assert_eq!(lines(&reset), ["change account ci: the default `PATH`"]);
}

/// The table has no row for it. Neither the account nor what uses it is touched, and the rest is.
#[test]
fn cfg_22_an_account_cannot_be_turned_into_another_one() {
    let account = |kind: &str| {
        format!("version = 1\n[accounts.ci]\n{kind}\n[accounts.b]\nkind = \"managed\"\n")
    };
    let read = |kind: &str, more: &str| File::read(&(account(kind) + more)).unwrap();
    let managed = "kind = \"managed\"";
    let me = "kind = \"existing\"\nuser = \"me\"";
    let you = "kind = \"existing\"\nuser = \"you\"\npath = \"/bin\"";
    let runners = runner("same", "") + &runner("web", "run = \"stopped\"");
    let other = runner("other", "").replace("\"ci\"", "\"b\"");
    let wanted = runner("same", "") + &runner("web", "") + &runner("new", "") + &other;
    for (was, is, says) in [
        (
            managed,
            me,
            "it is a managed account on this machine and the user `me` in the file",
        ),
        (
            me,
            managed,
            "it is the user `me` on this machine and a managed account in the file",
        ),
        (
            me,
            you,
            "it is the user `me` on this machine and the user `you` in the file",
        ),
    ] {
        let there = machine(&read(was, &runners));
        let plan = plan(&read(is, &wanted), &there);
        assert_eq!(
            lines(&plan),
            ["create runner other: for acme/web; as the account `b`"]
        );
        let impossible = impossible(&plan);
        let names: Vec<_> = impossible.iter().map(|(name, _)| *name).collect();
        // Nothing has to be done to `same`, so nothing is said about it.
        assert_eq!(names, ["ci", "web", "new"]);
        assert!(impossible[0].1.starts_with(says), "{}", impossible[0].1);
        assert!(plan.impossible[0].next.contains("`fartlek account rm ci`"));
    }
}

#[test]
fn cfg_22_sto_14_another_storage_root_is_refused_while_something_is_in_this_one() {
    let wanted = file("[storage]\nroot = \"/my data\"\n");
    let refused = |machine: &Machine| match Plan::new(&wanted, machine, true, &[]) {
        Err(NoPlan::Storage { why, next }) => (why, next),
        other => panic!("{other:?}"),
    };
    let me = "version = 1\naccounts.me = { kind = \"existing\", user = \"me\" }\n";
    let runner = runner("web", "").replace("\"ci\"", "\"me\"");
    let with_runner = machine(&File::read(&(me.to_owned() + &runner)).unwrap());
    let with_account = machine(&file(""));
    for (there, what) in [
        (with_runner, "the files of `web`"),
        (with_account, "the home of `ci`"),
    ] {
        let (why, next) = refused(&there);
        assert!(
            why.contains("the storage root /my data, and this machine's is /data"),
            "{why}"
        );
        assert!(
            why.contains("only while there is no runner and no managed account"),
            "{why}"
        );
        assert!(why.contains(what), "{why}");
        assert!(next.contains("`root = \"/data\"`"), "{next}");
        assert!(next.contains("`fartlek rm --all`"), "{next}");
    }
}

#[test]
fn cfg_22_cfg_31_cli_20_another_storage_root_is_chosen_first_while_nothing_is_in_this_one() {
    let more = format!("[storage]\nroot = \"/my data\"\n{}", runner("web", ""));
    let wanted = file(&more);
    let me = "version = 1\naccounts.me = { kind = \"existing\", user = \"me\" }";
    // The user of an existing account has its home elsewhere.
    let mut there = machine(&File::read(me).unwrap());
    let plan_ = pruned(&wanted, &there);
    assert_eq!(
        lines(&plan_),
        [
            "change storage /my data: for runners' files, instead of /data",
            "create account ci: managed, with a user of its own",
            "create runner web: for acme/web; as the account `ci`",
            "remove account me: its user stays",
        ]
    );
    assert!(plan_.changes[0].asks());
    // However the same path is written, and if the file does not say, it stays.
    there.storage_root = StorageRoot::parse("/my data/").unwrap();
    for text in [&*more, ""] {
        let plan = plan(&file(text), &there);
        assert!(
            plan.changes
                .iter()
                .all(|c| !matches!(c, Change::ChooseStorage { .. }))
        );
    }
}

#[test]
fn cfg_22_met_6_metrics_are_as_the_file_says_or_as_they_were() {
    let listen = |listen: &str| file(&format!("[metrics]\nlisten = {listen:?}\n"));
    let (here, everywhere) = (listen("127.0.0.1:10062"), listen("0.0.0.0:10062"));
    let (off, silent) = (listen("off"), file(""));
    for (wanted, there, change) in [
        (&here, &off, "metrics 127.0.0.1:10062: instead of off"),
        (&off, &here, "metrics off: instead of 127.0.0.1:10062"),
        (
            &everywhere,
            &here,
            "metrics 0.0.0.0:10062: instead of 127.0.0.1:10062; other machines can \
             read them without a password",
        ),
    ] {
        let plan = pruned(wanted, &machine(there));
        assert_eq!(lines(&plan), [format!("change {change}")]);
        // MET-3.
        assert_eq!(plan.changes[0].asks(), wanted == &everywhere);
    }
    for (wanted, there) in [(&here, &here), (&off, &silent), (&silent, &here)] {
        assert_eq!(pruned(wanted, &machine(there)), Plan::default());
    }
}

/// Something that one machine cannot have is not in the way of the rest.
#[test]
fn met_6_met_40_an_address_that_is_for_another_kind_of_machine_is_not_possible() {
    for (listen, simulated) in [("127.0.0.1:0", false), ("0.0.0.0:10062", true)] {
        let runner = runner("web", "");
        let wanted = file(&format!("[metrics]\nlisten = {listen:?}\n{runner}"));
        let there = Machine {
            simulated,
            ..machine(&file(""))
        };
        let plan = plan(&wanted, &there);
        assert_eq!(
            lines(&plan),
            ["create runner web: for acme/web; as the account `ci`"]
        );
        let [impossible] = &plan.impossible[..] else {
            panic!("one thing: {plan:?}");
        };
        assert_eq!(impossible.thing.name(), listen);
    }
}

#[test]
fn cfg_6_an_account_that_is_nowhere_is_a_mistake_in_the_file() {
    let text = runner("web", "").replace("\"ci\"", "\"cii\"");
    let wanted = file(&text);
    let Err(NoPlan::File(refused)) = Plan::new(&wanted, &machine(&file("")), false, &[]) else {
        panic!("it was not refused");
    };
    let [problem] = &refused.problems[..] else {
        panic!("one problem: {refused:?}");
    };
    assert_eq!(&refused.shown[problem.at.clone()], "\"cii\"");
    assert!(problem.why.contains("no account `cii`"), "{problem:?}");
}

#[test]
fn cfg_34_what_was_not_finished_is_finished() {
    let wanted = file(&(runner("web", "") + &runner("api", "")));
    let mut there = machine(&wanted);
    there.accounts[0].state = AccountState::Creating;
    there.accounts[0].path = Some(SearchPath::parse("/bin").unwrap());
    there.runners[0].condition = Condition::Broken("GitHub refused".to_owned());
    there.runners[1].condition = Condition::Removing;
    let plan = plan(&wanted, &there);
    assert_eq!(
        lines(&plan),
        [
            "create account ci: managed, with a user of its own; finish what was begun",
            "replace runner api: it is being removed",
            "change runner web: repair it, because GitHub refused",
        ]
    );
    assert!(matches!(
        plan.changes[0],
        Change::CreateAccount {
            resets_path: true,
            ..
        }
    ));
    // Repairing one deletes what is in its directory.
    assert!(plan.changes[2].asks());
}

#[test]
fn cfg_3_cli_30_a_name_that_would_stand_for_two_things_is_not_made() {
    let one = file(&runner("web", ""));
    let several = file(&runner("web", "count = 2"));
    for (wanted, there, by) in [(&several, &one, "web"), (&one, &several, "web-1")] {
        let there = machine(there);
        let stuck = plan(wanted, &there);
        assert_eq!(stuck.changes, []);
        assert_eq!(stuck.impossible.len(), wanted.runners.len());
        let first = &stuck.impossible[0];
        assert!(first.why.contains(&format!("`{by}` stays")), "{first:?}");
        assert!(first.next.contains("`--prune`"));
        // What is in the way goes first.
        let kinds: Vec<_> = pruned(wanted, &there)
            .changes
            .iter()
            .map(Change::kind)
            .collect();
        let goes = there.runners.len();
        assert!(kinds[..goes].iter().all(|kind| *kind == Kind::Remove));
        assert!(kinds[goes..].iter().all(|kind| *kind == Kind::Create));
    }
    // One more of those that are there already.
    let three = plan(&file(&runner("web", "count = 3")), &machine(&several));
    assert_eq!(
        lines(&three),
        ["create runner web-3: for acme/web; as the account `ci`"]
    );
    let Change::CreateRunner(third) = &three.changes[0] else {
        panic!("a new runner");
    };
    assert_eq!(
        third.identity.pool(),
        Some(&PoolName::parse("web").unwrap())
    );
}

#[test]
fn cfg_31_changes_are_in_an_order_that_works() {
    let old = "[accounts.old]\nkind = \"managed\"\n";
    let before = [runner("a", ""), runner("b", ""), runner("c", "")].concat();
    let there = machine(&file(&format!("{old}{before}")));
    let new = "[accounts.new]\nkind = \"managed\"\n";
    let after = [
        runner("d", ""),
        runner("b", "labels = [\"x\"]"),
        runner("a", "").replace("\"ci\"", "\"new\""),
    ];
    let plan = pruned(&file(&format!("{new}{}", after.concat())), &there);
    let order: Vec<_> = plan
        .changes
        .iter()
        .map(|c| c.thing().name().into_owned())
        .collect();
    assert_eq!(order, ["new", "c", "a", "b", "d", "old"]);
}

#[test]
fn gh_11_a_repository_that_was_renamed_is_known_by_its_new_name() {
    let wanted = file(&runner("web", ""));
    let there = machine(&file(&runner("web", "").replace("acme/web", "acme/site")));
    assert_eq!(plan(&wanted, &there).changes.len(), 1);
    let target = |text| Target::parse(text).unwrap();
    let named = wanted.with_targets(&[(target("acme/web"), target("acme/site"))]);
    assert_eq!(plan(&named, &there), Plan::default());
}

#[test]
fn cfg_22_an_existing_account_is_known_by_its_user() {
    let me = User::Existing(UserName::parse("me").unwrap());
    let there = Machine {
        accounts: vec![KnownAccount {
            name: AccountName::parse("ci").unwrap(),
            user: me,
            path: None,
            state: AccountState::Ready,
        }],
        ..machine(&file(""))
    };
    let same = "version = 1\naccounts.ci = { kind = \"existing\", user = \"me\" }";
    assert_eq!(plan(&File::read(same).unwrap(), &there), Plan::default());
}

const DESKTOP: &str = "[accounts.desktop]\nkind = \"existing\"\nuser = \"me\"\n";

fn on_desktop(name: &str, lines: &str) -> String {
    runner(name, lines).replace("\"ci\"", "\"desktop\"")
}

#[test]
fn gui_1_run_2_a_desktop_comes_and_goes_only_with_a_new_runner() {
    let with = file(&format!("{DESKTOP}{}", on_desktop("mac", "gui = true")));
    let without = file(&format!("{DESKTOP}{}", on_desktop("mac", "gui = false")));
    let created = "create runner mac: for acme/web; as the account `desktop`; with a desktop";
    assert_eq!(lines(&plan(&with, &machine(&file(DESKTOP)))), [created]);
    assert_eq!(plan(&with, &machine(&with)), Plan::default());
    assert_eq!(
        lines(&plan(&with, &machine(&without))),
        ["replace runner mac: with a desktop instead of without one"]
    );
    assert_eq!(
        lines(&plan(&without, &machine(&with))),
        ["replace runner mac: without a desktop instead of with one"]
    );
    // It stays when GitHub calls the target by another name.
    let target = |text| Target::parse(text).unwrap();
    let renamed = with.with_targets(&[(target("acme/web"), target("acme/site"))]);
    assert!(renamed.runners[0].identity.gui());
}

#[test]
fn gui_3_a_managed_account_cannot_have_one_wherever_it_is_defined() {
    let there = machine(&file(""));
    let entry = runner("mac", "gui = true\ncount = 2");
    let here = File::read(&format!("version = 1\n{entry}")).unwrap();
    for file in [file(&entry), here] {
        let NoPlan::File(refused) = Plan::new(&file, &there, false, &[]).unwrap_err() else {
            panic!("it is the file that is wrong");
        };
        assert_eq!(refused.problems.len(), 1, "{refused:?}");
        let Problem { at, why, .. } = &refused.problems[0];
        assert_eq!(&refused.shown[at.clone()], "true");
        assert!(why.contains("`ci` can never sign in"), "{why}");
    }
}

#[test]
fn gui_6_a_plan_warns_of_a_second_runner_on_one_desktop() {
    let one = format!("{DESKTOP}{}", on_desktop("mac", "gui = true"));
    let two = file(&format!("{one}{}", on_desktop("app", "gui = true")));
    let one = file(&one);
    let nobody = machine(&file(DESKTOP));
    assert_eq!(plan(&one, &nobody).warnings, [""; 0]);
    let warnings = plan(&two, &nobody).warnings;
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("`app` and `mac`"), "{warnings:?}");
    assert_eq!(plan(&two, &machine(&one)).warnings, warnings);
    // Nothing is said again about what is there already.
    assert_eq!(plan(&two, &machine(&two)).warnings, [""; 0]);
    // One that is on the machine alone counts, unless it goes.
    let other = file(&format!("{DESKTOP}{}", on_desktop("app", "gui = true")));
    assert_eq!(plan(&other, &machine(&one)).warnings.len(), 1);
    assert_eq!(pruned(&other, &machine(&one)).warnings, [""; 0]);
}

/// A Linux runner in a file, with these lines too.
fn linux(name: &str, lines: &str) -> String {
    format!("[[runners]]\nname = \"{name}\"\nrepo = \"acme/web\"\nlinux = true\n{lines}\n")
}

#[test]
fn lnx_1_lnx_3_a_linux_runner_is_created_changed_and_replaced() {
    let none = machine(&file(""));
    let wanted = file(&linux(
        "scan",
        "cpus = 2\nmemory = \"4GB\"\ntime-limit = \"6h\"",
    ));
    let plan = plan(&wanted, &none);
    assert_eq!(
        lines(&plan),
        [
            "create runner scan: for acme/web; each job in a new Linux machine; which has 2 cores, \
          4GB of memory, 6h for a job"
        ]
    );
    // GitHub is not asked about it, and it needs no account.
    assert!(plan.targets().is_empty());

    let there = machine(&wanted);
    assert_eq!(self::plan(&wanted, &there), Plan::default());
    let more = self::plan(&file(&linux("scan", "memory = \"8GB\"")), &there);
    assert_eq!(
        lines(&more),
        [
            "change runner scan: each machine with 8GB of memory instead of 2 cores, 4GB of memory, \
          6h for a job"
        ]
    );
    // It never turns into another kind.
    let other = self::plan(&file(&runner("scan", "")), &there);
    assert_eq!(
        lines(&other),
        ["replace runner scan: as the account `ci` instead of each job in a new Linux machine"]
    );
}

#[test]
fn lnx_60_a_runner_for_x64_is_another_one() {
    let (arm, x64) = (
        file(&linux("scan", "")),
        file(&linux("scan", "arch = \"x64\"")),
    );
    assert_eq!(
        lines(&plan(&x64, &machine(&file("")))),
        ["create runner scan: for acme/web; each job in a new Linux machine for x64"]
    );
    assert_eq!(plan(&x64, &machine(&x64)), Plan::default());
    assert_eq!(
        lines(&plan(&x64, &machine(&arm))),
        ["replace runner scan: for x64 instead of arm64"]
    );
    assert_eq!(
        lines(&plan(&file(&runner("scan", "")), &machine(&x64))),
        [
            "replace runner scan: as the account `ci` instead of each job in a new Linux machine for x64"
        ]
    );
}

#[test]
fn lnx_64_without_a_translator_nothing_for_x64_is_planned() {
    let both = file(&(linux("arm", "") + &linux("intel", "arch = \"x64\"")));
    let mac = |there: &File| Machine {
        has_translator: false,
        ..machine(there)
    };
    let refused = plan(&both, &mac(&file("")));
    assert_eq!(refused.changes.len(), 1);
    let [(_, why)] = impossible(&refused)[..] else {
        panic!("{refused:?}");
    };
    assert!(why.contains("no translator"), "{why}");
    // One that is there already is no reason to refuse the file.
    assert_eq!(plan(&both, &mac(&both)), Plan::default());
}

#[test]
fn lnx_4_each_gets_half_of_the_memory_at_most() {
    let memory = |name, size| linux(name, &format!("memory = \"{size}GB\""));
    let many: String = ["one", "two", "three"]
        .map(|name| memory(name, 12))
        .concat();
    let all = plan(&file(&many), &machine(&file("")));
    assert_eq!((all.changes.len(), impossible(&all)), (3, vec![]));
    let there = machine(&file(&memory("one", 4)));
    for too_much in [memory("one", 13), memory("one", 4) + &memory("new", 13)] {
        let plan = plan(&file(&too_much), &there);
        let [(_, why)] = impossible(&plan)[..] else {
            panic!("{plan:?}");
        };
        assert!(why.contains("it would get 13GB"), "{why}");
    }
}
