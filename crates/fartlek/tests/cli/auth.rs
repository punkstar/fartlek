//! `fartlek auth` (GH-1 to GH-7).

use insta::assert_snapshot;

use crate::harness::{ScriptedDaemon, SimulatedDaemon, fartlek};

#[test]
fn gh_6_without_a_token_it_says_how_to_sign_in() {
    let home = tempfile::tempdir().unwrap();
    assert_snapshot!(fartlek(&["auth", "status"]).home(home.path()).run());
}

#[test]
fn dmn_9_gh_6_a_real_daemon_is_not_asked_where_github_is() {
    // It answers nothing but `GetInfo`, and says that it is not simulated.
    let daemon = ScriptedDaemon::with_version(env!("CARGO_PKG_VERSION"));
    let home = tempfile::tempdir().unwrap();
    let command = fartlek(&["auth", "status"]).socket(&daemon.socket());
    let shown = command.home(home.path()).run();
    assert_eq!(shown.code, 4, "{shown}");
    assert!(shown.stderr.contains("no GitHub token was found"));
}

#[test]
fn gh_3_login_needs_to_be_told_where_the_token_comes_from() {
    let shown = fartlek(&["auth", "login"]).run();
    assert_eq!(shown.code, 2, "{shown}");
    assert!(shown.stderr.contains("--with-token"), "{shown}");
}

/// An easy mistake to make.
#[test]
fn gh_7_a_token_on_the_command_line_is_not_repeated() {
    const TOKEN: &str = "ghp_not_a_real_token";
    let joined = format!("--with-token={TOKEN}");
    let wrong: [&[&str]; 4] = [
        &["auth", "login", "--with-token", TOKEN],
        &["auth", "login", &joined],
        &["auth", TOKEN],
        &["auth", "status", "--color", TOKEN],
    ];
    for args in wrong {
        let shown = fartlek(args).run();
        assert_eq!(shown.code, 2, "{shown}");
        assert!(!shown.stderr.contains("ghp_"), "{}", shown.stderr);
        assert!(!shown.stdout.contains("ghp_"), "{}", shown.stdout);
    }
}

#[test]
fn gh_3_a_token_is_not_typed_where_it_can_be_seen() {
    let command = fartlek(&["auth", "login", "--with-token"]);
    let home = tempfile::tempdir().unwrap();
    let shown = command.home(home.path()).stdin_on_terminal().run();
    assert_ne!(shown.code, 0, "{shown}");
    // Until F-011b, macOS refuses for another reason first.
    if cfg!(target_os = "linux") {
        assert_eq!(shown.code, 2, "{shown}");
        assert!(shown.stderr.contains("--with-token < file"), "{shown}");
    }
}

#[test]
fn gh_3_gh_9_a_simulation_leaves_the_saved_token_alone() {
    let daemon = SimulatedDaemon::start();
    let home = tempfile::tempdir().unwrap();
    let command = daemon.command(&["auth", "login", "--with-token"]);
    let shown = command.home(home.path()).stdin("a-real-token").run();
    assert_snapshot!(shown);
    let shown = daemon.command(&["auth", "logout"]).home(home.path()).run();
    assert_eq!(shown.code, 1, "{shown}");
    assert_eq!(std::fs::read_dir(home.path()).unwrap().count(), 0);
}

/// Until F-011b. A plain file is not a way out on macOS.
#[cfg(target_os = "macos")]
#[test]
fn gh_3_macos_saves_no_token_in_a_plain_file() {
    let home = tempfile::tempdir().unwrap();
    let command = fartlek(&["auth", "login", "--with-token"]);
    let shown = command.home(home.path()).stdin("a-real-token").run();
    assert_eq!(shown.code, 1, "{shown}");
    assert!(
        shown
            .stderr
            .contains("does not save a token in a plain file")
    );
    assert_eq!(std::fs::read_dir(home.path()).unwrap().count(), 0);
    let shown = fartlek(&["auth", "logout"]).home(home.path()).run();
    assert_eq!(shown.code, 0, "{shown}");
}

/// What a person sees who really signs in to github.com.
#[cfg(target_os = "linux")]
mod dot_com {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    use fartlek_github::fake::PRETEND_TOKEN;

    use super::*;
    use crate::harness::{DotCom, Fartlek};

    const VARIABLES: [&str; 3] = ["FARTLEK_GITHUB_TOKEN", "GH_TOKEN", "GITHUB_TOKEN"];
    const LOGIN: [&str; 3] = ["auth", "login", "--with-token"];
    const FILE: &str = ".config/fartlek/github-token";
    /// One that GitHub does not know.
    const UNKNOWN: &str = "ghp_not_a_real_token";

