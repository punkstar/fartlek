# S-2 Storage and privacy

**Needs:** an administrator on the Mac mini, and its external volume · **Blocks:** F-041,
F-042, F-043, and whether signed builds are needed early (REL-3)

## Why

Keeping runner data on an external volume is an MVP requirement, and macOS puts three
obstacles in the way: the privacy system can refuse a background service access to a
removable volume even when it runs as root; external volumes normally mount only when
someone signs in; and a volume can be mounted so that file ownership is ignored, which
would undo the separation between accounts.

Today the Mac mini's runners work on its external volume only because Full Disk Access
was granted to `/bin/bash`. That grant is far wider than a runner manager should need.
This spike finds out whether Fartlek can do better, and says so plainly if it cannot.

## Questions

Privacy:

1. With no permission granted to anything, can a service started by launchd read and
   write the external volume? Try it as root in the system domain, and as a test user
   under the arrangement S-1 chose.
2. If not, which permission makes it work: Full Disk Access, or the narrower permission
   for removable volumes? Granted to what: the `fartlek` executable, a shell, something
   else?
3. Which executable does the privacy system hold responsible when the service's program
   starts a child, and the child starts GitHub's runner, and the runner starts a job's
   shell? Does it change if the first program replaces itself with the next instead of
   staying alive as its parent?
4. Can a bare command-line executable be given the permission in System Settings on this
   macOS at all, or must it be inside an application bundle?
5. Does a grant survive replacing the executable with a new build? Compare an unsigned
   build, an ad-hoc signed build and a build signed with a Developer ID.
6. When access is refused, what exactly does the process see, so that `doctor` can tell a
   privacy refusal from an ordinary permission error?

Mounting:

7. After a restart with nobody signed in, is the external volume mounted? If not, does
   the system setting that mounts disks without a login fix it on this macOS? Does
   FileVault being on or off change the answer?
8. If the volume is encrypted, what happens at boot?
9. How long after boot does the volume appear, and what does a process waiting for it
   see in the meantime? How can a daemon be told the moment it mounts?

Ownership:

10. Is the volume mounted with ownership ignored? How is that detected reliably, and how
    is ownership turned on so that it stays on?
11. With ownership on, can one test user read another test user's `0700` directory on the
    volume? It must not.

Identity:

12. What identifies the volume so it is recognised after being unplugged and plugged back
    in, or mounted at a different path?
13. If a directory is created at the volume's mount path while the volume is absent, what
    happens when the volume is next attached? This is the failure STO-21 exists to
    prevent; confirm it is real.

Homes:

14. Can a hidden user's home be a directory on the external volume? Does anything break
    when the volume is absent at boot?

## How

1. Build a tiny signed and unsigned test executable that tries to list, read and write a
   directory on the volume, records the result and the error, and can either start a
   child or replace itself with one.
2. Run it as a service under each combination in questions 1 to 5, granting permissions
   in System Settings by hand between runs. Record each combination and its result in a
   table.
3. Restart without signing in for questions 7 to 9, with the test service logging once a
   second whether it can see the volume.
4. Remove every test user, service, file and granted permission.

## Answers wanted

- The smallest grant that lets Fartlek's runners use an external volume, the exact steps
  a person takes to make it, and whether builds must be signed for it to last.
- If nothing smaller than today's grant works, that fact, stated plainly.
- The checks `doctor` should run for STO-30 to STO-35, each with the command or call that
  performs it.
