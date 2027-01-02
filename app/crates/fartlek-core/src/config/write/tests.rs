use super::*;
use crate::account::SearchPath;
use crate::config::{File, Plan, Runner};
use crate::runner::{GIB, Mac};
use crate::storage::StorageRoot;

/// The machine that a file describes.
fn machine(text: &str) -> Machine {
    let file = File::read(text).unwrap_or_else(|wrong| panic!("{wrong:?}\n{text}"));
    let accounts = file.accounts.iter().map(|account| KnownAccount {
        name: account.name.clone(),
        user: account.user.clone(),
        path: account.path.clone(),
        state: AccountState::Ready,
    });
    let known = |runner: &Runner| KnownRunner {
        identity: runner.identity.clone(),
        settings: runner.settings.clone(),
        condition: Condition::Whole,
    };
    let root = file.storage_root.clone();
    Machine {
        has_translator: true,
        mac: Mac {
            cores: 12,
            memory: 24 * GIB,
        },
        simulated: false,
        metrics: file.metrics.unwrap_or(Metrics::Off),
        storage_root: root.unwrap_or(StorageRoot::parse("/data").unwrap()),
        accounts: accounts.collect(),
        runners: file.runners.iter().map(known).collect(),
    }
}

/// Exports a machine and plans with that. Nothing may have to be done, not even with `--prune`.
fn exported(machine: &Machine) -> String {
    let text = machine.to_file();
    let file = File::read(&text).unwrap_or_else(|wrong| panic!("{wrong:?}\n{text}"));
    let plan = Plan::new(&file, machine, true, &[]).unwrap();
    assert_eq!(plan, Plan::default(), "{text}");
    text
}

const ACCOUNT: &str = "version = 1\n[accounts.ci]\nkind = \"managed\"\n";

#[test]
fn cfg_40_cfg_41_the_example_of_the_spec_comes_back_as_it_is() {
    let spec = include_str!("../../../../../../specs/config/spec.md");
    let (_, rest) = spec.split_once("```toml\n").unwrap();
    let example = rest.split_once("```").unwrap().0;
    let text = exported(&machine(example));
    // Only the order of the keys may differ.
    let lines = |text: &str| -> BTreeSet<String> { text.lines().map(str::to_owned).collect() };
    assert_eq!(lines(&text), lines(example), "{text}");
}

#[test]
fn cfg_40_a_machine_with_nothing_is_a_file_too() {
    let text = exported(&machine("version = 1"));
    assert_eq!(text, "version = 1\n\n[storage]\nroot = \"/data\"\n");
}

#[test]
fn cfg_40_met_6_metrics_are_in_it_only_when_they_are_on() {
    let on = exported(&machine("version = 1\nmetrics.listen = \"[::1]:10062\""));
    assert!(on.contains("[metrics]\nlisten = \"[::1]:10062\"\n"), "{on}");
    let off = exported(&machine("version = 1\nmetrics.listen = \"off\""));
    assert!(!off.contains("metrics"), "{off}");
}

#[test]
fn cfg_40_whatever_a_value_holds_comes_back() {
    let mut there = machine(&format!(
        "{ACCOUNT}[[runners]]\nname = \"web\"\norg = \"acme\"\ngroup = \"The \\\"big\\\" \\\\ one\"\n"
    ));
    let values = [
        "",
        " ",
        "\"",
        "'",
        "'''",
        "\"\"\"",
        "a\nb",
        "\r\n",
        "\\",
        "\t",
        "\u{1b}[31m",
        "\u{7f}",
        "é\u{202e}",
        "#",
        "a = 1",
        "[x]",
        "\\u0041",
        "\n",
        "line\n\"\"\"\n'''\n",
    ];
    let names: Vec<_> = (0..values.len())
        .map(|number| format!("V{number}"))
        .collect();
    let env = names.iter().map(String::as_str).zip(values);
    there.runners[0].settings =
        crate::runner::Settings::new(["a\"b", "c'd", "e\\f"], env, Run::Stopped).unwrap();
    there.accounts[0].path = Some(SearchPath::parse("/a \"b\":/c\\d").unwrap());
    there.storage_root = StorageRoot::parse("/my \"data\"").unwrap();
    exported(&there);
}

#[test]
fn cfg_41_several_are_one_entry_for_as_long_as_they_are_alike() {
    let pool = format!("{ACCOUNT}[[runners]]\nname = \"web\"\norg = \"acme\"\ncount = 11\n");
    let there = machine(&pool);
    let entries = |machine: &Machine| -> Vec<(String, Option<usize>)> {
        exported(machine);
        let entries = machine.entries().into_iter();
        entries
            .map(|(name, count, _)| (name.to_owned(), count))
            .collect()
    };
    assert_eq!(entries(&there), [("web".to_owned(), Some(11))]);

    // One that differs in anything, or that is gone from between, and each stands for itself.
    let mut other = there.clone();
    other.runners[3].settings.run = Run::Stopped;
    let mut gone = there.clone();
    gone.runners.remove(3);
    for (machine, count) in [(other, 11), (gone, 10)] {
        let entries = entries(&machine);
        assert_eq!(entries.len(), count);
        assert!(entries.iter().all(|(_, count)| count.is_none()));
    }
    // The last can go.
    let mut fewer = there.clone();
    fewer.runners.pop();
    assert_eq!(entries(&fewer), [("web".to_owned(), Some(10))]);
    // The only one that is left is still called `web-1`.
    fewer.runners.truncate(1);
    assert_eq!(entries(&fewer), [("web-1".to_owned(), None)]);
    // Two that were made alone are no pool, whatever they are called.
    let alone = there.runners[..2].iter().map(|runner| {
        let one = &runner.identity;
        format!("[[runners]]\nname = \"{}\"\norg = \"acme\"\n", one.name())
    });
    let alone = machine(&format!("{ACCOUNT}{}", alone.collect::<String>()));
    assert_eq!(entries(&alone).len(), 2);
}

