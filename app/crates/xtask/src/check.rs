//! `cargo xtask check`: everything that must pass before a pull request is reviewed.

use std::env;
use std::path::Path;
use std::process::Command;

use crate::{graph, proto, specs, workspace_root};

/// The pinned toolchain: `rust-version` in the workspace's `Cargo.toml`.
const PINNED_RUST: &str = env!("CARGO_PKG_RUST_VERSION");

struct Step {
    name: &'static str,
    run: Run,
}

enum Run {
    Cargo(&'static [&'static str]),
    Own(fn(&Path) -> Result<(), String>),
}

const STEPS: &[Step] = &[
    Step {
        name: "formatting",
        run: Run::Cargo(&["fmt", "--all", "--check"]),
    },
    Step {
        name: "the specs' statuses",
        run: Run::Own(specs::check_statuses),
    },
    Step {
        name: "store boundary",
        run: Run::Own(graph::check_store_boundary),
    },
    Step {
        name: "generated code",
        run: Run::Own(proto::check_generated),
    },
    Step {
        name: "API lint",
        run: Run::Own(proto::check_lint),
    },
    Step {
        name: "API compatibility",
        run: Run::Own(proto::check_compatible),
    },
    Step {
        name: "lints",
        run: Run::Cargo(&[
            "clippy",
            "--workspace",
            "--all-targets",
            "--all-features",
            "--locked",
            "--",
            "--deny",
            "warnings",
        ]),
    },
    Step {
        name: "tests",
        run: Run::Cargo(&["test", "--workspace", "--all-features", "--locked"]),
    },
];

pub fn run() -> Result<(), String> {
    println!("==> toolchain");
    let output = Command::new("rustc")
        .arg("--version")
        .current_dir(workspace_root())
        .output()
        .map_err(|error| format!("Could not run rustc: {error}. Install Rust from rustup.rs."))?;
    check_toolchain(&String::from_utf8_lossy(&output.stdout))?;

    // Cargo sets CARGO to the cargo that started us, so every step uses the same toolchain.
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    for step in STEPS {
        println!("==> {}", step.name);
        let cargo_args = match step.run {
            Run::Cargo(args) => args,
            Run::Own(check) => {
                check(workspace_root())?;
                continue;
            }
        };
        let status = Command::new(&cargo)
            .args(cargo_args)
            .current_dir(workspace_root())
            .status()
            .map_err(|error| format!("Could not run cargo for {}: {error}.", step.name))?;
        if !status.success() {
            return Err(format!(
                "The check stopped at {}: `cargo {}` failed. Fix what it printed above, \
                 then run `cargo xtask check` again.",
                step.name,
                cargo_args.join(" ")
            ));
        }
    }

    println!("All checks passed.");
    Ok(())
}

/// Takes what `rustc --version` printed, such as `rustc 1.2.3 (abc 2026-01-01)`.
fn check_toolchain(rustc_version: &str) -> Result<(), String> {
    let found = rustc_version.split_whitespace().nth(1).unwrap_or("unknown");
    if found == PINNED_RUST {
        return Ok(());
    }
    Err(format!(
        "The Rust toolchain is {found}, but this repository is pinned to {PINNED_RUST}. \
         Run `rustup override set {PINNED_RUST}` in the repository, then run \
         `cargo xtask check` again."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn the_pinned_toolchain_is_accepted() {
        let printed = format!("rustc {PINNED_RUST} (0123456789 2026-01-01)\n");
        assert_eq!(check_toolchain(&printed), Ok(()));
    }

    #[test]
    fn another_toolchain_is_refused_with_the_fix() {
        for printed in ["rustc 1.0.0 (0123456789 2015-05-13)\n", ""] {
            let message = check_toolchain(printed).unwrap_err();
            assert!(message.contains(&format!("rustup override set {PINNED_RUST}")));
        }
    }

    /// `unsafe` is forbidden by the workspace's lints, so a crate that does not inherit
    /// them would escape the rule. Only `fartlek-platform` may.
    #[test]
    fn only_the_platform_crate_may_use_unsafe() {
        let mut opted_out = Vec::new();
        for entry in fs::read_dir(workspace_root().join("crates")).unwrap() {
            let path = entry.unwrap().path();
            let manifest = fs::read_to_string(path.join("Cargo.toml")).unwrap();
            if !manifest.contains("[lints]\nworkspace = true\n") {
                opted_out.push(path.file_name().unwrap().to_owned());
            }
        }
        assert_eq!(opted_out, ["fartlek-platform"]);
    }

    /// Only the platform seam's `Layout` says where files go. Tests and messages count too.
    #[test]
    fn dmn_11_only_the_platform_spells_out_system_paths() {
        // In two parts, so that this file does not find itself.
        let system_paths = ["db", "lib", "log", "run"].map(|dir| format!("{dir}/{}", "fartlek"));
        let mut to_visit = vec![workspace_root().join("crates")];
        while let Some(path) = to_visit.pop() {
            if path.is_dir() {
                if !path.ends_with("fartlek-platform") && !path.ends_with("node_modules") {
                    to_visit.extend(
                        fs::read_dir(path)
                            .unwrap()
                            .map(|entry| entry.unwrap().path()),
                    );
                }
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                let source = fs::read_to_string(&path).unwrap();
                for system_path in &system_paths {
                    assert!(!source.contains(system_path), "{path:?} has {system_path}");
                }
            }
        }
    }
}
