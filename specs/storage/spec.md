# Storage

**Status:** draft for review · **Capability:** `storage` · **API:** `fartlek.storage.v1`

The storage root is the one directory that holds everything runners produce: their
installations, their workspaces, their caches and their logs. It can be on the machine's
own disk or on an external volume. Supporting an external volume properly is the point
of this spec, because a volume can be absent, can mount late and can ignore file
ownership.

## Layout

```
<storage root>/
  .fartlek-storage        marker: identifies this directory as a storage root
  runners/<runner>/       one runner's installation and its _work directory
  homes/<account>/        a managed account's home
  cache/runner/<version>/ verified runner packages
  logs/<runner>/          captured runner output
```

- **STO-1** There is one storage root per machine. The default is `data` inside the
  daemon's state directory.
- **STO-2** The storage root and the directories directly inside it belong to root. A
  runner's directory and an account's home belong to that account and nobody else can
  read them. Everybody can list the storage root and `runners/`, because GitHub's runner
  has to. That shows the names of the runners, which their services show anyway.
- **STO-3** A managed account's home is `homes/<account>` inside the storage root.
- **STO-4** Fartlek writes runner data nowhere else. Jobs can still write wherever their
  account is allowed to; that is the account's business, not storage's.

## Choosing the storage root

- **STO-10** `fartlek storage init <path>` makes `<path>` the storage root. The path must
  be absolute, must already exist as a directory, and must be empty or already be a
  Fartlek storage root.
- **STO-11** Initialising writes the marker file, containing an id generated for this
  storage root, and records in the store that id, the path, and the identity of the
  volume the path is on.
- **STO-12** Initialising refuses a filesystem that cannot keep ownership and
  permissions (FAT, exFAT, NTFS), a network share, and a volume mounted with ownership
  ignored. On macOS the last one names the command that turns ownership on,
  `sudo diskutil enableOwnership <volume>`, which lasts. It also refuses a directory that
  somebody who is no administrator could replace with another, because the daemon would
  then use whatever was put in its place. So every directory above it belongs to root or
  to an administrator, and nobody else can change what is in it, by its group either. A
  directory in which people can only replace what is their own (the sticky bit) will do.
  A group will do whose members are administrators. The refusal names the directory and
  the command that puts it right. On macOS a volume that was used while ownership was
  ignored keeps no owner for what was made then, and macOS takes everybody for its
  owner. So the top directory of such a volume is refused until it is given to root.
- **STO-13** Initialising warns, and asks, when the path contains a space, because many
  build tools mishandle one.
- **STO-14** The storage root can be changed only while no runner and no managed account
  exists. Moving existing data to a new root comes after the MVP.

## Availability

A storage root on an external volume may not be there. Fartlek never guesses.

- **STO-20** The storage root is **available** when the marker file at its path holds
  the id in the store. Otherwise it is **unavailable**, whatever else is at that path.
- **STO-21** The daemon never creates the storage root or any directory above it. In
  particular it never creates a directory where a volume should be mounted. Doing so
  would quietly put runner data on the wrong disk and stop the real volume mounting at
  that path.
- **STO-22** While storage is unavailable, no runner starts and no operation touches
  runner data. Runners that should be running are `blocked` with `storage-unavailable`.
  Only a start waits: `start` and `restart` are accepted and leave the runner blocked.
  `add`, `repair`, `rm`, creating and deleting a managed account, a package download and
  `logs` are refused at once, and say that the storage root is not there. `stop`,
  `account adopt` and removing an existing account work, because they touch no runner
  data. An operation that was in progress when the storage went fails at the step that
  needs it. Once the storage is back, running its command again finishes the job. An
  `add` is the exception: its runner is recorded already, so a second `add` is refused
  because the name is taken, and `fartlek repair` finishes it. The refusal says so.
- **STO-23** When storage becomes available, blocked runners start by themselves. The
  daemon learns of it from the operating system's mount events and also checks every
  10 seconds. A mount event says only that something changed; the daemon then reads the
  marker. A volume that does not answer within 2 seconds counts as unavailable.
