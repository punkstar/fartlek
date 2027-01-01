# Runners with a desktop

**Status:** draft for review · **Capability:** `gui`, part of `runners` · **Milestone:** M6

Some jobs need a desktop: UI tests of Mac apps, browser tests that are not headless,
anything that clicks through an app. A program has a desktop only inside the session of a
user who is signed in. This spec says how a runner gets one. It rests on what
[spike S-3](../spikes/S-3/findings.md) saw.

UI tests in the iOS simulator do not need any of this. They pass in an ordinary runner
([C-1](../evidence/C-1.md)).

## Asking for a desktop

- **GUI-1** A runner is headless unless it was made with a desktop: `fartlek add --gui`,
  `gui = true` in `fartlek.toml`, or `yes` in the TUI's form (TUI-44). It never changes
  afterwards, like the account (RUN-2).
- **GUI-2** A headless runner stays as it is: it starts at boot with nobody signed in
  (RUN-32), and has no desktop, also while its account's user is signed in.
- **GUI-3** A runner with a desktop needs an `existing` account, because only a user who
  can sign in has a session. With a managed account, `add` and `plan` refuse and say so.
- **GUI-5** A job never gets the desktop of somebody who can manage Fartlek. That needs
  nothing new: a user who may control the daemon is refused as an account, with no
  override (ACC-12), and is looked at again when a runner is added. The README says to
  take a user who is nobody's own login.
- **GUI-6** Runners with a desktop under one account share one mouse and one window in
  front, so their UI tests can disturb each other. `add` and `plan` warn when there would
  be a second. The way to run tests side by side is an account for each.
- **GUI-9** `ls`, `status` and the TUI show which runners have a desktop, and `export`
  writes it. In a list `(gui)` stands behind the account, as `(org)` does behind an
  organisation.

## Running

- **GUI-4** While its account's user is not signed in, such a runner is `blocked` with
  `session-required`. It starts by itself within 10 seconds of the user signing in.
  Signed in is enough: the user need not be the one on screen.
- **GUI-10** Its service is in the graphical domain of its user, `gui/<uid>`, and nowhere
  else. The property list is where only root can write, and never in the user's home or
  in a directory that launchd reads by itself. The daemon puts the service there each
  time the user has signed in.
- **GUI-11** When the user signs out, macOS ends everything in the session. The runner
  becomes `blocked`, not `failed`, and this does not count as a death (RUN-35). A job
  that was running is lost, as with `stop --now`. The documentation says so.
- **GUI-12** A job runs as the user whose session it is, so it can stop its own runner's
  service. The daemon starts it again as RUN-40 says. It believes nothing that such a
  service says about itself which it would not believe of any runner.
- **GUI-13** The environment is the one of RUN-33 and holds nothing of the session's, such
  as `SSH_AUTH_SOCK`, which launchd adds there.
- **GUI-14** Everything else about runners holds for these too: draining, logs, jobs,
  removing and repairing. `stop` and `rm` work while the user is signed out.

## What the Mac needs

- **GUI-8** macOS asks for an administrator's password before a UI test may drive a Mac
  app, and nobody is there to type it. The Mac has to be told once not to ask:
  `sudo automationmodetool enable-automationmode-without-authentication`. While there is
  a runner with a desktop and the Mac still asks, `fartlek doctor` warns and names that
  command, and so does `add --gui`. On a system without that
  command nothing is said.
  Fartlek never changes the setting itself: it holds for the whole Mac, and lets any
  program there start UI automation without an administrator agreeing.
- **GUI-7** After a restart somebody has to sign in as the runner's user. macOS can do
  that by itself only if automatic login is on, which FileVault rules out. While there is
  a runner with a desktop, `doctor` says which of the two holds. That is a note and not
  something wrong. Whether to turn FileVault off is the person's choice, and Fartlek does
  not advise it.
- **GUI-15** The README has a section on runners with a desktop. It covers signing the
  user in and switching away, GUI-8 with how to undo it
  (`sudo automationmodetool disable-automationmode-without-authentication`), GUI-7,
  GUI-11, a screen that must not be locked, and what such a runner costs in safety: its
  jobs reach everything that is open in that session, the user's unlocked login keychain
  included. So the user should have nothing in it that a job may not see.

## In simulation

- **GUI-16** The pretend machine has users who are signed in and users who are not, and a
  test can sign them in and out. Everything above but the README can be tried there.

## To be checked

All in checkpoint C-5:

- That a test passes while somebody else works at the screen, and in a session that was in
  the background overnight. S-3 saw the login window on screen, for a few minutes.
- What macOS does to a job when its user signs out, and how soon the daemon can tell.
- Whether `automationmodetool` says the same without root as with it.

## Not wanted

- A virtual display for macOS jobs.
- Screen recording or remote viewing of what a job does.
- Signing a user in, or turning automatic login on. Both need the user's password.
- A desktop on Linux. It gets its own outline when Linux starts.