#[test]
fn cfg_7_cfg_40_what_cannot_be_as_it_is_or_should_not_be_there_is_said() {
    let mut there = machine(&format!(
        "{ACCOUNT}[accounts.old]\nkind = \"managed\"\n[[runners]]\nname = \"web\"\norg = \
         \"acme\"\naccount = \"ci\"\ncount = 3\nenv.T = \"ghp_not_a_real_token\"\n"
    ));
    let warnings = there.not_for_a_file();
    assert_eq!(warnings.len(), 3);
    for warning in &warnings {
        assert!(
            warning.contains("`T`") && !warning.contains("ghp_"),
            "{warning}"
        );
    }
    there.runners[1].condition = Condition::Broken("it broke".to_owned());
    there.runners[2].condition = Condition::Removing;
    there.accounts[1].state = AccountState::Deleting;
    let said = there.not_for_a_file().join("\n");
    assert!(said.contains("The runner `web-2` has failed."), "{said}");
    for gone in [
        "The runner `web-3` is being removed",
        "The account `old` is being deleted",
    ] {
        assert!(said.contains(gone), "{said}");
    }
    let text = there.to_file();
    let file = File::read(&text).unwrap();
    assert_eq!((file.runners.len(), file.accounts.len()), (2, 1), "{text}");
}

#[test]
fn cfg_7_a_variable_that_looks_like_a_secret_is_warned_of_and_stays() {
    let env = |name: &str, value: &str| {
        machine(&format!(
            "{ACCOUNT}[[runners]]\nname = \"web\"\norg = \"acme\"\nenv.{name} = {value:?}\n"
        ))
    };
    for (name, value) in [
        ("FASTLANE_PASSWORD", "hunter2"),
        ("SENTRY_AUTH_TOKEN", "hunter2"),
        ("Match_Password", "hunter2"),
        ("client_secret", "hunter2"),
        ("API_KEY", "hunter2"),
        ("KEYBOARD", "hunter2"),
        ("PLAIN", "ghp_not_a_real_token"),
    ] {
        let there = env(name, value);
        let warnings = there.not_for_a_file();
        let [warning] = &warnings[..] else {
            panic!("one warning for {name}: {warnings:?}");
        };
        assert!(warning.contains(&format!("`{name}`")), "{warning}");
        assert!(!warning.contains(value), "{warning}");
        assert!(exported(&there).contains(value));
    }
    for name in ["PLAIN", "FASTLANE_USER", "PASS"] {
        assert!(env(name, "hunter2").not_for_a_file().is_empty(), "{name}");
    }
}

#[test]
fn gui_9_a_desktop_is_exported_and_parts_a_runner_from_the_others() {
    let desktop = "version = 1\n[accounts.desktop]\nkind = \"existing\"\nuser = \"me\"\n";
    let runner = "[[runners]]\nname = \"mac\"\nrepo = \"acme/mac\"\ngui = true\ncount = 2\n";
    let mut there = machine(&format!("{desktop}{runner}"));
    let text = exported(&there);
    assert_eq!(text.matches("gui = true").count(), 1, "{text}");
    let second = &mut there.runners[1].identity;
    *second = second.clone().with_gui(false);
    let text = exported(&there);
    assert_eq!(text.matches("[[runners]]").count(), 2, "{text}");
    assert_eq!(text.matches("gui").count(), 1, "{text}");
}

#[test]
fn lnx_1_lnx_3_linux_runners_come_back_with_what_was_asked_for() {
    let text = exported(&machine(
        "version = 1\n[[runners]]\nname = \"scan\"\nrepo = \"acme/web\"\nlinux = true\ncpus = 2\n\
         memory = \"2GB\"\ndisk = \"100GB\"\ntime-limit = \"1h30m\"\ncount = 3\n",
    ));
    let (_, entry) = text.split_once("[[runners]]\n").unwrap();
    assert_eq!(
        entry,
        "name = \"scan\"\nrepo = \"acme/web\"\nlinux = true\ncpus = 2\nmemory = \"2GB\"\n\
         disk = \"100GB\"\ntime-limit = \"1h30m\"\ncount = 3\n"
    );
}

#[test]
fn lnx_60_a_linux_runner_comes_back_with_what_it_is_for() {
    let text = exported(&machine(
        "version = 1\n[[runners]]\nname = \"scan\"\nrepo = \"acme/web\"\nlinux = true\narch = \"x64\"\n\
         count = 2\n[[runners]]\nname = \"web\"\nrepo = \"acme/web\"\nlinux = true\n",
    ));
    let (_, entries) = text.split_once("[[runners]]\n").unwrap();
    assert_eq!(
        entries,
        "name = \"scan\"\nrepo = \"acme/web\"\nlinux = true\narch = \"x64\"\ncount = 2\n\n\
         [[runners]]\nname = \"web\"\nrepo = \"acme/web\"\nlinux = true\n"
    );
}
