# Accounts

**Status:** accepted · **Capability:** `accounts` · **API:** `fartlek.accounts.v1`

An account is the operating-system user a runner's jobs run as. Running jobs under an
account of their own is how Fartlek keeps a workflow away from the files, credentials and
desktop of the person who owns the machine.

## What an account is

| Field | Meaning |
|---|---|
| `name` | Fartlek's name for it, used by runners. Unique on this machine |
| `kind` | `managed` or `existing` |
| `user` | The operating-system user name |
| `path` | The `PATH` its runners start with. Optional |

- **ACC-1** A **managed** account is created by Fartlek and belongs to it. It is hidden
  from the login window, has no password and cannot sign in. Fartlek deletes it when
  asked.
- **ACC-2** An **existing** account is an operating-system user somebody else created.
  Fartlek uses it and never changes or deletes it: not its password, not its groups, not
  its home.
- **ACC-3** Every runner names one account. Several runners can share an account.
  Runners that should not see each other's files use different accounts.
- **ACC-4** There is no way to run a runner without an account, and no default that
  silently uses the calling person's own user. When exactly one account exists, a runner
  added without `--account` uses it. With none or several, `add` says which to name.
- **ACC-5** One operating-system user is at most one account, whatever name it is adopted
  under. Two names for one user id are one user.

## Rules for every account

- **ACC-10** An account is never root.
- **ACC-11** An account that has administrator rights (on macOS, membership of `admin`;
  on Linux, of `sudo` or `wheel`) is refused, unless the person passes
  `--allow-admin`. Using it anyway prints a warning every time its runners are listed.
  On macOS the administrators' group is also the daemon's control group, so ACC-12
  refuses every administrator there, and `--allow-admin` has an effect on Linux only.
- **ACC-12** An account that is in the daemon's control group is refused, with no
  override. A job running as it could control the daemon.
- **ACC-13** The operating-system user must exist when a runner starts. If it has
  disappeared, its runners are `blocked` with `account-missing`. The daemon looks when a
  runner starts and every 30 seconds.
- **ACC-14** An account cannot be removed while a runner uses it.

## Managed accounts

- **ACC-20** `fartlek account create <name>` creates a managed account. With no accounts
  at all, `fartlek setup` offers to create one named `ci`.
- **ACC-21** The operating-system user is named `_fartlek-<name>`. If a user of that name
  already exists and Fartlek did not create it, creation fails; Fartlek never adopts a
  user by accident. When it creates or deletes a user, Fartlek goes by a mark it gave
  the user, not by the name. What it runs as the account goes by the user's name: if
  somebody deletes the user and makes another by that name, runners start as that one,
  and `doctor` reports it (ACC-45). `doctor` tells by the user id. A user that was made
  again with the same id is not reported: it owns the files the old one owned, so nothing
  new is open to it.
- **ACC-22** The user has no administrator rights, is put in no group beyond its own
  primary group, and cannot use `sudo`. macOS counts every user as a member of a few
  groups of its own, such as `everyone` and `localaccounts`, and Fartlek leaves that as it
  is.
- **ACC-23** Its home directory is under the storage root
  ([storage/spec.md](../storage/spec.md), STO-3), so everything its jobs cache lands on
  the storage volume. Only the account can read its home.
- **ACC-24** `fartlek account rm <name>` deletes a managed account: the operating-system
  user and its home. It asks first, and shows how much data will go. While the account's
  user is there, whatever still runs under its id is ended first, by a program running
  under that id and never by root: a job can leave something running (RUN-31). Only a
  user that carries Fartlek's mark has what it runs ended. The home is deleted before
  the user, so that Fartlek never frees the id while files in the home still belong to
  it. If the user was deleted behind Fartlek's back, nothing is ended, and the id may
  already be somebody else's.
- **ACC-25** Creating or deleting an account that is half-created or half-deleted finishes
  the job. Running the command again is always safe. Nothing is undone when a step
  fails: the record says how far it came. `create` finishes an account that is half
  created, and `rm` deletes what there is. For an account that is half deleted, `create`
  deletes the rest and makes a new, empty account, which has nothing of the old one,
  its `path` included. If somebody else has the user id by now, an account that is half
  created can only be finished by `rm`. One that is half deleted can still be finished by
  `create`, because the new account gets a user id of its own. It keeps the old
  account's mark, which nobody sees.

## Existing accounts

- **ACC-26** `fartlek account adopt <name> --user <user>` records an existing user as an
  account, after checking ACC-10 to ACC-12.
- **ACC-27** Removing an existing account removes only Fartlek's record of it.
- **ACC-28** An existing account keeps its own home. Fartlek warns when that home is not
  on the storage volume, because job caches will then fill another disk. It warns when
  the account is adopted, and it is a finding for as long as a runner uses the account.

An existing account is the way to give jobs a desktop session
([gui/spec.md](../gui/spec.md)): only a user who can sign in can have one.

## Environment

- **ACC-30** Runners start with the account's `path` if it has one, and the default
  otherwise ([runners/spec.md](../runners/spec.md), RUN-34). A `path` is whole directory
  paths with `:` between them. A runner's own `PATH` in its `env` wins over its
  account's. A changed `path` applies the next time Fartlek starts a runner, as a
  changed `env` does (RUN-3).
