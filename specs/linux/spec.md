# Linux runners on a Mac

**Status:** outline · **Capability:** `linux`

Some jobs need Linux, run for hours, or should not be trusted with the Mac: a deep security
scan is all three. This outline says how Fartlek runs them in Linux virtual machines on the
Mac (D-021). It is not ready to build from. [Spike S-4](../spikes/S-4-linux-machines.md)
comes first, and numbered rules are written from its findings.

This is not Fartlek running on Linux. That is M8.

## What a person sees

- A Linux runner is added with `fartlek add <target> --linux`, or `linux = true` in
  `fartlek.toml`. Its processors, memory, disk and time limit can be set and have defaults.
- It appears in `ls`, `status`, the TUI, the logs and the job history like any other runner.
- A job asks for it with `runs-on: [self-hosted, linux, arm64]`. `container:`, `services:`
  and `docker run` work, because the machine has a Docker of its own inside.

## One machine per job

- A machine is made for one job from a copy of a read-only image, and registered with
  GitHub for one job. When the job ends, fails or reaches its time limit, the machine is
  stopped and its disk deleted. A new machine then waits for the next job.
- A machine or disk that a crash or a power cut left behind is never used again. It is
  deleted before the next one starts.
- One machine at a time runs by default, so that a long job leaves room for the Mac runners.

## What is promised

The job is assumed to be hostile and to be root in its machine. Each promise gets a test that
tries to break it from inside.

- It reads no file of the Mac. There is no shared directory, clipboard or socket. The
  machine has one disk of its own and a small read-only one with its settings.
- It reaches public internet addresses only: not the Mac, the local network, another machine
  or a private overlay network. All its traffic passes a gateway that Fartlek runs. IPv6 is
  off to begin with. A runner can be limited to a list of allowed sites.
- Nothing it does is there for the next job.
- It never sees the credential that makes registrations (D-020).
- It cannot take more processor, memory, disk or time than it was given.
- The process that runs the machine, and the gateway, each have an account of their own that
  can reach nothing of Fartlek's, of a runner's or of a person's.
- The image is signed by the project and checked before use. It is rebuilt every week.

## What is not promised

- That Apple's virtualization has no flaw. Somebody who has one gets out of the machine and
  into an account with no rights.
- That a job keeps what it was given to itself. It can send its source code and its secrets
  anywhere the gateway lets it.
- Anything about attacks through the processor that machines share.

Public repositories are refused until the promises have been tested by attack. The
documentation says all of this plainly.

## To be checked

- Everything that S-4 asks.
- How the daemon learns what a job is doing. A machine's output is written by the job, as a
  runner's log is (RUN-74), and is believed no more than that.
- How a polite stop and the time limit treat a job that runs for days (RUN-51).
- Whether Intel Linux programs are needed. macOS can run them in a machine, but only through
  a directory that it shares with it.

## Known limits

GitHub's token for a job can be refreshed for 24 hours at most, and a job can run for 5 days
([GitHub](https://docs.github.com/en/actions/concepts/security/github_token)). A longer job
needs another way to hand in its results.
