# Findings of spike S-3

**Not finished.** One run on the Mac mini so far, and one on GitHub's own Mac. *Observed* means that a run
showed it.

## On the mini, 31 December 2026, macOS 27.2.1

**A user who is signed in, but not on screen (question 2, `switched`).** *Observed in part.* The Mac was at the
login window, and `runner` was signed in behind it.

- The user's graphical domain was there, and root could put a service into it. The job saw a session of the
  kind `Aqua` that was not locked.
- It could see windows of `runner` and of the window server, and of nobody else (question 8). Whether anybody
  else was signed in was not written down.
- `xcodebuild` built the app in 6 seconds.
- **The UI test did not start:** "Failed to initialize for UI testing … Can't authenticate off console … User
  interaction required."

That error comes from macOS asking for a password, and not from the test. Before a UI test starts, macOS wants
an administrator to allow "Automation Mode", unless the Mac was told not to ask. It could not ask on a desktop
that is not on screen. After that run, `sudo automationmodetool enable-automationmode-without-authentication`
worked on the mini. It asked for a password once itself. So **whether a UI test passes there is still unknown**. It has to be run again after
that.

## On GitHub's Mac, 30 December 2026

*Observed.* A UI test of a Mac app and one in the iOS simulator passed from a service that root had put into
the desktop session of the user who is signed in (questions 1 and 4). Two Mac tests at once passed too
(question 7). That Mac does not ask for a password before a UI test.

## What this means already

- A runner for UI tests needs `automationmodetool enable-automationmode-without-authentication`, which is a
  setting of the whole Mac. The `gui` spec has to say so, and `doctor` has to look for it.

## Still open

| Open | What depends on it |
|---|---|
| Does the test pass on the mini when `runner` is on screen? | Whether the design holds there at all |
| Does it pass when `runner` is signed in but not on screen? | Whether GUI-4 asks for "signed in", or for "on screen". If only the second works, nobody else can use the mini's screen while UI tests run |
| Signing in after a restart (5, 6) | FileVault is on, which rules automatic login out. Somebody has to sign in as `runner` after each restart, or FileVault goes off |
