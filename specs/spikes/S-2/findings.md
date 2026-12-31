# Findings of spike S-2

Run on 31 December 2026 on the Mac mini: macOS 27.2.1 (26B131), Apple silicon, FileVault on, and an external
APFS disk connected through PCI-Express. The steps were `look`, `setup`, `again`, `restart`, `after-restart` and
`cleanup`, as in [README.md](README.md). `rebuild` was left out. The script added its own volume to that disk, and
deleted it at the end.

What the mini was not needed for was tried on GitHub's own Mac, with a disk image in place of the disk. That Mac
has System Integrity Protection off and refuses a service nothing, so what it lets pass says nothing about
privacy.

"Observed" means that the output shows it. The raw output lists the Mac's disks and users and is not in the
repository.

## In short

A service can keep runners' files on an external disk, before anybody signs in, once a person has done two
things: allowed **one program** Full Disk Access, and told macOS to mount external disks without a sign-in.
Neither a shell nor anything else that a job starts has to be allowed.

## Privacy

**1. Without a permission.** *Observed.* macOS refuses everything on the external volume: to a service of root's
as well as to one of an ordinary user, and in a directory that is that user's own.

**2. Which permission.** *Observed for Full Disk Access.* Given to the program that the service runs, it made
listing, creating, writing, reading and deleting work, for root's service and for the user's. macOS's log names
the service that it asked for as `kTCCServiceSystemPolicyAllFiles`, which is Full Disk Access. The narrower
permission for removable volumes was not tried: System Settings only lists programs there that have asked for it,
and a service has nobody to ask.

**3. Who is held responsible.** *Observed.* The program that the service runs. Its child had the permission too,
and so had the `/bin/bash` that the child replaced itself with, and the `/bin/ls`, `/bin/cat` and `/bin/rm` which
that started. So allowing Fartlek's program covers GitHub's runner and its jobs, and `/bin/bash` needs nothing.
Whether the first program may replace itself, and not only its child, was not tried. Fartlek's shim stays.

**What launchd does itself is not covered.** *Observed after the spike*, on the same Mac on 31 December 2026, with
Fartlek 1.0.0-alpha.2, whose program had the permission. The runner's service had its `StandardOutPath` on the external
volume. launchd opens that file before it runs the program, and was refused: "Unable to open stdout path (…), error
0x1 - Operation not permitted". The program never ran. The spike's own services wrote to the Mac's disk, and named no
working directory, so they did not meet this. Whether launchd may use a `WorkingDirectory` there is unknown. STO-36
does not rely on it.

**4. A bare program.** *Observed.* System Settings takes one, without an application bundle, by its path.

**5. After a new build.** *Unknown.* The permission was still there after the program had been deleted and the same
build put back. macOS knows a build without a certificate by its hash alone, which `codesign` shows, so another
build is probably another program to it. One that is signed with a Developer ID is known by its identifier and its
team, which stay. Fartlek's releases are signed (REL-10), and C-3 looks whether the permission outlives an
upgrade.

**6. What the process sees.** *Observed.* `EPERM`, "Operation not permitted", from the first directory or file that
is opened. Rights that are missing give `EACCES`, "Permission denied". Whose a directory is and what its rights
are can be asked without a permission.

## Mounting

**7. With nobody signed in.** *Observed with the setting on.* This had the external volume mounted at the login
window, with FileVault on:

```
sudo defaults write /Library/Preferences/SystemConfiguration/autodiskmount AutomountDisksWithoutUserLogin -bool true
```

There was no such setting before. That the volume stays unmounted without it was not tried here; others report it.

**9. How soon.** *Observed.* The Mac started at 21:58:23. At 21:58:31, when the services started, there was nothing at
the volume's path. At 21:58:32 the volume was there, and both services could list their directories. The first
person signed in at 22:01.

The Mac was restarted with `sudo fdesetup authrestart`. That asks for a password, and unlocks FileVault by itself
this once. After any other restart, macOS does not start until somebody has unlocked the Mac.

**8. An encrypted external volume.** *Unknown.* The disk's other volume is encrypted, and was mounted once somebody
had signed in. Nobody looked before that.

**Mount options change.** *Observed.* A volume that is mounted while somebody is signed in has `nosuid` and
`nodev`. After the restart it had neither.

## Ownership

**10. Turning it on.** *Observed on both Macs.* A volume other than the Mac's own is mounted with ownership ignored:
`mount` says `noowners` and `diskutil info` says `Owners: Disabled`. `sudo diskutil enableOwnership <volume>` turns
it on at once. It was still on after the volume was unmounted and mounted, after the image was detached and
attached, also with `-owners off`, and after the restart.

**What was made before that belongs to everybody.** *Observed on GitHub's Mac.* A file with the mode `0644`, made by
one user while ownership was ignored, could be written by the user `nobody` after it was turned on. The volume
keeps the owner 99 for it, which stands for whoever asks. `ls` shows a user their own number for such a file. A
new volume's own top directory has the mode `0775`, so its group can change it.

**11. Another user's directory.** *Observed on both Macs.* A user is refused another's directory with the mode `0700`:
"Permission denied".

## Identity

**12. The same volume.** *Observed on both Macs.* `diskutil mount <volume UUID>` finds it, and the UUID stays.

**13. A directory in the volume's place.** *Observed.* An empty one is used, and is gone once the volume is
unmounted. If there is something in it, macOS mounts the volume beside it, as `/Volumes/<name> 1`, and does so
again the next time (GitHub's Mac). That is what STO-21 prevents.

**A service whose directories are not there** made none of them (GitHub's Mac): launchd left `/Volumes/Gone`
missing.

## Homes

**14. A hidden user's home on the volume.** *Observed on GitHub's Mac* by F-030b's test, on a disk image: Fartlek
creates the user, and its home belongs to it alone. With the volume absent at boot it was not tried.

## Noticed

macOS 27 says in other words than macOS 26 that nothing was ever set: "not found" and not "does not exist".
Fartlek goes by those words in two places, so on macOS 27 it probably finds out nothing there. F-042c mends that.
