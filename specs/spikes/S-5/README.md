# The scripts of spike S-5

They answer the questions in [S-5](../S-5-x64-linux-jobs.md) on the Mac mini: whether whole Linux jobs
can run as x64 on it. They are thrown away afterwards and are no part of the product.

## Steps

Run them in this directory. Runners that are on the Mac go on working, but a job that runs meanwhile spoils the times.

| | Command | What it does |
|---|---|---|
| 1 | `./spike.sh prepare` | Downloads Ubuntu and GitHub's runners, about 600 MB, checks them, and builds the program. Needs Xcode |
| 2 | `sudo ./spike.sh run` | Says what it will make and waits for `yes`. Runs one machine for a few minutes, and then removes all that it made |

`sudo ./spike.sh cleanup` removes it if step 2 was cut off. What was downloaded is in `build/`, which can be deleted.

Everything is called `fartlek-spike-x64`, `_fartlek-spike-x64` or `tech.nickjones.fartlek-spike.x64`, so what is
left of S-4 is not in the way and is not touched.

## The machine

Ubuntu's own kernel, with the two modules that it needs for this, and Ubuntu's base files for Arm and for Intel,
each with a fixed SHA-256. GitHub's newest runner for both, with the checksum that GitHub publishes. All of it is in memory. Its
one program is [guest.sh](guest.sh). It has no disk and no network, and what it shares is the translator.


## Afterwards

What was seen is in `results/`, which git leaves alone. The answers go into `findings.md` beside the scripts.
