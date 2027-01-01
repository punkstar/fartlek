# Release

**Status:** accepted; "Later" is an outline · **Capability:** `release`

How Fartlek is built, signed, installed and upgraded. The first releases are alphas for
Macs with Apple silicon (D-016).

## Versions

- **REL-17** Fartlek's version follows [Semantic Versioning](https://semver.org). It is
  written in one place, `app/Cargo.toml`. The first release is `1.0.0-alpha.1`, the next
  `1.0.0-alpha.2`, and so on. The number is always written after a dot, so that
  `alpha.10` comes after `alpha.9`. `beta.N` and `rc.N` may follow, in the same form, and
  then `1.0.0`. No other form of version can be released.
- **REL-18** An alpha promises nothing about commands, output or `fartlek.toml`: the next one
  may change them, and its notes say so. It does promise REL-14: what an earlier alpha set
  up goes on working after an upgrade.
- **REL-16** Commits follow Conventional Commits. A release's notes list the pull requests
  that went into it.

## Making a release

- **REL-10** A release begins when a pull request that changes the version is merged. Out of
  that comes a draft on GitHub Releases with the archive and its SHA-256 checksum. Only Nick
  publishes it. Publishing makes the tag, `v` and the version, and puts the release into
  Homebrew. A version that was published is never published again with other contents.
- **REL-20** A release holds one archive, `fartlek-<version>-aarch64-apple-darwin.tar.gz`,
  with the program, the licence and the README in it. There is none for Linux until Fartlek
  runs there (M8), and none for Macs with Intel processors.
- **REL-11** The program is signed with Nick's Developer ID, with the hardened runtime and a
  secure timestamp, and Apple has notarised it.
- **REL-21** The signature names the program `tech.nickjones.fartlek`, in every version. macOS
  knows a program by that name and its team, so what a person has allowed Fartlek to do
  survives an upgrade (REL-3).
- **REL-19** Nothing that is unsigned or not notarised reaches a draft. When a credential is
  missing, or Apple refuses, the release ends there and says what is wrong and what to do.
- **REL-27** No draft is made unless every test has passed on GitHub's Mac, those that change the
  machine included, for the very commit that is released. They run already for the pull request
  that changes the version.
- **REL-22** The certificate and the other credentials are kept in a GitHub environment that
  only `main` and release tags can use. No workflow that runs for a pull request can reach
  them. They are never written to a log, and the keychain that held the certificate is
  deleted when the run ends.
- **REL-23** A pull request that changes how releases are made goes through all of it that
  needs no credential: it builds the archive with a signature that needs no certificate,
  installs it with Homebrew on GitHub's Mac, and runs it. It publishes nothing.

## Installing

- **REL-2** A person can install a build on a Mac with one documented command and no
  toolchain.
- **REL-12** That command is `brew install punkstar/tap/fartlek`. The tap is the repository
  `punkstar/homebrew-tap`, and publishing a release writes the formula there.
- **REL-24** Until `1.0.0` is out, the tap has the newest release, alphas included. After
  that it has the newest one that is not a pre-release.
- **REL-25** The formula installs the program exactly as it was signed, and completion for
  bash, zsh and fish with it (CLI-31). It does not start the daemon, because that needs an
  administrator (D-014). It says what to run next: `sudo fartlek daemon install`, also
  after an upgrade, and `sudo fartlek daemon uninstall` before removing it.

## Needed early

- **REL-1** Every pull request builds `fartlek` for macOS on Apple silicon and for Linux
  on x86-64 and arm64, and the build's artefacts can be downloaded.
- **REL-3** macOS knows a program without a certificate by its hash alone, so a privacy
  permission is probably lost with each build (spike S-2). Builds meant for use are signed with a Developer ID, so a permission granted
  once survives the next build. Signing needs a certificate only Nick can provide.

## Later

- **REL-26** Fartlek installs with a script, for people who do not use Homebrew.
- **REL-13** Upgrading replaces the executable and restarts the daemon. Runners keep
  running through it (DMN-6). The path the daemon's service points at stays the same
  across upgrades, however Fartlek was installed.
- **REL-14** A new version reads an older version's store and migrates it (DMN-71).
  Downgrading is not supported, and the daemon refuses rather than guesses.
- **REL-15** Removing Fartlek completely leaves nothing behind: no service, no account,
  no file, no registration. One command does it, shows what it will remove first, and
  `fartlek doctor` from a fresh install confirms it.

## Out of scope

- Homebrew's own collection. It takes established projects only, and no pre-releases.
- Updating by itself, or looking for a newer version.

## To be checked

- That the daemon's copy of a signed program (DMN-13) keeps its signature, and that Full Disk
  Access survives an upgrade (REL-21). Checkpoint C-3.
- That the keychain does not ask again after an upgrade (REL-21). The Mac mini has no token in its
  keychain, so its upgrades could not show it ([evidence](../evidence/C-6.md)). It takes an upgrade
  on a Mac where somebody has used `fartlek auth login`.