    /// Installs a `gh` that has this token, and returns the `PATH` to find it.
    fn install_gh(dot_com: &DotCom, token: &str) -> String {
        let dir = dot_com.home().join("bin");
        // A shell writes it, because Linux does not run a file that this process, or one
        // it is just starting, has open for writing.
        let write = "mkdir -p \"$1\"; printf '#!/bin/sh\\necho %s\\n' \"$2\" >\"$1/gh\"; \
                     chmod 755 \"$1/gh\"";
        let mut shell = std::process::Command::new("sh");
        shell.args(["-c", write, "sh"]).arg(&dir).arg(token);
        assert!(shell.status().expect("it works").success());
        dir.to_str().expect("it works").to_owned()
    }

    fn status(dot_com: &DotCom) -> Fartlek {
        dot_com.command(&["auth", "status"])
    }

    #[test]
    fn cli_20_cli_22_gh_3_gh_4_gh_5_signing_in_and_out() {
        let dot_com = DotCom::start();
        let given = format!("{PRETEND_TOKEN}\n");
        let dry_run = |args: &[&str]| dot_com.command(&[args, &["--dry-run"]].concat());
        let shown = dry_run(&LOGIN).stdin(&given).run();
        assert_snapshot!("cli_22_login", shown);
        assert_snapshot!("cli_22_logout_nothing", dry_run(&["auth", "logout"]).run());
        assert_eq!(status(&dot_com).run().code, 4, "it was not saved");
        assert_snapshot!("login", dot_com.command(&LOGIN).stdin(&given).run());
        let file = dot_com.home().join(FILE);
        let mode = fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_snapshot!("status", status(&dot_com).run());

        let beside = file.with_file_name("other");
        fs::write(&beside, "").unwrap();
        assert_snapshot!("cli_22_logout", dry_run(&["auth", "logout"]).run());
        assert!(file.exists());
        assert_snapshot!("logout", dot_com.command(&["auth", "logout"]).run());
        assert!(!file.exists());
        assert!(beside.exists());
        assert_snapshot!("logout_again", dot_com.command(&["auth", "logout"]).run());
        assert_eq!(status(&dot_com).run().code, 4);
    }

    #[test]
    fn gh_3_a_token_that_github_does_not_accept_is_not_saved() {
        let dot_com = DotCom::start();
        for (given, code) in [(UNKNOWN, 4), ("two words", 4), ("", 4)] {
            let shown = dot_com.command(&LOGIN).stdin(given).run();
            assert_eq!(shown.code, code, "{shown}");
            assert!(!dot_com.home().join(FILE).exists());
        }
    }

    #[test]
    fn gh_3_the_configuration_directory_can_be_elsewhere() {
        let dot_com = DotCom::start();
        let elsewhere = dot_com.home().join("elsewhere");
        let command = dot_com.command(&LOGIN).stdin(PRETEND_TOKEN);
        let shown = command
            .env("XDG_CONFIG_HOME", elsewhere.to_str().unwrap())
            .run();
        assert_eq!(shown.code, 0, "{shown}");
        assert!(elsewhere.join("fartlek/github-token").exists());
        // One that is not absolute means nothing.
        let command = dot_com.command(&LOGIN).stdin(PRETEND_TOKEN);
        let shown = command.env("XDG_CONFIG_HOME", "elsewhere").run();
        assert_eq!(shown.code, 0, "{shown}");
        assert!(dot_com.home().join(FILE).exists());
    }

    #[test]
    fn gh_4_status_says_where_the_token_came_from() {
        let dot_com = DotCom::start();
        let json = |command: Fartlek| -> serde_json::Value {
            let shown = command.run();
            assert_eq!(shown.code, 0, "{shown}");
            serde_json::from_str(&shown.stdout).expect("one JSON document")
        };
        let status = || dot_com.command(&["auth", "status", "--json"]);

        let path = install_gh(&dot_com, PRETEND_TOKEN);
        let said = json(status().env("PATH", &path));
        assert_eq!(said["login"], "pretend-person");
        assert_eq!(said["token_from"], "gh");

        // Each source from here on is used although the one after it has a bad token.
        let path = install_gh(&dot_com, UNKNOWN);
        dot_com.command(&LOGIN).stdin(PRETEND_TOKEN).run();
        let said = json(status().env("PATH", &path));
        assert_eq!(said["token_from"], "file");
        let file = dot_com.home().join(FILE);
        assert_eq!(said["file"], file.to_str().unwrap());

        fs::write(&file, UNKNOWN).unwrap();
        for (number, name) in VARIABLES.iter().enumerate() {
            let mut command = status().env("PATH", &path).env(name, PRETEND_TOKEN);
            for later in &VARIABLES[number + 1..] {
                command = command.env(later, UNKNOWN);
            }
            let said = json(command);
            assert_eq!(said["token_from"], "environment");
            assert_eq!(said["variable"], *name);
        }
    }

