# Linux runners on a Mac

**Status:** accepted · **Capability:** `linux`, part of `runners` · **Milestone:** M10

Some jobs need Linux, run for hours, or should not be trusted with the Mac: a deep security scan is
all three. Fartlek runs each of them in a small Linux virtual machine of its own, which is deleted
when the job ends (D-021). This rests on what [spike S-4](../spikes/S-4/findings.md) saw.

This is not Fartlek running on Linux. That is M8.

## How it works

A Linux runner is a runner like any other, with a service, a log and a state. In place of GitHub's
runner for macOS, its service runs one Linux machine after another:

1. It deletes whatever an earlier machine left, and clones the image's disk.
2. It asks the key keeper for a registration that is good for one job.
3. It starts the machine, whose only program registers with that and waits for a job.
4. When the job ends or the time is up, it stops the machine and begins again.

The **key keeper** is a small service with an account of its own. It holds the key of a GitHub App
and does nothing but get those registrations (D-020).

## Asking for one

- **LNX-1** `fartlek add <target> --linux`, or `linux = true` in `fartlek.toml`, makes a Linux
  runner. It never changes into another kind, like the account (RUN-2).
- **LNX-2** It has no account to choose and no desktop: `--account` and `--gui` are refused with
  `--linux`. Fartlek makes a hidden user for each Linux runner, by the rules for managed accounts
  (ACC-20 to ACC-25), and deletes it with the runner. No other runner can use it.
- **LNX-3** It can be given `cpus`, `memory`, `disk` and `time-limit`. Without them it gets half of the
  Mac's cores, a quarter of its memory, 60 GB and 24 hours. They can change at any time, and a
  change holds from the next machine on.
- **LNX-4** The Linux runners that run a job have at most half of the Mac's memory together. There can
  be any number of others. `add`, `set` and `plan` only refuse a runner that wants more than that half for
  itself. A machine gives no memory back before it ends, so its limit is what counts and not what is in use.
- **LNX-8** While the jobs that run leave too little of that half for a runner's machine, the runner has none.
  It is `blocked` with the reason `no-memory`, and its jobs wait on GitHub. It gets a machine again when
  enough of those jobs have ended.
- **LNX-9** A machine that waits for a job is taken away for LNX-8 only after GitHub has removed its
  registration, which GitHub refuses for one that has a job. So no job is lost. A machine with a job is
  never stopped for memory.
- **LNX-5** GitHub lists it with the labels `self-hosted`, `linux` and `arm64`, or `x64` in the place of
  `arm64` (LNX-60), the runner's mark (RUN-26) and the person's own labels.
- **LNX-6** A public repository is refused, and so is an organisation whose runner group lets
  public repositories in. The key keeper looks again each time it gets a registration.
- **LNX-7** Without a GitHub App for the target's owner, `add` at a terminal offers to connect one (LNX-36) and then goes on.
  Elsewhere it says what to do first, and makes nothing. Without an image, which is so right after the
  App was connected, the runner is added and is `blocked` until the daemon has fetched one.

## One machine for one job

- **LNX-10** A machine runs at most one job. Its registration is GitHub's just-in-time kind, which
  ends with that job.
- **LNX-11** When the job ends, whatever its result, the machine is stopped and its disk deleted
  before the next one starts.
- **LNX-12** What a crash or a power cut left behind is never used again. Every start of a machine
  begins by deleting its runner's old disks.
- **LNX-13** The time limit counts from the line with which GitHub's runner says that it runs a job, which it
  prints before anything of the job runs. At the limit the machine is stopped at once, without
  asking the guest, and the log says why.
- **LNX-14** A machine that has waited for 24 hours without a job is replaced, so that none goes on
  waiting with an old image.
- **LNX-15** Ending after a job is no death (RUN-35). A machine that ends before its runner was
  listening is one.
- **LNX-16** The name on GitHub is the runner's name, `-` and 8 random hexadecimal digits, new for
  each machine. This is the exception to RUN-1. Removing the runner removes every registration that
  carries its mark (RUN-96). One that a stopped machine left is removed by GitHub after a day.
- **LNX-17** `stop`, `restart`, drains, `logs` and `jobs` work as for any runner. A drain's limit is
  the runner's time limit, not that of RUN-51.

## What is promised

The job is assumed to be hostile and to be root in its machine. Each of these has a test that tries
to break it from inside ([C-7](../plan.md)).

