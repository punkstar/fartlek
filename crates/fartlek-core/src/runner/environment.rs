//! The environment that a runner starts with (RUN-33, RUN-34).
//!
//! It is made in one place, from the runner's record and its account's user, so it is the same
//! at every start. It travels to the runner in the description of its service. A service manager
//! adds variables of its own on the way, so the description also says which ones are the
//! runner's, and the shim passes on no others.

use std::collections::BTreeMap;

use super::Settings;
use crate::package::MachineKind;

/// Holds the names of the runner's own variables. The shim reads it, and the runner does not get
/// it. A runner's own variable cannot have this name.
pub const LISTED_IN: &str = "FARTLEK_RUNNER_ENV";

/// The environment of a runner whose jobs run as this user. What a person set for the runner
/// wins over what it would have otherwise.
pub fn environment(
    machine: MachineKind,
    user: &str,
    home: &str,
    settings: &Settings,
) -> BTreeMap<String, String> {
    // A user's own shell is not looked up, so that a runner starts with exactly what is here.
    let (path, shell, language) = match machine {
        MachineKind::MacArm64 | MachineKind::MacX64 => (
            "/opt/homebrew/bin:/opt/homebrew/sbin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin",
            "/bin/zsh",
            "en_US.UTF-8",
        ),
        MachineKind::LinuxArm64 | MachineKind::LinuxX64 => (
            "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
            "/bin/bash",
            "C.UTF-8",
        ),
    };
    let every_runner_s = [
        ("HOME", home),
        ("LANG", language),
        ("LOGNAME", user),
        ("PATH", path),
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
    runner.remove(LISTED_IN);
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
        environment(machine, "ci", "/homes/ci", &settings)
    }

    #[test]
    fn run_33_a_runner_gets_what_the_spec_lists_and_its_own() {
        let spec = include_str!("../../../../specs/runners/spec.md");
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
        let spec = include_str!("../../../../specs/runners/spec.md");
        for machine in [MachineKind::MacArm64, MachineKind::MacX64] {
            let path = format!("`{}`", made(machine, &[])["PATH"]);
            assert!(spec.contains(&path), "{path}");
        }
    }

    #[test]
    fn run_33_a_service_says_which_variables_are_the_runner_s() {
        let env = made(MachineKind::MacArm64, &[("A", "1"), (LISTED_IN, "PATH")]);
        let service = service_environment(env);
        let listed = "A,HOME,LANG,LOGNAME,PATH,SHELL,TMPDIR,USER";
        assert_eq!(service[LISTED_IN], listed);
        assert_eq!(service.len(), 9);
    }
}
