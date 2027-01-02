# S-5 Linux jobs that run as x64

**Needs:** an administrator on the Mac mini, and about 10 minutes · **Blocks:** nothing any more ([findings](S-5/findings.md))

## Why

Nick asked for Linux jobs that run as `x64`, not only for Intel containers in an Arm job. The mini
has an Arm processor, and macOS can only start Linux machines for Arm on it. Inside one, macOS lets Linux
[run programs for Intel](https://developer.apple.com/tutorials/data/documentation/virtualization/running-intel-binaries-in-linux-vms.md),
by translating them. From macOS 27 on that is part of macOS, with nothing to install.

Two things cannot be known from a desk. GitHub's runner for x64 is a .NET program, and nothing was
found that says whether it runs translated. And macOS gives the translator to the machine only as a shared
directory, while LNX-20 promises a machine that shares nothing with the Mac.

## The design that it tests

The machine stays what it is: Arm, with Ubuntu's kernel, systemd and Docker for Arm. Beside that, the image
for x64 has a second Ubuntu, for Intel, in a directory of its own. GitHub's runner for x64 runs in there, and
so does everything that a job's steps start. So `runner.arch` is `X64`, `setup-node` and its like
fetch programs for Intel, and `apt-get install` installs them. Docker's containers are for Intel
unless a job asks for something else.

Running all of the machine as Intel programs would be simpler to describe, but it puts systemd and Docker's
own work with the network through the translator too, where nobody gains by it.

Without the translator there is QEMU, which needs no shared directory and is believed to be much slower.

## Questions

The first decides whether there is an x64 runner at all:

1. Does GitHub's runner for x64 start in such a machine? Does the Node that actions are written for?
2. What does a job see: which processor, which packages, and can it become root with `sudo`?
3. How much slower is it than the same work for Arm, for a long calculation and for many short programs?
4. What is in the shared directory, and can root in the machine change any of it?
5. Does all of this work from a service of a hidden user who has never signed in, as S-4 found
   for a machine without the translator?

## How

[The scripts](S-5/README.md) start one machine with Ubuntu for Arm, an Ubuntu for Intel in a directory, and both of
GitHub's runners, and remove everything when it has ended. It has no disk and no network.

## Answers wanted

- Whether D-021 gets x64 by translation, by QEMU, or not at all.
- The numbers from question 3, for the README.
- What LNX-20 has to say about the one shared directory, and only for machines that are x64.

## Left for the items that follow

- A real job with real actions, `docker build` and `container:`, because those need GitHub and a network.
- That it works with nobody signed in, after a restart.
- Apple's [promise for Rosetta](https://developer.apple.com/documentation/apple-silicon/about-the-rosetta-translation-environment.md)
  ends with macOS 27, and is about programs for the Mac. Nothing was found that Apple promises about Linux
  beyond that. So a new macOS is tried before the mini gets it.