- **LNX-20** The machine is given two disks, a console, a network, a source of random numbers, and
  nothing else: no shared directory, no clipboard, no socket to the Mac, no USB, no screen. A machine for
  x64 has one directory more (LNX-63).
- **LNX-21** One of the disks is the clone. The other can only be read and holds the machine's
  settings, the registration among them. The Mac never mounts a disk that a guest has written.
- **LNX-22** Everything that the guest sends goes to the gateway, which is part of the program that
  runs the machine. If the gateway ends, the machine ends.
- **LNX-23** The gateway opens connections to public IPv4 addresses only. It refuses every address
  that is private, shared (`100.64.0.0/10`), loopback, link-local, multicast, reserved, or the
  Mac's own on any interface. It looks at the address it is about to connect to, whatever name
  led there.
- **LNX-24** The guest has IPv4 only. TCP and UDP go out; nothing comes in that did not answer
  something. Names are looked up by the gateway, and mail's port 25 is refused.
- **LNX-25** What the guest sends can slow or end its own machine and no more: the gateway bounds
  its connections, its memory and the size of everything it reads.
- **LNX-26** The processors, memory and disk of a machine are limits that the guest cannot pass. A
  machine starts only when its volume has room for its whole disk, and 20 GB beyond that.
- **LNX-27** The program that runs the machine runs as the runner's own hidden user and never as
  root. That user can read none of Fartlek's state, other runners' files or a person's home
  (ACC-40 to ACC-42).

## The key

- **LNX-30** `fartlek linux connect` makes the App in the person's browser (LNX-36) and installs the key
  keeper. `sudo fartlek linux connect --app <client id>` takes an App that is there already: it reads the
  private key from standard input and checks it with GitHub. `sudo fartlek linux disconnect <owner>`
  removes the key of one owner's App, and is refused while there is a Linux runner for that owner. The name
  can be left out while only one App is connected. The key keeper goes with the last key.
- **LNX-31** Each App's key is in one file that only the key keeper's user can read, on the Mac's own disk
  and not in the storage root. It is never printed, logged or sent anywhere, and is not in the
  store. Tokens made from it are kept in memory only.
- **LNX-32** The key keeper answers on a local socket with one call: a registration for the runner
  whose user is asking. It knows the caller from the socket's peer credentials (DMN-22), and the
  runner's target and labels from a file that only root can write. Nothing in the call says what
  to register for. On a second socket it has the same runner's registrations removed (LNX-9), and nobody
  else's.
- **LNX-33** It gives one user at most one registration every 10 seconds.
- **LNX-34** A token it makes is limited to the one repository, or the one organisation, and to the one
  permission that the registration needs.
- **LNX-35** While GitHub does not answer, or refuses, the runner is `blocked` with the reason
  `registration-unavailable`, and tries again after 10 seconds, then less and less often, at least
  every 5 minutes. `status` says what GitHub said.
- **LNX-36** To make an App, Fartlek opens a page of its own in the browser, which hands GitHub what the
  App is to be: private, without a webhook, and with one permission. That is "Administration", or
  "Self-hosted runners" for an organisation. The person presses "Create" there. GitHub sends the browser
  back with a code, for which Fartlek gets the key, and the browser goes on to where the person chooses
  the repositories. `connect <owner/name>` and `connect <organisation>` say whom the App is for. Without
  either it is for the person's own account.
- **LNX-37** The key is never in a file before the key keeper has it. `connect` is run as the person and
  asks for root with `sudo` before the browser opens, for installing the key keeper only. The key goes
  there through a pipe.
- **LNX-38** The page is served on `127.0.0.1` only, for as long as the command runs, and only to who has its
  address, which cannot be guessed. A code counts only with the random text that Fartlek gave GitHub.
  The App has to belong to the account that it was made for. Over SSH no browser is opened: the command
  says how to reach the page from the computer that the person is at.
- **LNX-39** A Mac can have one App for each owner, which is a person's account or an organisation. GitHub
  installs a private App only where it belongs. One App serves all repositories of its owner that it is
  installed on. The owner is the one that GitHub names, and a machine is registered with the App of its
  target's owner and with no other.

## The image

- **LNX-40** The image is an Ubuntu LTS for Arm with GitHub's runner and Docker, built by a workflow of this
  repository each week and for each change to it. `container:`, `services:` and `docker run` work.
- **LNX-41** It is used only if its signature is right for a public key that is built into Fartlek.
  It is never replaced by one that is older.
- **LNX-42** The daemon fetches a newer image when there is one, looking at most once an hour. The
  next machine uses it. Images that no machine uses are deleted.
