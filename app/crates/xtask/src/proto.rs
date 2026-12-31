//! The API definitions in `proto/`: generating Rust from them, and checking them.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use tonic_prost_build::Config;

/// Where the generated Rust is committed, from `app/`.
const GENERATED_DIR: &str = "crates/fartlek-api/src/generated";

/// What a changed definition must stay compatible with.
const BASE: &str = "origin/main";

/// File names and what is in them.
type Files = BTreeMap<String, Vec<u8>>;

/// `cargo xtask gen`: replaces the committed Rust with what `proto/` says now.
pub fn generate(root: &Path) -> Result<(), String> {
    let files = generated_from(&root.join("proto"))?;
    let committed = root.join(GENERATED_DIR);
    let write = || -> io::Result<()> {
        if committed.exists() {
            fs::remove_dir_all(&committed)?;
        }
        fs::create_dir_all(&committed)?;
        files
            .iter()
            .try_for_each(|(name, content)| fs::write(committed.join(name), content))
    };
    write().map_err(|error| format!("Could not write {}: {error}.", committed.display()))?;
    println!("Wrote {} files to {GENERATED_DIR}.", files.len());
    Ok(())
}

/// Fails when the committed Rust is not what `proto/` generates.
pub fn check_generated(root: &Path) -> Result<(), String> {
    let expected = generated_from(&root.join("proto"))?;
    let committed = root.join(GENERATED_DIR);
    let found = read_files(&committed)
        .map_err(|error| format!("Could not read {}: {error}.", committed.display()))?;

    let stale: Vec<&str> = expected
        .keys()
        .chain(found.keys().filter(|name| !expected.contains_key(*name)))
        .filter(|name| expected.get(*name) != found.get(*name))
        .map(String::as_str)
        .collect();
    if stale.is_empty() {
        return Ok(());
    }
    Err(format!(
        "The generated code in {GENERATED_DIR} does not match proto/: {}. \
         Run `cargo xtask gen` and commit what it writes.",
        stale.join(", ")
    ))
}

/// Fails when a definition breaks the lint rules in `proto/buf.yaml`.
pub fn check_lint(root: &Path) -> Result<(), String> {
    if buf([OsStr::new("lint"), root.join("proto").as_os_str()])? {
        return Ok(());
    }
    Err(
        "A definition in proto/ breaks a lint rule. Fix what buf printed above, \
         then run `cargo xtask check` again."
            .to_owned(),
    )
}

/// Fails when a client built from `origin/main` could not use the API in `proto/`.
pub fn check_compatible(root: &Path) -> Result<(), String> {
    // Asked first, so that a missing branch is a failure and not "nothing to compare with".
    let commit = format!("{BASE}^{{commit}}");
    if git(root, &["rev-parse", "--verify", "--quiet", &commit]).is_err() {
        return Err(format!(
            "Could not compare proto/ with {BASE}, because this clone does not have that \
             branch. Run `git fetch origin main:refs/remotes/{BASE}`, then run \
             `cargo xtask check` again."
        ));
    }
    let top = git(root, &["rev-parse", "--show-toplevel"])?;
    let top = Path::new(top.trim_end());
    let Some(directory) = definitions_on_base(root, top)? else {
        println!("{BASE} has no API definitions yet, so there is nothing to compare with.");
        return Ok(());
    };

    let scratch = scratch_dir()?;
    let archive = scratch.path().join("base.tar");
    let output = format!("--output={}", archive.display());
    let tree = format!("{BASE}:{directory}");
    git(top, &["archive", "--format=tar", &output, &tree])?;

    let mut against = archive.into_os_string();
    against.push("#format=tar");
    let compatible = buf([
        OsStr::new("breaking"),
        root.join("proto").as_os_str(),
        OsStr::new("--against"),
        &against,
    ])?;
    if compatible {
        return Ok(());
    }
    Err(format!(
        "A change to proto/ is incompatible with {BASE}, so an older client would break. \
         Put back what buf names above and add new definitions beside it. If you did not \
         change it, your branch or your copy of {BASE} is out of date: run `git fetch`, \
         and merge the branch below yours. Then run `cargo xtask check` again."
    ))
}

