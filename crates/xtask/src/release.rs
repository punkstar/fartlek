//! `cargo xtask release`: what a release is called, what is in it, and what Homebrew reads.
//!
//! Signing and publishing are in `.github/workflows`, because only GitHub has the credentials.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use semver::Version;

/// The one place it is written is the workspace's `Cargo.toml`, which this crate inherits it from.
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
         1.0.0 in Cargo.toml."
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
    generate_completions_from_executable(bin/"fartlek", "completions", shells: [:bash, :zsh, :fish])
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
    use crate::workspace_root;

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

        let archive = pack(workspace_root(), &program, directory.path()).unwrap();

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
}
