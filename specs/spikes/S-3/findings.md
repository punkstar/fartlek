# Findings of spike S-3

Two runs on the Mac mini on 31 December 2026 (macOS 27.2.1), and one on GitHub's own Mac the day before.
*Observed* means that a run showed it, *documented* that somebody else says so, and *unknown* that neither did.

**A UI test of a Mac app passes in a service that root puts into the desktop session of a user who is
signed in, also while that user is not on screen.** For that the Mac must not ask for a password before UI
tests. So the outline's design holds.

## Answers

**1. Can root put a service into a signed-in user's graphical domain?** *Observed.* `launchctl bootstrap
gui/<uid>` with a property list that belongs to root, outside the user's home. The job ran as the user in a
session of the kind `Aqua`, and the app it started showed its window and was clicked.

**2. Is the domain there when the user is not on screen?** *Observed for a Mac at the login window.* On the mini
`runner` was signed in, and the login window was on screen: the console belonged to root before and after the
test. The test passed in 2.5 seconds. Not seen: somebody else at work on the screen meanwhile, a session that
has been in the background for hours, and one through screen sharing. *Documented:* Apple does not support UI
tests of Mac apps on a locked screen.

**3. What does the daemon see when the user signs in and out?** *Observed in part.* `launchctl print gui/<uid>`
answers while the user is signed in. Watching it change was left for when that part is built.

**4. Do UI tests pass?** *Observed.* For a Mac app on the mini and on GitHub's Mac. In the iOS simulator on
GitHub's Mac; on the mini that passed in [C-1](../../evidence/C-1.md), with no desktop at all.

**5 and 6. Automatic login.** *Documented:* FileVault rules it out, and it is on. After a restart of the mini
somebody has to sign in as `runner` before a UI test can run.

**7. Two UI tests in one session.** *Observed on GitHub's Mac.* Both passed. One time shows little: there is
one mouse and one window in front.

**8. Can a job reach another user's desktop?** *Observed in part.* On the mini it could see windows of `runner`
and of the window server only. Whether anybody else was signed in was not written down.

## What went wrong first

The first run on the mini built the app, and then the test did not start: "Failed to initialize for UI
testing … Can't authenticate off console … User interaction required."

Before a UI test, macOS wants an administrator to allow "Automation Mode". It could not ask on a desktop that
is not on screen. After `sudo automationmodetool enable-automationmode-without-authentication`, which asked
for a password once, the same run passed four minutes later. Nothing else had been changed. The setting holds
for the whole Mac. GitHub's Mac has it already.

## What this means for the design

- A runner with a desktop is a service in `gui/<uid>`, with its property list where only root can write.
- "Signed in" is enough. The user need not be on screen, so the mini's screen stays free.
- `doctor` has to look for the setting, and the documentation has to name it.
- launchd gives such a service `SSH_AUTH_SOCK` from the session. A runner's environment must not have it
  (RUN-33).
- Nothing changes in the account model. It has to be an existing account, as the outline says.

## Left open

These are looked at with the first real runner that has a desktop: somebody else at the screen, a session
that was in the background overnight, and signing out during a job. The steps `locked`, `shared`, `two` and
`watch` were not run on the mini.
