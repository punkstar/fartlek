# S-1 findings

Run on 30 December 2026 on the Mac mini: macOS 27.2.1 (26B131), Apple silicon, Xcode 27.2,
Homebrew in `/opt/homebrew`, FileVault on. The steps were `look`, `setup`, `dying`, `jobs`,
`after-restart` and `cleanup`, as in [README.md](README.md).

**The Mac was not restarted.** `after-restart` reports a boot on 30 November. Nothing below
says anything about a restart, and `after-restart` recorded only what `jobs` had already.

**Three mistakes in the scripts** left questions open: a user id outside the range that
`sysadminctl` takes, a package without a scheme to test, and a simulated iPhone too old for the
installed iOS. A fourth, a Homebrew tool that never ended, used up the time limit of `jobs`. The
scripts are corrected, and `after-restart` now refuses to run when there was no restart. The
corrections have not been run on a Mac.

"Observed" means that the output shows it. The raw output lists the Mac's users and is not in
the repository.

## Accounts

**1. Creating and deleting a hidden user.** *Observed for `dscl`; unknown for `sysadminctl`.*
These calls all ended with 0 and made a user that services ran as:

```
dscl . -create /Groups/<group>
dscl . -create /Groups/<group> PrimaryGroupID <gid>
dscl . -create /Groups/<group> Password '*'
dscl . -create /Users/<user>
dscl . -create /Users/<user> UniqueID <uid>
dscl . -create /Users/<user> PrimaryGroupID <gid>
dscl . -create /Users/<user> RealName <text>
dscl . -create /Users/<user> NFSHomeDirectory <home>
dscl . -create /Users/<user> UserShell /bin/zsh
dscl . -create /Users/<user> Password '*'
dscl . -create /Users/<user> IsHidden 1
```

The ids were the highest free ones from 400 to 499 (498 and 499). macOS's own users on this Mac
go up to 441. `dscl . -delete` removed the user and the group, and no record was left.

`sysadminctl -addUser … -roleAccount` refused id 394: `Role account requires specified UID in
450-499 range.` It printed that **and ended with 0**, so its exit code cannot be relied on.

The user was a member of its own group and also of `everyone`, `localaccounts`, `_lpoperator` and
the two file-sharing groups `com.apple.sharepoint.group.1` and `.2`. Nobody put it there. ACC-22
says "in no group beyond its own primary group", which cannot hold on macOS as written.

macOS makes the user a temporary directory under `/var/folders`. Nothing removed it with the user.

**2. A home outside `/Users`.** *Observed.* The home was under `/private/var`, mode 700, and the
services could write there.

**3. Does the system object over time?** *Unknown.* Not seen at the login window, because there was
no restart, and an hour says nothing about time.

## Services

**4. Which domain?** *Observed, apart from what starts at boot.*

| Domain | What `launchctl bootstrap` did |
|---|---|
| `system`, with `UserName` | Worked. The process ran as the user |
| `user/<uid>` | `Bootstrap failed: 5: Input/output error` |
| `gui/<uid>` | `Bootstrap failed: 125: Domain does not support specified action` |

Which services start at boot was not seen here. In [C-1](../../evidence/C-1.md) a runner's service in the
`system` domain did.

**5. What the process gets.** *Observed, the same under each arrangement unless said.*
- The user's id, group and groups. Session type `System`, directory `/`, umask `0022`.
- `HOME`, `USER`, `LOGNAME`, `SHELL` and a `TMPDIR` of its own, though nobody set them.
- `PATH=/usr/bin:/bin:/usr/sbin:/sbin`, so nothing from Homebrew.
- `OSLogRateLimit`, `XPC_FLAGS` and `XPC_SERVICE_NAME`, which launchd adds.
- At most 256 open files.
- A `user/<uid>` domain exists, with 38 services in it.
- No login keychain. The only keychain in its list is the system's.

**6. Which keys matter?** *Observed in part.* `ProcessType` `Interactive` changed the spawn type
from `daemon` to `interactive`. `SessionCreate` gave the service a session of its own, in which there
is no default keychain. Without it the default is the system's keychain, which a job cannot write
to. Every check under 9 to 12 that gave an answer gave the same one with and without the two.

**7. Does a service that was loaded by hand survive a restart?** *Unknown here.* In
[C-1](../../evidence/C-1.md) a runner that Fartlek had set up was running again after one, and its user was not signed in.

**8. Dying and stopping.** *Observed.*
- A service with `KeepAlive` that ends at once was started 9 times in 90 seconds, every 10
  seconds. launchd did not wait longer each time and did not give up. `runs` in `launchctl print`
  counts the starts.
- On `bootout` the main process got SIGTERM and its child got nothing. With `ExitTimeOut` 30 the
  main process, which ignored the signal, was gone 29 seconds later. Its child got SIGTERM at that
  moment.
- **The child ignored it and was still running at least 15 seconds later**, when the service was
  gone. It was in the same process group. launchd does not make sure that a runner's children end.
- Without `ExitTimeOut` launchd shows a limit of 5 seconds, not the 30 of RUN-53.
- `bootout` returned long before the process was gone. Its return does not mean that the service
  has ended.

## What jobs need

All as the hidden user, once as a plain service and once with `ProcessType` and `SessionCreate`.

**9. `xcodebuild`.** *Unknown here whether it builds.* It does for an existing user, see below. `xcodebuild -version` and `xcrun --find clang` work,
and it read the package. The test never started: the package had no scheme `Spike`.

**10. The simulator.** *Unknown.* `simctl` lists the runtimes. The script asked for an iPhone 6s Plus,
which iOS 27.2 does not support.

**9 and 10, later the same day.** *Observed in checkpoint [C-1](../../evidence/C-1.md).* A real job, in a
runner that Fartlek had started as a service in the system domain, built an app with `xcodebuild`,
booted a simulator and passed a UI test in it. It ran as an ordinary user that the Mac already had, and
whether that user was signed in at the time was not written down.

**9 and 10, for a hidden user.** *Observed on GitHub's Mac on 31 December 2026* (macOS 26.7.3, #178). A user
that Fartlek had created ran `xcodebuild` in a runner's service in the system domain. It built the app,
booted a simulator and passed the UI test in it. Not seen on the mini.

**11. A keychain and signing.** *Observed.* Creating a keychain, unlocking it, importing an identity,
letting `codesign` use it, signing with it and deleting it all ended with 0. The certificate was
self-signed. One from Apple was not tried.

**12. Homebrew.** *Observed in part.* `brew --version` and `brew list` work for a user who does not own
the prefix. Running an installed tool is *unknown*: the script ran whichever came first in the
directory with `--version`, and that did not end within the 10 minutes `jobs` allows.

## Answers

- **The arrangement:** a service in the system domain that names its user with `UserName`.
  Bootstrapped with a property list owned by root. It has to set `ExitTimeOut` to 30, set the whole
  environment itself, and not count on launchd to give up on a runner that keeps dying or to end a
  runner's children. `SessionCreate` keeps a job away from the system's keychain as its default.
- **The method for accounts:** the `dscl` calls above, with ids from 450 to 499, the range that
  macOS itself asks for.
- **What a headless runner cannot do:** it has no login keychain. Whatever else is not known yet.
- **FileVault:** while it is on, a Mac does not start macOS after losing power until somebody
  unlocks it. No runner can start before that. This is how FileVault works and was not observed here.

## Still open, and where it is found out

| Open | Where |
|---|---|
| The login window and hidden users (3) | F-030b, or a second run |
| A Homebrew tool (12) | C-1, from the output of its first job |
| `sysadminctl -roleAccount` (1) | Not needed: `dscl` works |