- **LNX-43** The image belongs to root, and no runner's user can write to it. It is in
  `cache/linux/<version>/` in the storage root.
- **LNX-44** The guest's clock is set from the Mac's before anything needs it.
- **LNX-45** `doctor` warns when the image is older than 30 days.

## Jobs for x64

The mini has an Arm processor, and macOS starts Linux machines only for Arm on it. Inside one, macOS can translate
programs for Intel (D-024). [Spike S-5](../spikes/S-5/findings.md) saw GitHub's runner for x64 work that way. All other
rules hold for these runners too.

- **LNX-60** `--arch x64` with `--linux`, or `arch = "x64"` in `fartlek.toml`, makes a Linux runner for x64. Without it
  a runner is for `arm64`. It never changes, like the kind of the runner (LNX-1), and is refused for a runner that is
  not for Linux.
- **LNX-61** What a job starts is for Intel, unless it brings something else. GitHub's runner and its actions see `X64`,
  `uname -m` says `x86_64`, and `apt-get install` installs programs for Intel. Docker gets images for
  `linux/amd64` unless it is told otherwise, also for `container:` and `services:`.
- **LNX-62** The machine's kernel, its services and Docker itself are for Arm, so they are not translated.
- **LNX-63** The machine shares one directory with the Mac. It holds the translator of macOS and nothing else, and nothing
  in the machine can change it. A machine for `arm64` shares none.
- **LNX-64** Where macOS has no translator, `add`, `plan` and `apply` refuse such a runner and say how to get it. macOS 27
  and later always have it. If it is gone later, the runner is `blocked` with the reason `no-translator`.
- **LNX-65** The image for x64 is one of its own, built, tried, signed and replaced like the other (LNX-40 to
  LNX-45). Its signed part says what it is for, so neither is ever taken for the other. A Mac
  fetches it only while it has a runner for x64.
- **LNX-66** `add`, its form in the TUI and the README say that x64 is slower than Arm, most of all for jobs that start many programs.

## The sticky cache disk

Comes after the first version.

- **LNX-50** `--cache <size>` gives a Linux runner for a repository a cache disk, which the machine has as
  `/cache`. Docker's layers and the usual package caches are kept there. It is off unless asked for,
  and `add` says that a job can leave something for later jobs there.
- **LNX-51** Each job gets a clone of the cache disk. The clone takes the place of the disk only if GitHub
  says that the job ran on this runner's registration, succeeded, and was for the default branch,
  from `push`, `schedule` or `workflow_dispatch`. Otherwise it is deleted.
- **LNX-52** A cache belongs to one repository and is never given to another.
- **LNX-53** `fartlek linux cache clear <name>` empties it.
- **LNX-54** It needs the App's permission to read Actions. Without that, `--cache` is refused.

## What is not promised

- That Apple's virtualization has no flaw. Somebody who has one gets out of the machine and is that
  runner's hidden user on the Mac. They reach no file of anybody's, but they can use the network as
  any program on the Mac can, and can interfere with later jobs of the same runner.
- That a job keeps what it was given to itself. It can send its source code and its secrets to any
  public address.
- That a job cannot reach the local network by way of the router's public address, if the router
  forwards ports and answers on that address from inside.
- Anything about attacks through the processor that machines share with the Mac.
- That every Intel program runs. Apple says that its translator has no AVX-512, and a job for x64 cannot start services
  with `systemctl`, because the machine's own are for Arm. `services:` works.

The documentation says all of this plainly.

## Out of scope for the first version

- The cache disk, and a list of allowed sites.
- Images of a person's own.

## To be checked

- That a machine lasts for days. Seen so far: the process of one that did nothing, for a day (S-5).
- That a whole job for x64 works, with real actions, `docker build` and `container:`, and with nobody signed in (C-9).
- That nothing in the machine can write into the translator while it is not in use (LNX-63). S-5 tried it only while it was. The attack
  tries both (F-141), and C-9 runs it on the mini.
- What GitHub does with a job that arrives in the moment in which a machine is stopped because it waited
  for a day (LNX-14).

## Known limits

Jobs of several Linux runners that begin within the same few seconds can have more than half of the Mac's
memory together, because GitHub gives them out before Fartlek can take the other machines away. They all run.

GitHub's token for a job can be refreshed for 24 hours at most, and a job can run for 5 days
([GitHub](https://docs.github.com/en/actions/concepts/security/github_token)). A job also ends after 6
hours unless its workflow sets `timeout-minutes`. The README says both.