/// Where `origin/main` has the definitions, from the top of the repository.
fn definitions_on_base(root: &Path, top: &Path) -> Result<Option<String>, String> {
    let here = format!(
        "{}proto",
        git(root, &["rev-parse", "--show-prefix"])?.trim_end()
    );
    let files = git(top, &["ls-tree", "-r", "--name-only", BASE])?;
    // They were at the top until the program moved into `app/` (D-018).
    let mut places = [here, "proto".to_owned()].into_iter();
    Ok(places.find(|place| {
        files.lines().any(|file| {
            file.strip_prefix(place.as_str())
                .is_some_and(|rest| rest.starts_with('/') && rest.ends_with(".proto"))
        })
    }))
}

fn generated_from(proto_dir: &Path) -> Result<Files, String> {
    let definitions = definitions_in(proto_dir)
        .map_err(|error| format!("Could not read {}: {error}.", proto_dir.display()))?;
    let (config, include) = protoc()?;
    let out = scratch_dir()?;
    tonic_prost_build::configure()
        // The generated `connect` opens network connections. Ours goes to a local socket.
        .build_transport(false)
        .emit_rerun_if_changed(false)
        // `fartlek-api` writes this one by hand, so that it does not show the secret.
        .skip_debug([".fartlek.runners.v1.Secret"])
        .out_dir(out.path())
        .include_file("mod.rs")
        .compile_with_config(config, &definitions, &[proto_dir.to_owned(), include])
        .map_err(|error| format!("Could not generate code from proto/: {error}"))?;
    read_files(out.path()).map_err(|error| format!("Could not read the generated code: {error}."))
}

/// A configuration that uses the bundled `protoc`, and the folder with Google's own
/// definitions, so that nothing has to be installed.
fn protoc() -> Result<(Config, PathBuf), String> {
    let missing = |error| format!("There is no bundled protoc for this machine: {error}.");
    let mut config = Config::new();
    config.protoc_executable(protoc_bin_vendored::protoc_bin_path().map_err(missing)?);
    let include = protoc_bin_vendored::include_path().map_err(missing)?;
    Ok((config, include))
}

/// Every `.proto` file under `dir`, in a stable order.
fn definitions_in(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            found.extend(definitions_in(&path)?);
        } else if path.extension() == Some(OsStr::new("proto")) {
            found.push(path);
        }
    }
    found.sort();
    Ok(found)
}

fn read_files(dir: &Path) -> io::Result<Files> {
    let mut files = Files::new();
    if !dir.exists() {
        return Ok(files);
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        files.insert(name, fs::read(entry.path())?);
    }
    Ok(files)
}

fn scratch_dir() -> Result<tempfile::TempDir, String> {
    tempfile::tempdir().map_err(|error| format!("Could not make a temporary directory: {error}."))
}

fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .map_err(|error| format!("Could not run git: {error}."))?;
    if !output.status.success() {
        return Err(format!(
            "`git {}` failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Runs the pinned `buf` and says whether it was satisfied. It prints its own findings.
fn buf<'a>(args: impl IntoIterator<Item = &'a OsStr>) -> Result<bool, String> {
    let program = installed_buf()?;
    let status = Command::new(&program)
        .args(args)
        .status()
        .map_err(|error| format!("Could not run {}: {error}.", program.display()))?;
    Ok(status.success())
}

/// Installs `buf` from npm, at the version and checksums in `crates/xtask/buf`, unless
/// that version is there already.
fn installed_buf() -> Result<PathBuf, String> {
    static INSTALLING: Mutex<()> = Mutex::new(());
    let _guard = INSTALLING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());

    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("buf");
    let program = dir.join("node_modules/.bin/buf");
    // `npm ci` empties node_modules, so this copy is there only after a complete install.
    let stamp = dir.join("node_modules/.installed-package-lock.json");
    let lock = fs::read(dir.join("package-lock.json"))
        .map_err(|error| format!("Could not read buf's package-lock.json: {error}."))?;
    if fs::read(&stamp).is_ok_and(|installed| installed == lock) {
        return Ok(program);
    }

    println!("Installing buf from npm.");
    let status = Command::new("npm")
        .args(["ci", "--ignore-scripts", "--no-audit", "--no-fund"])
        .current_dir(&dir)
        .status()
        .map_err(|error| {
            format!(
                "Could not run npm, which installs buf, the tool that checks proto/: {error}. \
                 Install Node.js 22 or newer from nodejs.org, then run `cargo xtask check` again."
            )
        })?;
    if !status.success() {
        return Err(
            "npm could not install buf, the tool that checks proto/. Its reason is above. \
             The first install needs the network. Then run `cargo xtask check` again."
                .to_owned(),
        );
    }
    fs::write(&stamp, lock)
        .map_err(|error| format!("Could not write {}: {error}.", stamp.display()))?;
    Ok(program)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace_root;

    /// A repository holding the real `proto/`, with nothing on `origin/main` yet.
    struct Repository(tempfile::TempDir);

    impl Repository {
        fn new() -> Self {
            let repository = Self(tempfile::tempdir().unwrap());
            let root = repository.root();
            let mut files = definitions_in(&workspace_root().join("proto")).unwrap();
            files.push(workspace_root().join("proto/buf.yaml"));
            for file in files {
                let copy = root.join(file.strip_prefix(workspace_root()).unwrap());
                fs::create_dir_all(copy.parent().unwrap()).unwrap();
                fs::copy(file, copy).unwrap();
            }
            git(root, &["init", "--quiet"]).unwrap();
            repository.commit_as_main("--allow-empty");
            repository
        }

        fn root(&self) -> &Path {
            self.0.path()
        }

        fn commit_as_main(&self, option: &str) {
            let mut args = vec!["-c", "user.name=Test", "-c", "user.email=test@localhost"];
            args.extend(["-c", "commit.gpgsign=false", "commit", "--quiet"]);
            args.extend(["--message=main", option]);
            git(self.root(), &args).unwrap();
            git(
                self.root(),
                &["update-ref", "refs/remotes/origin/main", "HEAD"],
            )
            .unwrap();
        }

        fn put_definitions_on_main(&self) {
            git(self.root(), &["add", "proto"]).unwrap();
            self.commit_as_main("--allow-empty");
        }

        /// Changes the one definition that has this text.
        fn edit(&self, from: &str, to: &str) {
            let mut edited = 0;
            for path in definitions_in(&self.root().join("proto")).unwrap() {
                let before = fs::read_to_string(&path).unwrap();
                if before.contains(from) {
                    fs::write(path, before.replace(from, to)).unwrap();
                    edited += 1;
                }
            }
            assert_eq!(edited, 1, "{from}");
        }
    }

    #[test]
    fn stale_generated_code_is_refused_until_it_is_regenerated() {
        let repository = Repository::new();
        let root = repository.root();
        let refused = |file: &str| {
            let message = check_generated(root).unwrap_err();
            assert!(message.contains(file), "{message}");
            assert!(message.contains("cargo xtask gen"), "{message}");
        };

        refused("fartlek.daemon.v1.rs");
        generate(root).unwrap();
        assert_eq!(check_generated(root), Ok(()));

        repository.edit(
            "bool simulated = 4;",
            "bool simulated = 4;\n  bool extra = 100;",
        );
        refused("fartlek.daemon.v1.rs");
        generate(root).unwrap();
        assert_eq!(check_generated(root), Ok(()));

        fs::write(root.join(GENERATED_DIR).join("left-over.rs"), "").unwrap();
        refused("left-over.rs");
        generate(root).unwrap();
        assert_eq!(check_generated(root), Ok(()));
    }

    #[test]
    fn a_definition_that_breaks_lint_is_refused() {
        let repository = Repository::new();
        assert_eq!(check_lint(repository.root()), Ok(()));

        repository.edit("bool simulated", "bool isSimulated");
        let message = check_lint(repository.root()).unwrap_err();
        assert!(message.contains("lint rule"), "{message}");
    }

    #[test]
    fn dmn_33_a_change_incompatible_with_main_is_refused() {
        let repository = Repository::new();
        repository.put_definitions_on_main();
        assert_eq!(check_compatible(repository.root()), Ok(()));

        // Something new beside what is there does not trouble an older client.
        repository.edit(
            "bool simulated = 4;",
            "bool simulated = 4;\n  bool extra = 100;",
        );
        assert_eq!(check_compatible(repository.root()), Ok(()));

        let edits = [
            ("bool simulated = 4;", "string simulated = 4;"),
            (
                "  rpc GetInfo(GetInfoRequest) returns (GetInfoResponse);\n",
                "",
            ),
            // The reasons that clients decide by.
            ("REASON_SECRET_LOST = 7;", "REASON_SECRET_GONE = 7;"),
            ("REASON_SECRET_LOST = 7;", "REASON_SECRET_LOST = 70;"),
        ];
        for (from, to) in edits {
            let repository = Repository::new();
            repository.put_definitions_on_main();
            repository.edit(from, to);
            let message = check_compatible(repository.root()).unwrap_err();
            assert!(
                message.contains("incompatible with origin/main"),
                "{message}"
            );
        }
    }

    #[test]
    fn dmn_33_definitions_that_moved_are_compared_with_where_they_were() {
        let moved = |repository: &Repository| {
            let app = repository.root().join("app");
            fs::create_dir(&app).unwrap();
            fs::rename(repository.root().join("proto"), app.join("proto")).unwrap();
            app
        };

        let repository = Repository::new();
        repository.put_definitions_on_main();
        let app = moved(&repository);
        assert_eq!(check_compatible(&app), Ok(()));
        // And once they are there on `main` too.
        git(repository.root(), &["add", "--all"]).unwrap();
        repository.commit_as_main("--allow-empty");
        assert_eq!(check_compatible(&app), Ok(()));

        let repository = Repository::new();
        repository.put_definitions_on_main();
        repository.edit("bool simulated = 4;", "string simulated = 4;");
        let app = moved(&repository);
        let message = check_compatible(&app).unwrap_err();
        assert!(
            message.contains("incompatible with origin/main"),
            "{message}"
        );
    }

    #[test]
    fn definitions_are_compatible_with_a_main_that_has_none() {
        assert_eq!(check_compatible(Repository::new().root()), Ok(()));
    }

    #[test]
    fn a_clone_without_main_is_told_to_fetch_it() {
        let repository = Repository::new();
        let root = repository.root();
        git(root, &["update-ref", "-d", "refs/remotes/origin/main"]).unwrap();
        let message = check_compatible(root).unwrap_err();
        assert!(message.contains("git fetch origin main"), "{message}");
    }

    /// Every package is `fartlek.<capability>.v<n>` and holds one service, named after
    /// the capability.
    #[test]
    fn dmn_30_each_capability_has_one_service() {
        let proto_dir = workspace_root().join("proto");
        let (mut config, include) = protoc().unwrap();
        let definitions = definitions_in(&proto_dir).unwrap();
        let set = config
            .load_fds(&definitions, &[proto_dir, include])
            .unwrap();

        let mut services: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for file in set.file {
            let package = file.package().to_owned();
            if package.starts_with("google.") {
                continue;
            }
            let names = file.service.iter().map(|service| service.name().to_owned());
            services.entry(package).or_default().extend(names);
        }
        assert!(!services.is_empty());
        for (package, names) in services {
            let parts: Vec<&str> = package.split('.').collect();
            let ["fartlek", capability, _version] = parts.as_slice() else {
                panic!("{package} is not fartlek.<capability>.<version>");
            };
            let expected = format!("{capability}service");
            assert_eq!(names.len(), 1, "{package} has {names:?}");
            assert_eq!(names[0].to_lowercase(), expected);
        }
    }
}
