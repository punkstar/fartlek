# Findings of spike S-2

**Not finished: it has not run on the Mac mini.** What is here is from GitHub's own Mac (macOS on Apple silicon,
FileVault off), on 31 December 2026, with a disk image in place of an external disk. A disk image shows how
volumes and ownership work. It does not show what the privacy system does about a real disk, nor what is mounted
at boot.

## Answers so far

**10. Ownership.** *Observed.* A volume other than the Mac's own is mounted with ownership ignored: `mount` says
`noowners` and `diskutil info` says `Owners: Disabled`. `sudo diskutil enableOwnership <volume>` turns it on at
once. It was still on after the volume was unmounted and mounted, and after the image was detached and attached,
also when that was done with `-owners off`.

**What was made before ownership was turned on belongs to everybody.** *Observed.* A file with the mode `0644`,
made by one user while ownership was ignored, could be written by the user `nobody` after it was turned on. The
volume keeps the owner 99 for it, which stands for whoever asks. `ls` shows a user their own number for such a
file. A new volume's own top directory can be like that too, and with the mode `0775` it can belong to a group
that its members can change it through.

**11. Another user's directory.** *Unknown.* The script asked as the user whose directory it was. It asks as
another one now.

**12. The same volume.** *Observed.* `diskutil mount <volume UUID>` finds it, and the UUID stays.

**13. A directory in the volume's place.** *Observed for an empty one.* `diskutil mount` used it, and removed it on
unmounting. One with something in it was not tried.

**A service whose directories are not there** made none of them (STO-21): launchd left `/Volumes/Gone` missing.

**1. Privacy.** *Observed for a disk image only.* A service of root's and one of `nobody` could list, write and
read, and so could a child and a job's shell. Nothing had been allowed. On the mini, runners needed Full Disk
Access for `/bin/bash`, so a real disk is different.

**5. New builds.** *Observed in part.* `codesign` says that a build without a certificate is known by its hash
alone, which changes with each build. So a permission given to one is probably not one for the next. To be
seen on the mini.