- **ACC-31** Fartlek does not read the account's shell profile to build a runner's
  environment. What a runner starts with is exactly what the specs say, so it is the same
  on every start. That holds for what Fartlek passes on. GitHub's runner also reads a
  file named `.env` in its own directory at every start
  ([upstream.md](../runners/upstream.md)). A line in it sets a variable, in place of
  what Fartlek passed on, `PATH` included, and a line without a value takes the variable
  away. A job can write that file for its own runner and for every runner that shares
  its account, so it can change the environment of their later jobs. Nothing in ACC-30
  holds against that.

## What isolation means, and what it does not

- **ACC-40** A job cannot read or write another account's runner directories or home, or
  the daemon's state.
- **ACC-41** A job cannot reach the daemon's socket.
- **ACC-42** A job cannot become root or another user through anything Fartlek set up.
- **ACC-43** `fartlek doctor` reports anything on the machine that weakens these, where it
  can tell: a world-readable home belonging to an administrator, a runner account with
  administrator rights, a storage volume that ignores ownership.
- **ACC-44** Runners that share an account are not kept apart at all. `fartlek add` says
  so when the account it is given already has a runner for a different target, and
  `fartlek doctor` reports every account whose runners have different targets.
- **ACC-45** `fartlek doctor` reports a runner whose directory was given to a different
  user id than its account's user has now, which happens when a user is deleted and made
  again. Such a runner cannot enter its own directory and keeps dying. The finding says
  to run `fartlek repair`, which makes the directory anew.
- **ACC-46** `fartlek doctor` reports two accounts whose users have come to have the same
  user id since they were adopted. ACC-5 looks only when an account is adopted.
- **ACC-47** What a finding or a warning about accounts says to do can be done. A managed
  account has no desktop (GUI-3), so nobody is told to move a runner with a desktop to one
  as it is. For such a runner there are two ways, and both are said. If its jobs need no
  desktop, it is removed and added again without one, under a managed account. If they do,
  it goes to an account of its own that stands for another user of this Mac, who has to be
  signed in too. It is also said which jobs need a desktop: UI tests of Mac apps do, and
  builds and tests in the iOS simulator do not. Where an account has runners of both kinds,
  it is said which of them have a desktop.

## Accepting a warning

Sharing an account and a home on another disk can both be what the person wants. They can
say so once, and are then left alone until it is about something else.

- **ACC-48** A person can accept what ACC-28 or ACC-44 finds about an account. Nothing else
  can be accepted: every other finding is about something that does not work, or that takes
  from a runner the separation it was given. What could not be checked cannot be accepted
  either.
- **ACC-49** What was accepted needs nobody. `doctor` exits as if it were not there,
  `status` and the TUI do not count it, and nothing is amber because of it. It is never
  hidden: `doctor` still shows it, apart from what needs somebody, with who accepted it,
  when, and how to take that back.
- **ACC-50** Accepting covers what the person saw and no more. For ACC-44 that is the
  targets that share the account. For ACC-28 it is the home. When another target joins, or
  the home is another one, the finding needs somebody again. With fewer targets it stays
  accepted. If that changed between looking and accepting, nothing is accepted, and the
  person is told to look again.
- **ACC-51** The daemon keeps what was accepted, for everybody who manages this machine and
  across restarts. It is forgotten when it is taken back and when the account is removed.
  It is not in `fartlek.toml`. `add` and `adopt` warn as before, because they are about
  something that is new.

Runners that share an account trust each other completely. A job on one can read and
change the other's directory, can interfere with its processes, and can read the token
the other is handed while it is being registered. With that token it could register
runners of its own for the other's repository or organisation. An account shared by
runners of one repository gives a job nothing it did not have. An account shared by
runners of different repositories, or of a repository and an organisation, lets a job
from one reach the other. Different accounts are the way to keep them apart (ACC-3).

A job can also make its own runner, and any other that shares its account, look busy or
idle, write their job history and end a polite stop early, because the account writes
their logs (RUN-74) and Fartlek learns what a runner is doing from its log (RUN-80). It
cannot do that to a runner under another account.

A job can leave programs running after it has ended, and after its runner has stopped
(RUN-31). They go on running as the account.

Files that a job wrote outside its account's home, in a shared temporary directory for
example, stay when the account is deleted. They belong to whoever is given its user id
next.

A separate account is a separation of files and rights. It is not a sandbox or a virtual
machine. Jobs share the machine's network, processor and memory, can see which processes
are running, and can read anything the machine leaves world-readable. Fartlek does not
make it safe to run workflows from people you do not trust. The documentation says this
plainly and points to GitHub's own advice on self-hosted runners and public repositories.

## Out of scope for the MVP

- An account per job, or wiping an account between jobs.
- Containers, virtual machines and sandboxes.
- Limits on processor, memory or disk per account.

## To be checked

- Whether a hidden user is kept out of the login window, and whether anything in macOS
  objects to one over time. Fartlek makes and deletes such users, but nobody has looked after
  a restart ([S-1](../spikes/S-1/findings.md)). Checkpoint C-2.
- Whether such a user's home on an external volume gives trouble when the volume is absent as
  the Mac starts. On GitHub's Mac, with a disk image, creating the user and its home there
  worked ([S-2](../spikes/S-2/findings.md)). Checkpoint C-3.
- Whether a real workflow passes as such a user on the Mac mini. On GitHub's Mac a UI test in the
  iOS simulator did ([C-2](../evidence/C-2.md)). There is no login keychain, but a job can make
  a keychain and sign with it (S-1). Checkpoint C-2.
- Whether a home on macOS can be read by other users through the group `staff`. ACC-43
  looks for homes that every user can read, and would miss that.
- Whether a user id can be kept from ever being given out again, so that what an account
  left outside its home never passes to another user.
