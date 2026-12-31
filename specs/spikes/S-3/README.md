# The scripts of spike S-3

They answer the questions in [S-3](../S-3-desktop-session.md) on the Mac mini: how a job that
Fartlek starts gets a desktop, so that UI tests of Mac apps can run. They are thrown away
afterwards and are no part of the product.

Everything they make is called `fartlek-spike`, but for a directory `fartlek-spike-work` in the
home of the user the jobs run as. They touch no runner that is on the machine already. Every step that
changes something says what, and waits for `yes`.

**Steps 1, 2, 7 and 10 ran on GitHub's own Mac on 30 December 2026**, and a UI test of a Mac app
passed from a service that root had put into the desktop session. That Mac has nobody at the screen,
allows UI tests without a password and has its one user signed in, so it says nothing about the other
steps or about the mini.

## Before you begin

- The jobs run as an existing user who can sign in and is no administrator. The steps call it `runner`.
- Sign in as that user at the screen, and leave the screen unlocked.
- Type the commands **as an administrator over SSH from another computer**, so that the desktop stays
  as it is. For that, "Remote Login" has to be on in System Settings, under General, Sharing.

## Steps

**Three steps are enough: 2, 3 and 5, with 3 first. Then 10.** They take about 10 minutes. The others would not
change how Fartlek is built:

- 4, `locked`: Apple does not support UI tests of Mac apps on a locked screen, so Fartlek will ask for an
  unlocked one whatever this shows.
- 6, `shared`: only if 5 fails, or if nobody will ever sign in at the mini's own screen.
- 7, `two`: passed on GitHub's Mac. Fartlek warns about it anyway (GUI-6).
- 8, `watch`: is found out when the part that watches for a sign-in is built.

| | Command | What it does |
|---|---|---|
| 1 | `./spike.sh look` | Reads what the Mac is like. Changes nothing |
| 2 | `sudo ./spike.sh run runner unlocked` | From a service that root puts into the desktop session: a UI test of a Mac app and one in the iOS simulator (questions 1 and 4) |
| 3 | `sudo ./spike.sh automation` | Lets UI tests start without an administrator's password typed at the screen. Do it before every other step: 4 to 6 refuse to run without it. It holds for the whole Mac until step 9 |
| 4 | `sudo ./spike.sh run runner locked` | The Mac test again. Lock the screen when it says so (question 2) |
| 5 | `sudo ./spike.sh run runner switched` | Again. Switch to another user, without signing `runner` out, when it says so (question 2) |
| 6 | `sudo ./spike.sh run runner shared` | Again, with `runner` signed in through screen sharing only. Leave this out if you will never do that (question 2) |
| 7 | `sudo ./spike.sh two runner` | Two UI tests at the same time (question 7) |
| 8 | `sudo ./spike.sh watch runner` | Writes down for 4 minutes when `runner` signs out and in (question 3) |
| 9 | `sudo ./spike.sh automation-off` | Undoes step 3. A runner for UI tests needs it, so leave it on if the mini is to be one |
| 10 | `sudo ./spike.sh cleanup runner` | Removes everything, and lists what is left, which should be nothing |

`sudo ./spike.sh cleanup runner` can be run at any time, also after a step that failed.

Each run also counts whose windows the job can see (question 8). FileVault rules automatic login out,
and `look` says whether it is on, so questions 5 and 6 need a decision about FileVault first.

## Afterwards

What was seen is in `results/`, which git leaves alone. The answers go into `findings.md` beside the
spike.
