# S-4 Linux machines

**Needs:** an administrator on the Mac mini, and a restart · **Blocks:** the `linux` spec

## Why

D-021 wants a Linux virtual machine per job, run by Apple's Virtualization framework and
started by a system service. An Apple engineer calls that framework
["not daemon safe"](https://developer.apple.com/forums/thread/822670), because it is linked to
AppKit. What is reported there is about macOS guests. Nothing was found that proves it either
way for Linux guests. GitHub's Macs are believed to be virtual machines that cannot run
another inside, so this needs the mini.

## Questions

The first decides the design:

1. Does a Linux machine start from a service in launchd's system domain that runs as an
   unprivileged, hidden user who has never signed in? After a restart, with nobody signed in?
   And stay up for a day?

If it does:

2. How long does it take from starting the process to the guest's first program? How much
   memory does a waiting machine hold, and is memory that the guest frees given back?
3. Can the machine's disk be a copy-on-write clone on the external volume, and is the
   permission found in S-2 enough for it?
4. Does a network made from a pair of sockets work without any entitlement beyond the one for
   virtualization, and how fast is it? Can the guest reach anything when the other end of the
   pair forwards nothing?
5. Which processes does macOS start for a machine, as which user, and are they gone when the
   service is killed? Is anything left behind?
6. Does a program with the virtualization entitlement, signed as Fartlek's releases are,
   start as a bare program and not inside an application bundle (D-014)?
7. Do the limits hold? A guest that uses all the processor and memory it has must not
   stop a Mac build from finishing.

If it does not, the same questions go to
[libkrun](https://github.com/containers/libkrun), which uses the lower-level Hypervisor
framework. After that comes a service in the session of a signed-in user.

## How

1. Write a tiny program that starts a machine from a kernel and a small root disk, both from
   a release with a published checksum. It has no shared directory and no network at first.
2. Run it by hand, then as a service under a hidden test user made as in S-1.
3. Restart without signing in, and read what it recorded.
4. Answer questions 2 to 7 with the same program.
5. Remove the service, the user, the disks and the program.

## Answers wanted

- Which framework Fartlek uses, with the exact property list and entitlements.
- The numbers from question 2, so that the default limits can be chosen.
- What is left behind by a killed machine, and how to find it.
