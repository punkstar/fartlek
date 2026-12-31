# The scripts of spike S-2

They answer the questions in [S-2](../S-2-storage-and-privacy.md) on the Mac mini: whether a runner's
service can work on the external disk, what has to be allowed for that, and whether the disk is there after
a restart before anybody signs in. They are thrown away afterwards and are no part of the product.

**The external volume and what is on it stay as they are.** The scripts add an empty volume called
`fartlek-spike` beside it on the same disk, use only that, and delete it at the end. They touch no runner that
is on the machine already, but step 5 restarts the Mac, which ends the jobs that are running.

Every step that changes something says what, and waits for `yes`.

They ran on the Mac mini on 31 December 2026, without step 4, which ran on GitHub's own Mac with a disk image in
place of the disk. [findings.md](findings.md) has what that showed.

## Steps

Run them in this order, in this directory. Together they take about 20 minutes and one restart. `<disk>` is
where the external volume is mounted, such as `/Volumes/Data`, and `<user>` is the user that runners run as.

| | Command | What it does |
|---|---|---|
| 1 | `./spike.sh look <disk>` | Reads what the disk is like. Changes nothing |
| 2 | `sudo ./spike.sh setup <disk> <user>` | Adds the volume, turns ownership on, unmounts and mounts it, and has a service of root's and one of the user's use it (questions 1, 3, 6, 10 to 13) |
| 3 | `sudo ./spike.sh again` | Only if step 2 was refused: allow the program as it says, then run this (questions 2 and 4) |
| 4 | `sudo ./spike.sh rebuild` | Only after step 3: the same with a new build of the program, as after an upgrade (question 5) |
| 5 | `sudo ./spike.sh restart` | Has macOS mount external disks without a sign-in, and restarts the Mac (questions 7 and 9) |
| 6 | Leave the Mac at its login window for 3 minutes. Sign in | |
| 7 | `sudo ./spike.sh after-restart` | Collects when the volume was there |
| 8 | `sudo ./spike.sh cleanup` | Removes everything, puts the setting back, and lists what is left, which should be nothing |

`sudo ./spike.sh cleanup` can be run at any time, also after a step that failed.

With FileVault on, step 5 asks for a name and a password. macOS then unlocks the disk by itself this once
(`fdesetup authrestart`), and shows its login window with nobody signed in. After an ordinary restart whoever
unlocks the Mac is signed in at once, and the step would show nothing.

## What they do not answer

- **An encrypted external volume (8)**, unless the one there is one. `look` says so.
- **The home of a hidden user on the volume (14).** That comes with accounts that Fartlek makes (F-030b, F-043b).
- **A disk that is really pulled out.** That is part of checkpoint C-3, with Fartlek itself.

## Afterwards

What was seen is in `results/`, which git leaves alone, because it names the Mac's disks and users. The answers
go into `findings.md` beside the spike.
