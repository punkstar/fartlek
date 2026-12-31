# The scripts of spike S-1

They answer the questions in [S-1](../S-1-services-and-accounts.md) on the Mac mini. They
are thrown away afterwards and are no part of the product.

**They ran once on the Mac mini, on 30 December 2026.** [findings.md](findings.md) says what that
showed. The Mac was not restarted, and three mistakes in the scripts left questions open. Those are
corrected here, and the corrections have not run on a Mac. Each step writes down what every command
printed and how it ended, so a command that macOS refuses is a finding.

Everything they make is called `fartlek-spike` or `_fartlek-spike`. They touch no runner
that is on the machine already. Every step that changes something says what, and waits for
`yes`.

## Steps

Run them in this order, in this directory. Together they take about 45 minutes, most of
it waiting, and one restart.

| | Command | What it does |
|---|---|---|
| 1 | `./spike.sh look` | Reads what the Mac is like. Changes nothing |
| 2 | `sudo ./spike.sh setup` | Makes two hidden users in two ways, and starts small services in every way that may work (questions 1, 2, 4 to 7) |
| 3 | `sudo ./spike.sh dying` | Lets one service fail for 90 seconds, and stops one that does not want to stop (question 8) |
| 4 | `sudo ./spike.sh jobs` | Builds a small project, boots a simulator, signs a file and runs a Homebrew tool, as a hidden user (questions 9 to 12) |
| 5 | Restart. Wait 3 minutes at the login window. Look whether the new users are shown there. Sign in | |
| 6 | `sudo ./spike.sh after-restart` | Collects what ran before anybody signed in (questions 4 and 7) |
| 7 | `sudo ./spike.sh cleanup` | Removes everything, and lists what is left, which should be nothing |

`sudo ./spike.sh cleanup` can be run at any time, also after a step that failed.

With FileVault on, a Mac does not start until somebody unlocks it, and step 5 then shows
less than it should. `look` says whether it is on.

## Afterwards

What was seen is in `results/`, which git leaves alone, because it lists the Mac's users and
services by name. The answers go into `findings.md` beside the spike. Question 3, whether
macOS objects to such users over time, cannot be answered in an hour.