- **STO-24** When storage becomes unavailable while runners are running, the daemon
  stops their services and marks them `blocked`. Jobs in flight are lost, and the log
  says so. A runner shows `blocked` before its service has stopped, except one that an
  operation is restarting at that moment: its service is stopped first, it shows
  `stopped`, and then `blocked`. A process that was running when the storage went is
  always stopped, also if the storage is back sooner: what it had open is gone. The
  daemon remembers that the storage went, and stops such a process when it next looks at
  the runner, whether or not the storage is back by then. An absence that began and ended
  between two looks, and that nothing told the daemon of, it cannot know about. A stop
  that was waiting for a job ends, because the job is lost. The daemon's log names the runner
  and says that its storage had gone. Whoever watches is told `blocked` and then
  `starting`, once each, as for any absence. A mount event alone does not count as being
  told of an absence: if the marker is there when the daemon reads it, nothing is known
  to have gone. A volume that did not answer for 2 seconds has gone (STO-23). A runner
  that the service manager started again by itself after the storage was back is started
  once more, because the daemon cannot tell when that was.
- **STO-25** Starting the daemon before the volume has mounted is normal, not an error.
  The daemon waits for as long as it takes.
- **STO-26** A volume can be lost for good, and there must be a way out (RUN-5). While
  storage is unavailable, `fartlek rm <name> --leave-data` removes a runner without
  touching its files: its registration, its service and its record go, and whatever is
  on the storage root stays where it is. `fartlek account rm <name> --leave-data` does
  the same for a managed account: the user and the record go, and the home stays. Each
  asks first and says what it leaves. Each is refused while storage is available, when
  the ordinary command works. Once no runner and no managed account is left, another
  storage root can be chosen (STO-14). What stays on a lost volume still belongs to the
  user ids that owned it. If the volume ever comes back, those ids may be somebody
  else's by then, and the commands say so. What is left is said twice: in the question,
  and as a warning once the command has begun, because `--yes` skips the question. An
  account's `--leave-data` still ends what runs as its user (ACC-24), because the id is
  free afterwards. The ordinary `rm` and `account rm` name `--leave-data` when they are
  refused for want of storage. Being refused because the storage is there ends with exit
  code 1. Until the daemon has noticed that the storage went, a runner still counts as
  busy, and `rm --leave-data` asks for `--now`.
- **STO-36** The service manager is never asked to use the storage root: not as a service's
  working directory, not for what a service prints, and not for the program. On macOS,
  launchd does all of that before the program runs, so the permission of STO-33 does not
  cover it. A service that asks for it never starts, and nothing is in the runner's log.

## Checks

`fartlek storage status` and `fartlek doctor` run these and show each result with what
to do about it.

- **STO-30** Is the storage root available.
- **STO-31** Does its filesystem honour ownership.
- **STO-32** Will its volume mount at boot before anyone signs in. On macOS, an external
  volume does not unless the system is set to mount disks without a login. The check names
  the command that sets it,
  `sudo defaults write /Library/Preferences/SystemConfiguration/autodiskmount AutomountDisksWithoutUserLogin -bool true`,
  and says that it holds for every external disk of this Mac.
- **STO-33** Can the daemon, and can a runner's account, actually read and write it. On
  macOS the privacy system can refuse even root. When it does, the check says exactly
  which permission to grant and to what: Full Disk Access, to the installed program
  (DMN-13). Runners' services run that same program (D-014), so granting it once covers
  the daemon, every runner and what their jobs start. No shell needs it. The privacy
  system also refuses to show the marker, so an external storage root counts as
  unavailable without the permission. So choosing one (STO-10) and the check STO-30 say
  the same, and do not ask for a volume to be connected that is there.
- **STO-34** Is there less free space than a threshold, 20 GB by default. The threshold
  cannot be changed in the MVP.
- **STO-35** Is the volume encrypted in a way that needs unlocking by a person after a
  restart. For the Mac's own disk, the check names `sudo fdesetup authrestart`, which
  restarts the Mac and unlocks the disk by itself that once. For another disk, it says
  that a volume without encryption needs nobody.

In the MVP these checks report. They do not change system settings. A later version may
offer to fix what it safely can.

## Out of scope for the MVP

- More than one storage root, or a root per runner.
- Moving data between roots.
- Cleaning up workspaces and caches, and quotas.
- Network filesystems.

## To be checked

- Whether the permission of STO-33 outlives an upgrade. Spike S-2 did not try it. macOS
  should know a signed release by its signature, which stays the same. Checkpoint C-3.
- What happens at boot to an external volume that is encrypted, and whether macOS can be
  made to unlock it before anybody signs in. Until somebody knows, STO-35 advises against
  one.
