//! The environment that a runner starts with (RUN-33, RUN-34, ACC-30).
//!
//! It is made in one place, from the runner's record, its account's and the account's user, so it is
//! the same at every start, and nobody's shell profile is read for it (ACC-31). It travels to the runner in the description of its service. A service manager
//! adds variables of its own on the way, so the description also says which ones are the
//! runner's, and the shim passes on no others.

use std::collections::BTreeMap;

use super::Settings;
use crate::account::SearchPath;
use crate::package::MachineKind;

/// Holds the names of the runner's own variables. The shim reads it, and the runner does not get
/// it. It starts as names of GitHub's runner do, so nobody can set a variable that is called this
/// (RUN-4).
pub const LISTED_IN: &str = "RUNNER_FARTLEK_ENV";

/// The `PATH` of a runner whose account has none of its own (RUN-34).
pub fn default_path(machine: MachineKind) -> &'static str {
    match machine {
        MachineKind::MacArm64 | MachineKind::MacX64 => {
            "/opt/homebrew/bin:/opt/homebrew/sbin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"
        }
        MachineKind::LinuxArm64 | MachineKind::LinuxX64 => {
            "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
        }
    }
}

/// The environment of a runner whose jobs run as this user. `path` is the account's own `PATH`, if it
/// has one (ACC-30). What a person set for the runner wins over what it would have otherwise.
pub fn environment(
    machine: MachineKind,
    user: &str,
    home: &str,
    path: Option<&SearchPath>,
    settings: &Settings,
) -> BTreeMap<String, String> {
    // A user's own shell is not looked up, so that a runner starts with exactly what is here.
    let (shell, language) = match machine {
        MachineKind::MacArm64 | MachineKind::MacX64 => ("/bin/zsh", "en_US.UTF-8"),
        MachineKind::LinuxArm64 | MachineKind::LinuxX64 => ("/bin/bash", "C.UTF-8"),
    };
    let every_runner_s = [
        ("HOME", home),
        ("LANG", language),
        ("LOGNAME", user),
        (
            "PATH",
            path.map_or_else(|| default_path(machine), SearchPath::as_str),
        ),
        ("SHELL", shell),
        // The one directory for this that every user of every system has.
        ("TMPDIR", "/tmp"),
        ("USER", user),
    ];
    let every_runner_s = every_runner_s.map(|(name, value)| (name.to_owned(), value.to_owned()));
    let own = settings.env.iter();
    let own = own.map(|(name, value)| (name.to_string(), value.clone()));
    every_runner_s.into_iter().chain(own).collect()
}

/// The environment of the runner's service: the runner's, and the list of its names.
pub fn service_environment(mut runner: BTreeMap<String, String>) -> BTreeMap<String, String> {
    // No name has a comma.
    let names: Vec<_> = runner.keys().map(String::as_str).collect();
    let names = names.join(",");
    runner.insert(LISTED_IN.to_owned(), names);
    runner
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::Run;

    fn made(machine: MachineKind, env: &[(&str, &str)]) -> BTreeMap<String, String> {
        let settings = Settings::new([], env.iter().copied(), Run::Running).unwrap();
        environment(machine, "ci", "/homes/ci", None, &settings)
    }

    #[test]
    fn run_33_a_runner_gets_what_the_spec_lists_and_its_own() {
        let spec = include_str!("../../../../../specs/runners/spec.md");
        let rule = spec.split("- **").find(|rule| rule.starts_with("RUN-33"));
        let quoted = rule.unwrap().split('`').skip(1).step_by(2);
        let mut names: Vec<_> = quoted.filter(|name| *name != "env").collect();
        names.sort_unstable();
        for machine in MachineKind::ALL {
            let env = made(machine, &[]);
            assert_eq!(env.keys().collect::<Vec<_>>(), names);
            assert_eq!(env["HOME"], "/homes/ci");
            assert_eq!((&*env["USER"], &*env["LOGNAME"]), ("ci", "ci"));
        }
        let env = made(MachineKind::MacArm64, &[("A", "1"), ("LANG", "C")]);
        assert_eq!((&*env["A"], &*env["LANG"]), ("1", "C"));
        assert_eq!(env.len(), names.len() + 1);
    }

    #[test]
    fn run_34_the_path_on_macos_is_the_one_in_the_spec() {
        let spec = include_str!("../../../../../specs/runners/spec.md");
        for machine in [MachineKind::MacArm64, MachineKind::MacX64] {
            let path = format!("`{}`", made(machine, &[])["PATH"]);
            assert!(spec.contains(&path), "{path}");
        }
    }

    #[test]
    fn acc_30_an_account_s_path_takes_the_place_of_the_default_and_of_nothing_else() {
        let own = SearchPath::parse("/opt/tools:/usr/bin").unwrap();
        for machine in MachineKind::ALL {
            let made = |env: &[(&str, &str)]| {
                let settings = Settings::new([], env.iter().copied(), Run::Running).unwrap();
                environment(machine, "ci", "/homes/ci", Some(&own), &settings)
            };
            let mut expected = self::made(machine, &[]);
            assert_ne!(expected["PATH"], own.as_str());
            expected.insert("PATH".to_owned(), own.to_string());
            assert_eq!(made(&[]), expected);
            // The runner's own is closer to the job than its account's.
            assert_eq!(made(&[("PATH", "/bin")])["PATH"], "/bin");
        }
    }

    /// What Fartlek tells the shim, and not the runner, is never mistaken for a person's variable.
    #[test]
    fn run_4_run_33_nobody_can_set_what_only_the_shim_is_told() {
        for name in [
            LISTED_IN,
            crate::runner::log::LOG_IN,
            crate::runner::log::RUNNER_IN,
        ] {
            assert!(Settings::new([], [(name, "1")], Run::Running).is_err());
        }
    }

    #[test]
    fn run_33_a_service_says_which_variables_are_the_runner_s() {
        let env = made(MachineKind::MacArm64, &[("A", "1")]);
        let service = service_environment(env);
        let listed = "A,HOME,LANG,LOGNAME,PATH,SHELL,TMPDIR,USER";
        assert_eq!(service[LISTED_IN], listed);
        assert_eq!(service.len(), 9);
    }
}
