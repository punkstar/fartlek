# S-5 findings

Run on 2 January 2027 on the Mac mini (Apple M6, 24 GB): `./spike.sh prepare` and
`sudo ./spike.sh run`, as in [README.md](README.md). Two Linux runners and the machine that S-4 left
were running beside it.

**GitHub's runner for x64 works in a Linux machine on the mini, through Apple's translator.**

"Observed" means that the output shows it. The raw output is not in the repository.

**1. The runner.** *Observed.* GitHub's runner 2.339.1 for x64 starts and says its version. Node 24, which actions are
written for, did a calculation, made checksums and started a program, with the same results as on Arm.
*Unknown:* a whole job from GitHub.

**2. What a job sees.** *Observed.* `uname -m` says `x86_64`, `dpkg` says `amd64`, Node says `x64`. A program that becomes
root, as `sudo` does, became root.

**3. Speed.** *Observed once each, with other machines running.*

| Work | Arm | x64 | Times as long |
|---|---|---|---|
| Node: a calculation and checksums | 1,431 ms | 3,165 ms | 2.2 |
| Packing 200 MB | 689 ms | 1,648 ms | 2.4 |
| A loop in Perl | 834 ms | 4,871 ms | 5.8 |
| GitHub's runner says its version | 54 ms | 393 ms | 7.3 |
| Starting 500 short programs | 78 ms | 7,788 ms | 100 |

Starting a program costs about 16 ms, whatever it then does. Jobs that start thousands, such as `configure` scripts, will
feel that most. Apple's translator can keep what it has translated, which this did not turn on. *Unknown:* whether that helps.

**4. The shared directory.** *Observed.* It holds two programs, `rosetta` and `rosettad`, both of root's. Root in the machine could not
make, delete, rename or change the mode of anything in it ("Operation not permitted"), although Linux had it mounted for
writing. *Unknown in part:* writing into `rosetta` failed with "Text file busy", because it was in use. So that try does not
show that macOS would have refused it.

**5. From a service.** *Observed.* All of this ran as a service of a hidden user who has never signed in. Somebody was signed in
at the Mac. *Unknown:* with nobody signed in.

## Answers

- **D-021 gets x64 by translation.** QEMU is not needed, and it crashed on two of these checks in an emulator.
- **LNX-20** needs an exception for one directory, which holds Apple's translator and nothing else, and only for
  machines that are x64.
- **The README** says that x64 takes two to six times as long as Arm for calculations, and much longer for starting many programs.

## Also seen

- The machine that S-4 left had been running for 24 hours and 31 minutes. That its process was there is observed, and
  not what its guest was doing.
- A `distnoted` of an earlier user was still running under the id that this spike's user was given (495). It had begun 18 hours
  earlier, and the spike's user was seconds old. So some hidden user was deleted while a process of its own went on, or macOS started
  one while it was being deleted. Whose it was is unknown. The ids of deleted users are given out again, so this matters to ACC-24.

## Still open

| Open | Where |
|---|---|
| A whole job, with real actions, `docker build` and `container:` (1) | C-9 |
| Whether the translator's own store makes starting programs faster (3) | F-141 |
| Writing into the translator while nothing uses it (4) | F-141, C-9 |
| Nobody signed in (5) | C-9 |
