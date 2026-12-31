# GUI access

**Status:** outline, waiting on spike S-3 · **Capability:** `gui` · **After the MVP**

Some jobs need a desktop: Xcode UI tests, the iOS simulator when it must show a window,
browser tests that are not headless, anything that drives a macOS app. A process only has
a desktop when it runs inside the session of a user who is signed in at the screen. This
spec will say how a runner gets one. It is an outline until spike S-3 reports, because the
design depends on how macOS behaves.

## What is wanted

- **GUI-1** A runner is headless unless it asks for a desktop with `gui = true`.
- **GUI-2** A headless runner starts at boot with nobody signed in (RUN-32) and has no
  access to any desktop.
- **GUI-3** A runner with `gui = true` runs inside the desktop session of its own
  account. It needs an `existing` account, because only a user who can sign in has a
  session ([accounts/spec.md](../accounts/spec.md)).
- **GUI-4** While its account is not signed in at a desktop, such a runner is `blocked`
  with `session-required`, and starts by itself when the account signs in.
- **GUI-5** A job never gets the desktop of the person who owns the machine. A runner
  whose account is the same user as someone's working login is refused for `gui = true`
  unless they pass `--allow-shared-desktop`.
- **GUI-6** Two runners with `gui = true` under one account share one desktop, and
  Fartlek warns that their UI tests can interfere with each other.
- **GUI-7** `fartlek doctor` explains what a desktop session needs on this machine:
  whether automatic login is possible, and what prevents it when it is not.
- **GUI-8** macOS asks for an administrator's password before a UI test may drive a Mac app,
  and nobody is there to type it for a runner. The Mac has to be told once not to ask:
  `sudo automationmodetool enable-automationmode-without-authentication`. While a runner
  has `gui = true` and the Mac still asks, `fartlek doctor` warns and names that command.
  The setting holds for the whole Mac and lets any program there start UI automation
  without an administrator agreeing, so Fartlek never changes it itself. The
  documentation says all of this where it explains runners with a desktop, and says how to
  undo it: `sudo automationmodetool disable-automationmode-without-authentication`.

## What is believed, and must be checked

- A service placed in a signed-in user's graphical launchd domain runs inside that user's
  desktop session and can show windows.
- A user's graphical domain exists only while that user is signed in at the screen,
  through fast user switching, or through screen sharing.
- Automatic login cannot be turned on while FileVault is on. A headless Mac that must
  give jobs a desktop after an unattended restart therefore needs FileVault off, or a
  person to sign in.
- A user with no password cannot sign in, so a managed account can never have a desktop.

## Not wanted

- A virtual display for macOS jobs.
- Screen recording or remote viewing of what a job does.
- GUI access on Linux. It gets its own outline when Linux starts.
