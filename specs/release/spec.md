# Release

**Status:** outline · **Capability:** `release` · **Mostly after the MVP**

How Fartlek is built, signed, installed and upgraded. Most of this waits until the MVP
runs. Two parts cannot wait and are listed first.

## Needed before the MVP is done

- **REL-1** Every pull request builds `fartlek` for macOS on Apple silicon and for Linux
  on x86-64 and arm64, and the build's artefacts can be downloaded.
- **REL-2** A person can install a build on a Mac with one documented command and no
  toolchain, so the MVP can be used on the Mac mini.
- **REL-3** If spike S-2 finds that privacy permissions attach to an executable's
  signature, builds meant for use are signed with a Developer ID, so a permission granted
  once survives the next build. Signing needs a certificate only Nick can provide.

## Wanted after the MVP

- **REL-10** Releases are cut from a tag and published to GitHub Releases with
  checksums.
- **REL-11** macOS builds are signed with a Developer ID and notarised.
- **REL-12** Fartlek installs with Homebrew from a tap, and with a script for people who
  do not use Homebrew.
- **REL-13** Upgrading replaces the executable and restarts the daemon. Runners keep
  running through it (DMN-6). The path the daemon's service points at stays the same
  across upgrades, however Fartlek was installed.
- **REL-14** A new version reads an older version's store and migrates it (DMN-71).
  Downgrading is not supported, and the daemon refuses rather than guesses.
- **REL-15** Removing Fartlek completely leaves nothing behind: no service, no account,
  no file, no registration. One command does it, shows what it will remove first, and
  `fartlek doctor` from a fresh install confirms it.
- **REL-16** Commits follow Conventional Commits, and the changelog is generated from
  them.

## To be checked

- Whether the installed executable should live inside an application bundle on macOS.
  Spike S-2 decides: some privacy permissions can only be granted to a bundle.
