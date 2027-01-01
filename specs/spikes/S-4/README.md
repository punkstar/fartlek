# The scripts of spike S-4

They answer the questions in [S-4](../S-4-linux-machines.md) on the Mac mini: whether a service of
macOS can run a small Linux virtual machine with nobody signed in, and what that costs. They are
thrown away afterwards and are no part of the product.

Everything they make is called `fartlek-spike` or `_fartlek-spike`. They touch no runner that is on
the Mac already, but the restart ends the jobs that are running. Every step that changes something
says what, and waits for `yes`.

## Steps

Run them in this order, in this directory. They take about 10 minutes and one restart.

| | Command | What it does |
|---|---|---|
| 1 | `./spike.sh look` | Reads what the Mac is like. Changes nothing |
| 2 | `./spike.sh prepare` | Downloads Ubuntu's kernel and base files, checks them, and builds the program. Needs Xcode |
| 3 | `sudo ./spike.sh setup` | Runs machines by hand and as a service of a hidden user, and measures them (questions 2, 4, 5 and 7). Leaves one that starts with the Mac |
| 4 | Restart with `sudo fdesetup authrestart`. Leave the Mac at its login window for 3 minutes. Sign in | |
| 5 | `sudo ./spike.sh after-restart` | Collects what ran before anybody signed in (question 1). Run it again a day later to see whether the machine lasted |
| 6 | `sudo ./spike.sh cleanup` | Removes everything, and lists what is left, which should be nothing |

`sudo ./spike.sh cleanup` can be run at any time, also after a step that failed.

With FileVault on, `fdesetup authrestart` is what gets the Mac to its login window with nobody
signed in. After an ordinary restart whoever unlocks the Mac is signed in at once, and step 5 would
show nothing.

## The machine

Ubuntu's own kernel and base files, both with a fixed SHA-256, in memory only. Its one program is
[guest.sh](guest.sh). It has no shared directory, and its disk is a
clone on the Mac's own disk. Its network ends in
[machine.swift](machine.swift), which counts what arrives and passes nothing on. So "did not reach"
is what it has to say about every address.

They were tried on a GitHub Mac on 1 January 2027, which is a virtual machine and cannot run one:
macOS answered "Virtualization is not available on this hardware". Everything around that worked,
and `cleanup` left nothing. The guest ran in an emulator.

## What they do not answer

- **A program signed as the releases are (6).** This one is signed for this Mac only.

## Measuring again

The first run, on 1 January 2027, left the network and the memory open. [findings.md](findings.md) has
what it showed. With the machine that starts with the Mac still there, `./spike.sh prepare` and then
`sudo ./spike.sh again` ask the rest. No restart is needed.

With a volume after it, such as `sudo ./spike.sh again /Volumes/Runners`, a second machine has its disk
there (question 3). macOS refuses that until `/private/var/fartlek-spike/bin/machine` is allowed under
System Settings, Privacy & Security, Full Disk Access ([S-2](../S-2/findings.md)). Take it out of that
list after `cleanup`. The directory `fartlek-spike` is made on the volume, and nothing else there is touched.

## Afterwards

What was seen is in `results/`, which git leaves alone, because it names the Mac's users. The
answers go into `findings.md` beside the spike.
