//! `cargo xtask release`: what a release is called, what is in it, and what Homebrew reads.
//!
//! Signing and publishing are in `.github/workflows`, because only GitHub has the credentials.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use semver::Version;

/// The one place it is written is `app/Cargo.toml`, which this crate inherits it from.
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The only system there are releases for (REL-20).
const TARGET: &str = "aarch64-apple-darwin";

const RELEASES: &str = "https://github.com/punkstar/fartlek/releases/download";

/// Prints the version, if it is one that can be released.
pub fn version() -> Result<(), String> {
    check_version(VERSION)?;
    println!("{VERSION}");
    Ok(())
}

/// Puts `program` into the archive of this version in `directory`, and prints where that is.
pub fn archive(root: &Path, program: &Path, directory: &Path) -> Result<(), String> {
    check_version(VERSION)?;
    println!("{}", pack(root, program, directory)?.display());
    Ok(())
}

/// Prints the formula for an archive with this checksum. `url` is for one that is not published.
pub fn formula(sha256: &str, url: Option<&str>) -> Result<(), String> {
    check_version(VERSION)?;
    let published = format!("{RELEASES}/v{VERSION}/{}.tar.gz", archive_name());
    print!("{}", write_formula(sha256, url.unwrap_or(&published))?);
    Ok(())
}

/// Prints whether Homebrew offers this version, when the releases with these tags are published.
pub fn offered(published: &[&str]) -> Result<(), String> {
    println!("{}", newest(published).as_deref() == Some(VERSION));
    Ok(())
}

/// The newest version that is not a pre-release, or if there is none, the newest one (REL-24).
fn newest(published: &[&str]) -> Option<String> {
    let versions = || {
        let numbers = published.iter().filter_map(|tag| tag.strip_prefix('v'));
        numbers.filter_map(|number| Version::parse(number).ok())
    };
    let released = versions().filter(|version| version.pre.is_empty()).max();
    released
        .or_else(|| versions().max())
        .map(|version| version.to_string())
}

/// `1.2.3`, or that with `-alpha.N`, `-beta.N` or `-rc.N`, counted from 1 (REL-17).
fn check_version(version: &str) -> Result<(), String> {
    let released = Version::parse(version).is_ok_and(|version| {
        let counted = match version.pre.as_str().split_once('.') {
            None => version.pre.is_empty(),
            Some((stage, number)) => {
                ["alpha", "beta", "rc"].contains(&stage)
                    && number.parse::<u32>().is_ok_and(|number| number > 0)
            }
        };
        counted && version.build.is_empty()
    });
    if released {
        return Ok(());
    }
    Err(format!(
        "The version {version} cannot be released, because Homebrew and Cargo would not agree on \
         where it comes in the order. Write one like 1.0.0-alpha.1, 1.0.0-beta.1, 1.0.0-rc.1 or \
         1.0.0 in app/Cargo.toml."
    ))
}

fn archive_name() -> String {
    format!("fartlek-{VERSION}-{TARGET}")
}

fn pack(root: &Path, program: &Path, directory: &Path) -> Result<PathBuf, String> {
    let name = archive_name();
    let gathered = tempfile::tempdir()
        .map_err(|error| format!("Could not make a temporary directory: {error}."))?;
    let inside = gathered.path().join(&name);
    fs::create_dir(&inside)
        .map_err(|error| format!("Could not make {}: {error}.", inside.display()))?;
    let files = [
        (program.to_owned(), "fartlek"),
        (root.join("LICENSE"), "LICENSE"),
        (root.join("README.md"), "README.md"),
    ];
    for (from, to) in files {
        fs::copy(&from, inside.join(to))
            .map_err(|error| format!("Could not copy {}: {error}.", from.display()))?;
    }

    let archive = directory.join(format!("{name}.tar.gz"));
    let status = Command::new("tar")
        // Without this a Mac's tar adds files of its own to the archive.
        .env("COPYFILE_DISABLE", "1")
        .arg("-czf")
        .arg(&archive)
        .arg("-C")
        .arg(gathered.path())
        .arg(&name)
        .status()
        .map_err(|error| format!("Could not run tar: {error}."))?;
    if !status.success() {
        return Err(format!("tar could not make {}.", archive.display()));
    }
    Ok(archive)
}

fn write_formula(sha256: &str, url: &str) -> Result<String, String> {
    let is_checksum = sha256.len() == 64
        && sha256
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
    if !is_checksum {
        return Err(format!(
            "{sha256:?} is not a SHA-256 checksum. Give the 64 characters that `shasum -a 256` \
             prints for the archive."
        ));
    }
    // It ends up between quotes in a program that Homebrew runs.
    let is_plain = url
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || b":/.-_".contains(&byte));
    if !is_plain {
        return Err(format!(
            "{url:?} cannot be an address in a formula. Use one with only letters, digits and `:/.-_`."
        ));
    }
    Ok(FORMULA
        .replace("[URL]", url)
        .replace("[VERSION]", VERSION)
        .replace("[SHA256]", sha256))
}

