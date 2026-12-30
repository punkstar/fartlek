//! `cargo xtask check`: everything that must pass before a pull request is reviewed.

use std::env;
use std::path::Path;
use std::process::Command;

/// The pinned toolchain: `rust-version` in the workspace's `Cargo.toml`.
const PINNED_RUST: &str = env!("CARGO_PKG_RUST_VERSION");

struct Step {
    name: &'static str,
    cargo_args: &'static [&'static str],
}

const STEPS: &[Step] = &[
    Step {
        name: "formatting",
        cargo_args: &["fmt", "--all", "--check"],
    },
    Step {
        name: "lints",
        cargo_args: &[
            "clippy",
            "--workspace",
            "--all-targets",
            "--all-features",
            "--locked",
            "--",
            "--deny",
            "warnings",
        ],
    },
    Step {
        name: "tests",
        cargo_args: &["test", "--workspace", "--all-features", "--locked"],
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
        let status = Command::new(&cargo)
            .args(step.cargo_args)
            .current_dir(workspace_root())
            .status()
            .map_err(|error| format!("Could not run cargo for {}: {error}.", step.name))?;
        if !status.success() {
            return Err(format!(
                "The check stopped at {}: `cargo {}` failed. Fix what it printed above, \
                 then run `cargo xtask check` again.",
                step.name,
                step.cargo_args.join(" ")
            ));
        }
    }

    println!("All checks passed.");
    Ok(())
}

fn workspace_root() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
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
}