    #[test]
    fn gh_4_gh_8_a_token_that_is_not_accepted_is_named_by_where_it_came_from() {
        let dot_com = DotCom::start();
        let path = install_gh(&dot_com, UNKNOWN);
        assert_snapshot!(
            "bad_token_from_gh",
            status(&dot_com).env("PATH", &path).run()
        );

        dot_com.command(&LOGIN).stdin(PRETEND_TOKEN).run();
        fs::write(dot_com.home().join(FILE), UNKNOWN).unwrap();
        assert_snapshot!("bad_token_saved", status(&dot_com).run());

        let shown = status(&dot_com).env("GH_TOKEN", UNKNOWN).run();
        assert_snapshot!("bad_token_in_a_variable", shown);
        let shown = status(&dot_com).env("GH_TOKEN", "two words").run();
        assert_snapshot!("no_token_in_a_variable", shown);

        // The next source has one that GitHub accepts, and is not tried.
        fs::write(dot_com.home().join(FILE), PRETEND_TOKEN).unwrap();
        assert_eq!(status(&dot_com).run().code, 0);
        let shown = status(&dot_com).env("GH_TOKEN", UNKNOWN).run();
        assert_eq!(shown.code, 4, "{shown}");
        assert!(shown.stderr.contains("GH_TOKEN"), "{shown}");
    }

    #[test]
    fn gh_1_login_says_when_another_token_goes_first() {
        let dot_com = DotCom::start();
        let command = dot_com.command(&LOGIN).stdin(PRETEND_TOKEN);
        let shown = command.env("GH_TOKEN", UNKNOWN).run();
        assert_eq!(shown.code, 0, "{shown}");
        assert!(shown.stderr.contains("GH_TOKEN is set"), "{shown}");
    }

    /// Puts a token everywhere one can be, runs every command in every way it can print, and
    /// looks for the token in all of it. Once with a token that GitHub accepts, so that the
    /// commands get to their end, and once with one it does not, so that they fail.
    #[test]
    fn gh_7_no_command_ever_shows_a_token() {
        const MODES: [&[&str]; 6] = [
            &[],
            &["--json"],
            &["--verbose"],
            &["--verbose", "--json"],
            &["--quiet"],
            &["--color", "always", "--verbose"],
        ];
        let dot_com = DotCom::start();
        let mut looked_at = 0;
        for token in [PRETEND_TOKEN, UNKNOWN] {
            let path = install_gh(&dot_com, token);
            // `None` leaves the variables empty, for the saved token and then for `gh`.
            let sources = VARIABLES.iter().copied().map(Some).chain([None, None]);
            for (number, variable) in sources.enumerate() {
                for mode in MODES {
                    let file = dot_com.home().join(FILE);
                    if number == VARIABLES.len() + 1 {
                        let _ = fs::remove_file(&file);
                    } else {
                        fs::create_dir_all(file.parent().unwrap()).unwrap();
                        fs::write(&file, token).unwrap();
                        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
                    }
                    for args in [&LOGIN[..], &["auth", "status"], &["auth", "logout"]] {
                        if args == LOGIN && number == VARIABLES.len() + 1 {
                            continue;
                        }
                        let command = dot_com.command(&[args, mode].concat());
                        let mut command = command.env("PATH", &path).stdin(token);
                        if let Some(name) = variable {
                            command = command.env(name, token);
                        }
                        let shown = command.run();
                        let fails = token == UNKNOWN && args[1] != "logout";
                        assert_eq!(shown.code, if fails { 4 } else { 0 }, "{shown}");
                        assert!(!shown.stdout.contains(token), "{args:?} {mode:?}");
                        assert!(!shown.stderr.contains(token), "{args:?} {mode:?}");
                        looked_at += shown.stdout.len() + shown.stderr.len();
                    }
                }
            }
        }
        assert!(looked_at > 0);
        assert!(!dot_com.github.log().contains(PRETEND_TOKEN));
    }
}