const FORMULA: &str = r##"# Written by Fartlek's release. A change made here is lost with the next one.
class Fartlek < Formula
  desc "Terminal-based manager for self-hosted GitHub Actions runners"
  homepage "https://github.com/punkstar/fartlek"
  url "[URL]"
  version "[VERSION]"
  sha256 "[SHA256]"
  license "MIT"

  depends_on arch: :arm64
  depends_on :macos

  def install
    bin.install "fartlek"
    generate_completions_from_executable(bin/"fartlek", "completions")
  end

  def caveats
    <<~EOS
      Fartlek's daemon runs a copy of the program that only root can change.
      Run this now, and again after every upgrade:
        sudo fartlek daemon install

      Before you uninstall Fartlek, remove its runners and then the daemon:
        fartlek rm --all
        sudo fartlek daemon uninstall
    EOS
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/fartlek --version")
  end
end
"##;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository_root;

    const SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

    #[test]
    fn rel_17_the_version_in_the_repository_can_be_released() {
        assert_eq!(check_version(VERSION), Ok(()));
    }

    #[test]
    fn rel_17_only_versions_that_sort_the_same_everywhere_are_released() {
        for good in [
            "1.0.0-alpha.1",
            "1.0.0-alpha.10",
            "1.0.0-beta.2",
            "1.2.3-rc.1",
            "1.0.0",
        ] {
            assert_eq!(check_version(good), Ok(()), "{good}");
        }
        let bad = [
            "1.0.0-alpha",
            "1.0.0-alpha1",
            "1.0.0-alpha.0",
            "1.0.0-alpha.01",
            "1.0.0-alpha.x",
            "1.0.0-alpha.1.2",
            "1.0.0-dev.1",
            "1.0.0+5",
            "1.0",
            "v1.0.0",
            "",
        ];
        for bad in bad {
            let message = check_version(bad).unwrap_err();
            assert!(message.contains("1.0.0-alpha.1"), "{bad}");
        }
    }

    #[test]
    fn rel_17_the_tenth_alpha_comes_after_the_ninth_and_before_the_release() {
        let order = [
            "1.0.0-alpha.9",
            "1.0.0-alpha.10",
            "1.0.0-beta.1",
            "1.0.0-rc.1",
            "1.0.0",
        ];
        assert!(
            order
                .map(|version| Version::parse(version).unwrap())
                .is_sorted()
        );
    }

    #[test]
    fn rel_20_the_archive_holds_the_program_the_licence_and_the_readme() {
        let directory = tempfile::tempdir().unwrap();
        let program = directory.path().join("built");
        fs::write(&program, "the program").unwrap();

        let archive = pack(repository_root(), &program, directory.path()).unwrap();

        let name = format!("fartlek-{VERSION}-aarch64-apple-darwin");
        assert_eq!(archive, directory.path().join(format!("{name}.tar.gz")));
        let unpacked = tempfile::tempdir().unwrap();
        let status = Command::new("tar")
            .arg("-xzf")
            .arg(&archive)
            .arg("-C")
            .arg(unpacked.path())
            .status()
            .unwrap();
        assert!(status.success());
        let inside = unpacked.path().join(name);
        let mut files: Vec<_> = fs::read_dir(&inside)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        files.sort();
        assert_eq!(files, ["LICENSE", "README.md", "fartlek"]);
        assert_eq!(fs::read(inside.join("fartlek")).unwrap(), b"the program");
    }

    #[test]
    fn rel_25_the_formula_installs_this_archive_and_says_what_to_run_next() {
        let url = format!("{RELEASES}/v{VERSION}/{}.tar.gz", archive_name());
        let formula = write_formula(SHA256, &url).unwrap();
        for line in [
            format!("  url \"{url}\"\n"),
            format!("  version \"{VERSION}\"\n"),
            format!("  sha256 \"{SHA256}\"\n"),
            "        sudo fartlek daemon install\n".to_owned(),
            "        sudo fartlek daemon uninstall\n".to_owned(),
        ] {
            assert!(formula.contains(&line), "{line}");
        }
        assert!(!formula.contains("[URL]") && !formula.contains("[VERSION]"));
    }

    #[test]
    fn rel_25_nothing_but_a_checksum_and_an_address_gets_into_the_formula() {
        for bad in [
            "",
            "abc",
            &SHA256.to_uppercase(),
            &SHA256.replace('e', "\""),
        ] {
            assert!(write_formula(bad, "file:///tmp/a.tar.gz").is_err(), "{bad}");
        }
        for bad in ["https://example.com/\"", "https://example.com/#{x}", "a b"] {
            assert!(write_formula(SHA256, bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn rel_24_homebrew_has_alphas_until_there_is_a_release() {
        let newest = |published: &[&str]| newest(published).unwrap_or_default();
        assert_eq!(newest(&[]), "");
        assert_eq!(
            newest(&["v1.0.0-alpha.9", "v1.0.0-alpha.10", "v1.0.0-alpha.2"]),
            "1.0.0-alpha.10"
        );
        assert_eq!(
            newest(&["v1.0.0-alpha.10", "v1.0.0-beta.1"]),
            "1.0.0-beta.1"
        );
        assert_eq!(
            newest(&["v1.0.0", "v1.0.0-rc.1", "v1.1.0-alpha.1"]),
            "1.0.0"
        );
        assert_eq!(newest(&["v1.0.1", "v1.1.0", "another tag"]), "1.1.0");
    }

    fn workflows() -> Vec<(String, String)> {
        let directory = repository_root().join(".github/workflows");
        let files = fs::read_dir(directory).unwrap().map(|entry| {
            let entry = entry.unwrap();
            let name = entry.file_name().into_string().unwrap();
            (name, fs::read_to_string(entry.path()).unwrap())
        });
        files.collect()
    }

    /// Anybody can open a pull request (D-016).
    #[test]
    fn rel_22_only_the_release_has_credentials_and_no_pull_request_starts_it() {
        let mut with_credentials = Vec::new();
        for (name, text) in workflows() {
            for never in ["pull_request_target", "workflow_run", "self-hosted"] {
                assert!(!text.contains(never), "{name} has {never}");
            }
            if text.contains("secrets.") || text.contains("environment:") {
                assert!(!text.contains("pull_request:"), "{name}");
                with_credentials.push(name);
            }
        }
        // The second signs the image of Linux machines, with a key of its own (LNX-41).
        with_credentials.sort();
        assert_eq!(with_credentials, ["linux-image-publish.yml", "release.yml"]);
    }

    /// A tag can be moved to other code. A commit cannot.
    /// A job that needs another is skipped when that one fails.
    #[test]
    fn rel_27_no_draft_is_made_without_every_test_on_a_mac() {
        let workflows = workflows();
        let text = |wanted: &str| {
            let mut found = workflows.iter().filter(|(name, _)| name == wanted);
            &*found.next().expect("the workflow").1
        };
        let job = |name: &str| {
            let (_, rest) = text("release.yml")
                .split_once(&format!("\n  {name}:\n"))
                .expect(name);
            rest.split("\n\n  ").next().expect("the job")
        };
        assert!(job("test").contains("uses: ./.github/workflows/macos.yml"));
        assert!(job("draft").contains("needs: [test, try]"));
        // A condition of its own could let it run although a test failed.
        assert!(!job("draft").contains("\n    if:"));
        let tests = text("macos.yml");
        assert!(tests.contains("\n  workflow_call:\n"));
        assert!(tests.contains("FARTLEK_TEST_DESTRUCTIVE=1"));
    }

    #[test]
    fn rel_22_what_has_credentials_names_every_action_by_commit() {
        let trusted = [
            "release.yml",
            "macos.yml",
            "linux-image-publish.yml",
            "linux-image.yml",
        ];
        let workflows = workflows().into_iter();
        let text: String = workflows
            .filter(|(name, _)| trusted.contains(&&**name))
            .map(|(_, text)| text)
            .collect();
        let mut found = 0;
        for line in text.lines().filter_map(|line| line.split_once("uses: ")) {
            // One of this repository's is of the same commit.
            if line.1.starts_with("./") {
                continue;
            }
            let commit = line.1.split_once('@').unwrap().1.split(' ').next().unwrap();
            assert!(
                commit.len() == 40 && commit.bytes().all(|byte| byte.is_ascii_hexdigit()),
                "{line:?}"
            );
            found += 1;
        }
        assert!(found > 5);
    }

    const CREDENTIALS: [&str; 5] = [
        "APPLE_CERTIFICATE_P12",
        "APPLE_CERTIFICATE_PASSWORD",
        "APPLE_API_KEY_P8",
        "APPLE_API_KEY_ID",
        "APPLE_API_ISSUER_ID",
    ];

    /// Runs the script that signs, with pretend versions of Apple's programs that write down how
    /// they were called. Returns whether it succeeded, what it printed, and the calls.
    #[cfg(unix)]
    fn sign(credentials: &[&str], identity: &str, status: &str) -> (bool, String, String) {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        let path = |name: &str| directory.path().join(name);
        fs::write(path("program"), "a program").unwrap();
        fs::write(path("calls"), "").unwrap();
        fs::create_dir(path("bin")).unwrap();
        fs::create_dir(path("tmp")).unwrap();
        // A certificate that macOS does not accept is listed only when `-v` is not asked for.
        let (kind, refused) = identity.split_once(" (").map_or_else(
            || (identity, String::new()),
            |(kind, reason)| (kind, format!(" ({reason}")),
        );
        let answer = format!(r#"{{"id":"1","status":"{status}"}}"#);
        for (name, answers) in [
            (
                "security",
                format!(
                    "[ \"$1\" != find-identity ] || [ -n \"{refused}\" -a \"$2\" = -v ] || echo '  1) ABC \"{kind}: N (T)\"{refused}'"
                ),
            ),
            ("codesign", String::new()),
            ("ditto", String::new()),
            ("uuidgen", "echo pretend".to_owned()),
            ("xcrun", format!("[ \"$2\" != submit ] || echo '{answer}'")),
        ] {
            let program = path("bin").join(name);
            let text = format!("#!/bin/bash\necho \"{name} $*\" >> \"$CALLS\"\n{answers}\n");
            fs::write(&program, text).unwrap();
            fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        }

        let mut command = Command::new("/bin/bash");
        command
            .arg(repository_root().join(".github/release/sign.sh"))
            .arg(path("program"))
            .env(
                "PATH",
                format!("{}:{}", path("bin").display(), env::var("PATH").unwrap()),
            )
            .env("TMPDIR", path("tmp"))
            .env("CALLS", path("calls"));
        for name in CREDENTIALS {
            command.env_remove(name);
        }
        for name in credentials {
            command.env(name, "c2VjcmV0");
        }
        let output = command.output().unwrap();
        let left = fs::read_dir(path("tmp")).unwrap().count();
        assert_eq!(left, 0, "the certificate or the key is still there");
        let printed = [output.stdout, output.stderr].concat();
        (
            output.status.success(),
            String::from_utf8(printed).unwrap(),
            fs::read_to_string(path("calls")).unwrap(),
        )
    }

    #[cfg(unix)]
    #[test]
    fn rel_11_rel_21_it_is_signed_under_its_own_name_and_notarised() {
        let (succeeded, printed, calls) =
            sign(&CREDENTIALS, "Developer ID Application", "Accepted");
        assert!(succeeded, "{printed}");
        let signed = calls
            .lines()
            .find(|call| call.starts_with("codesign --force"))
            .unwrap();
        assert!(signed.contains("--sign ABC "), "{signed}");
        assert!(
            signed.contains("--identifier tech.nickjones.fartlek --options runtime --timestamp")
        );
        let (_, entitlements) = signed.split_once("--entitlements ").unwrap();
        let entitlements = entitlements.split(' ').next().unwrap();
        let entitlements = fs::read_to_string(entitlements).unwrap();
        assert!(
            entitlements.contains("com.apple.security.virtualization"),
            "{entitlements}"
        );
        assert!(calls.contains("xcrun notarytool submit"), "{calls}");
        assert!(
            calls.trim_end().contains("security delete-keychain"),
            "{calls}"
        );
        assert!(!printed.contains("c2VjcmV0"), "{printed}");
    }

    #[cfg(unix)]
    #[test]
    fn rel_19_nothing_is_signed_without_every_credential() {
        for missing in CREDENTIALS {
            let there: Vec<_> = CREDENTIALS
                .into_iter()
                .filter(|name| *name != missing)
                .collect();
            let (succeeded, printed, calls) = sign(&there, "Developer ID Application", "Accepted");
            assert!(!succeeded);
            assert!(
                printed.contains(&format!("called: {missing}. Add it")),
                "{printed}"
            );
            assert_eq!(calls, "");
        }
    }

    #[cfg(unix)]
    #[test]
    fn rel_19_it_fails_when_apple_refuses_or_the_certificate_is_another_kind() {
        let (succeeded, printed, _) = sign(&CREDENTIALS, "Developer ID Application", "Invalid");
        assert!(!succeeded);
        assert!(printed.contains("Apple refused to notarise"), "{printed}");

        for (identity, says) in [
            (
                "Apple Development",
                "With a private key: Apple Development\n",
            ),
            (
                "Developer ID Application (CSSMERR_TP_NOT_TRUSTED)",
                "With a private key: Developer ID Application (CSSMERR_TP_NOT_TRUSTED)\n",
            ),
        ] {
            let (succeeded, printed, calls) = sign(&CREDENTIALS, identity, "Accepted");
            assert!(!succeeded);
            assert!(printed.contains(says), "{printed}");
            assert!(printed.contains("Developer ID Application"), "{printed}");
            assert!(!calls.contains("codesign --force"), "{calls}");
        }
    }
}
