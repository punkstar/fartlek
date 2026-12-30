//! What the workspace's crates may depend on.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

/// The only crate that may use SQLite.
const STORE: &str = "fartlek-store";

/// The only crate that may use the store.
const DAEMON: &str = "fartlek-daemon";

/// Fails when a crate other than the store could open the database (DMN-70).
///
/// It reads `Cargo.lock`, which lists every dependency there could be: optional ones, those
/// for tests and those for other systems included.
pub fn check_store_boundary(root: &Path) -> Result<(), String> {
    let path = root.join("Cargo.lock");
    let lock = fs::read_to_string(&path)
        .map_err(|error| format!("Could not read {}: {error}.", path.display()))?;
    store_boundary(&lock)
}

fn store_boundary(lock: &str) -> Result<(), String> {
    let packages = packages_in(lock);
    if !packages.contains_key(STORE) {
        return Err(format!(
            "Could not check who can open the store: Cargo.lock does not list {STORE}. If it \
             was renamed, rename it in crates/xtask/src/graph.rs too."
        ));
    }
    for (name, package) in &packages {
        if !package.in_workspace || name == STORE {
            continue;
        }
        if name != DAEMON && package.dependencies.contains(STORE) {
            return Err(format!(
                "{name} depends on {STORE}, but only {DAEMON} may use the store. Remove the \
                 dependency and ask the daemon through fartlek-api instead."
            ));
        }
        if let Some(sqlite) = sqlite_reached_from(name, &packages) {
            return Err(format!(
                "{name} depends on SQLite, through {sqlite}, but only {STORE} may. Remove the \
                 dependency and add what you need to {STORE} instead."
            ));
        }
    }
    Ok(())
}

/// The first SQLite package that `start` reaches without going through the store.
fn sqlite_reached_from(start: &str, packages: &BTreeMap<String, Package>) -> Option<String> {
    let mut seen = BTreeSet::from([STORE.to_owned()]);
    let mut to_visit = vec![start.to_owned()];
    while let Some(name) = to_visit.pop() {
        if !seen.insert(name.clone()) {
            continue;
        }
        if name.contains("sqlite") {
            return Some(name);
        }
        if let Some(package) = packages.get(&name) {
            to_visit.extend(package.dependencies.iter().cloned());
        }
    }
    None
}

#[derive(Default)]
struct Package {
    /// A package of this repository has no `source` in the lock file.
    in_workspace: bool,
    dependencies: BTreeSet<String>,
}

/// Reads the few lines of the lock file that matter here. Versions of one package are
/// counted as one package.
fn packages_in(lock: &str) -> BTreeMap<String, Package> {
    let mut packages = BTreeMap::<String, Package>::new();
    for block in lock.split("[[package]]").skip(1) {
        let Some(name) = block
            .lines()
            .find_map(|line| line.strip_prefix("name = \"")?.strip_suffix('"'))
        else {
            continue;
        };
        let package = packages.entry(name.to_owned()).or_default();
        package.in_workspace |= !block.lines().any(|line| line.starts_with("source = "));
        // A dependency is ` "name",` or, where versions differ, ` "name 1.2.3",`.
        package.dependencies.extend(
            block
                .lines()
                .filter_map(|line| line.strip_prefix(" \"")?.strip_suffix("\","))
                .filter_map(|dependency| dependency.split(' ').next())
                .map(str::to_owned),
        );
    }
    packages
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace_root;

    /// A lock file with the store, the daemon and one more crate of ours.
    fn lock_with(other: &str, dependency: &str) -> String {
        format!(
            r#"version = 4

[[package]]
name = "fartlek-daemon"
version = "0.1.0"
dependencies = [
 "fartlek-store",
]

[[package]]
name = "fartlek-store"
version = "0.1.0"
dependencies = [
 "rusqlite",
]

[[package]]
name = "innocent"
version = "1.0.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
dependencies = [
 "libsqlite3-sys",
]

[[package]]
name = "{other}"
version = "0.1.0"
dependencies = [
 "{dependency}",
]
"#
        )
    }

    #[test]
    fn dmn_70_only_the_store_depends_on_sqlite() {
        assert_eq!(check_store_boundary(workspace_root()), Ok(()));
        // The daemon reaches SQLite through the store, and that is allowed.
        assert_eq!(
            store_boundary(&lock_with("fartlek", "fartlek-daemon")),
            Ok(())
        );
    }

    #[test]
    fn dmn_70_another_crate_that_depends_on_sqlite_is_refused() {
        for dependency in ["rusqlite", "rusqlite 0.44.0", "innocent"] {
            let message = store_boundary(&lock_with("fartlek-tui", dependency)).unwrap_err();
            assert!(
                message.starts_with("fartlek-tui depends on SQLite"),
                "{message}"
            );
        }
    }

    #[test]
    fn dmn_70_only_the_daemon_may_use_the_store() {
        let message = store_boundary(&lock_with("fartlek-tui", "fartlek-store")).unwrap_err();
        assert!(
            message.starts_with("fartlek-tui depends on fartlek-store"),
            "{message}"
        );
    }
}
