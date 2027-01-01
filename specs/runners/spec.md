# Runners

**Status:** accepted · **Capability:** `runners` · **API:** `fartlek.runners.v1`

A runner is one copy of GitHub's runner, registered with one repository or organisation,
running under one account, able to run one job at a time. This spec covers a runner's
whole life: installing, registering, running, stopping and removing it, and what Fartlek
records about its logs and jobs.

Facts about GitHub's runner that this spec leans on are in [upstream.md](upstream.md).

## What a runner is

| Field | Meaning |
|---|---|
| `name` | Unique on this machine. Lower-case letters, digits, `.`, `_` and `-`; starts with a letter or digit; at most 63 characters |
| `target` | A repository (`owner/name`) or an organisation (`name`) on github.com |
| `account` | The account it runs as ([accounts/spec.md](../accounts/spec.md)) |
| `labels` | Extra labels, on top of the ones GitHub's runner adds by itself |
| `group` | For an organisation: the runner group. Defaults to the organisation's default group |
| `gui` | Whether it has a desktop ([gui/spec.md](../gui/spec.md)). No unless asked for |
| `run` | Whether it should be running or stopped |
| `env` | Extra environment variables for its jobs |
| `pool` | The name it was expanded from, when it is one of several ([config/spec.md](../config/spec.md)) |

- **RUN-1** A runner's name is also its name on GitHub. Two runners on one machine never
  share a name, whatever their targets.
- **RUN-2** A runner's `name`, `target`, `account`, `group` and `gui` never change after it is
  created. Changing one means removing the runner and adding it again, and
  `fartlek apply` says so before it does it.
- **RUN-3** `labels`, `env` and `run` can change at any time. A change to `env` takes
  effect the next time the runner starts. That is the next time Fartlek starts it: after
  a stop, on a restart, on a repair, or when the reconciler makes its service again. A
  runner that dies and is started again by the service manager keeps what it had.
  A change to `labels` goes to GitHub first and then into the record, after the daemon
  has said that it would record it. If it stops halfway, GitHub has the new labels and
  the record the old ones; the message says so, and the same command puts it right. A
  runner that GitHub does not list gets its labels in the record, with a warning that
  GitHub gets them at the next repair. Two changes to one runner's `env` that are made
  at the same moment both hold: neither undoes the other.
- **RUN-4** A label contains no comma and no whitespace. An `env` name is letters, digits
  and `_`, and does not start with `ACTIONS_`, `GITHUB_` or `RUNNER_`, which belong to
  GitHub's runner.

## States

A runner is in exactly one state.

| State | Meaning |
|---|---|
| `installing` | Its package is being fetched or unpacked |
| `registering` | It is being registered with GitHub |
| `stopped` | Registered, and meant to be stopped |
| `starting` | Its service is starting and has not yet reported that it is listening |
| `idle` | Listening for jobs |
| `busy` | Running a job |
| `draining` | Running a job, and will stop when it ends |
| `blocked` | Meant to be running, but something outside the runner prevents it. The reason is one of: `storage-unavailable`, `account-missing`, `session-required` |
| `failed` | An operation on it failed, or its service keeps dying. The reason and what to do next are recorded |
| `removing` | Being removed |

- **RUN-5** Every state a runner can be in has a way out that a person can take with one
  command, and `fartlek status <name>` names that command. For a blocked runner it is
  `fartlek stop`, and `status` also says what will clear the block by itself.

A failed runner's reason is one of `installation-failed`, `registration-refused`,
`registration-interrupted`, `registration-lost` and `keeps-dying`. The way out is
`fartlek start` for one that keeps dying and `fartlek repair` for the others.
- **RUN-6** `blocked` is never an error. A blocked runner starts by itself as soon as the
  reason clears.

The lifecycle is modelled in TLA+ in [lifecycle.tla](lifecycle.tla), explained in
[lifecycle.md](lifecycle.md). The model checks that a runner never has two services; that
a removed runner has no service, directory or local registration; that a registration is
left on GitHub only when the person was told so; that a runner something else registered
under the same name is never removed unless the person asked for the name; and that a
person who keeps trying to remove a runner succeeds, whatever was interrupted. RUN-26 to
RUN-28, RUN-44, RUN-45, RUN-68 and RUN-94 to RUN-97 came out of the model or out of
building against it. [lifecycle.md](lifecycle.md) says which rule the model needs and
why.

## Installing

- **RUN-10** Fartlek installs the newest released version of GitHub's runner for this
  machine's operating system and processor. The newest version is looked up at most once
  an hour while the daemon runs. A daemon that has just started looks it up anew. A
  runner may instead be pinned to a version.
- **RUN-11** A package is used only if its SHA-256 matches the one GitHub published for
  that asset. A mismatch, or no published checksum, is a hard failure: the file is
  deleted and nothing is unpacked. The published checksum is the one in the release's
  notes. If the release also reports a digest for the asset, the two must agree.
- **RUN-12** A verified package is kept in the storage root's cache and reused by every
  runner on that version. Two runners installing at once download it once.
- **RUN-13** The cache keeps the two newest versions and deletes the rest. A version that
  is no longer one of the two newest while a runner is being installed from it is
  deleted once that is done.
- **RUN-14** A package is unpacked into the runner's directory by a process running as
  the runner's account, never as root. The directory is owned by that account and no
  other account can read it.
- **RUN-15** The daemon needs no GitHub credential to install. It reads only public
  release information.

## Registering

- **RUN-20** Registration uses a registration token that the client obtained from GitHub
  and passed to the daemon for this one operation (D-007).
- **RUN-21** The runner's configuration script runs as the runner's account, unattended,
  with every input given through the environment. The token never appears in a command
  line, a log, the store or an error message.
- **RUN-22** If GitHub already has a runner with that name for that target, registration
  fails and says so. `--replace` takes the name over.
- **RUN-23** If registration fails, what was unpacked is removed and the runner's record
  shows `failed` with GitHub's reason. Nothing is left registered.
- **RUN-24** The runner is registered to update itself, as GitHub's runner does by
  default. Fartlek does not manage runner versions after installation in the MVP.
- ~~**RUN-25** If the daemon dies while a runner is being registered, it cannot know whether
  GitHub registered it. The runner is marked `failed` with the reason
  `registration-interrupted` and its directory is kept. `fartlek repair` registers it
  again and takes the name over. `fartlek rm` removes it, including whatever GitHub holds
  (RUN-67).~~
  Replaced by RUN-27 and RUN-28. Taking the name over without looking could remove a
  runner that another machine had registered under it in the meantime.
- **RUN-26** Every registration carries the runner's mark: a label made of `fartlek-` and
  16 lower-case hexadecimal digits. The mark is chosen at random when the runner is
  created, kept in its record, shown by `status`, and never changed. It is how Fartlek
  tells a registration it made from one that something else made under the same name. A
  person's own labels never start with `fartlek-`, in capital or small letters, because
  GitHub does not tell them apart.
- **RUN-27** If the daemon dies while a runner is being registered, or cannot tell for any
  other reason how the registration ended, it cannot know whether GitHub registered it. The runner is marked `failed` with the reason
  `registration-interrupted` and its directory is kept. `fartlek repair` and `fartlek rm`
  find out from GitHub what became of the registration (RUN-28, RUN-96).
- **RUN-28** Before a runner is registered again, the client looks at what GitHub lists
  under the runner's name for its target. A registration that carries the runner's mark
  is the runner's own earlier one, and the client removes it through GitHub's API first.
  One that does not carry the mark was made by something else, and the repair is refused
  unless `--replace` is given. GitHub's runner is told to replace an existing
  registration only when the person gave `--replace`.
- **RUN-29** Before a runner is registered again, everything in its directory is deleted
  and its package is unpacked anew. The script that is handed the token is then the one
  from the verified package, not one a job may have changed.

## Running

- **RUN-30** Each runner is one service of the operating system's service manager,
  running as the runner's account (D-008). One with a desktop is in the user's session
  instead (GUI-10). On macOS its label is
  `tech.nickjones.fartlek.runner.<name>`, and it is in launchd's system domain and names
  its user: a user who has never signed in can have a service nowhere else
  ([S-1](../spikes/S-1/findings.md)). A stopped runner has no service.
- **RUN-31** The service runs the shim: `fartlek shim <name>`. The shim starts GitHub's
  runner as its child, passes signals on to it, and exits when it exits, with the same
  code. The shim never runs as root and refuses to start if it is. Asked to stop, it
  interrupts its whole process group, not only GitHub's runner. A program that a job
  started in a session of its own is not reached, and goes on running after the runner
  has stopped. The shim starts GitHub's runner in the runner's directory. It is not the
  service manager that goes there (STO-27).
- **RUN-32** A runner that should be running starts at boot, without anyone signing in.
  With FileVault on, a Mac that lost power does not start macOS until somebody unlocks
  it, and no runner starts before that. The documentation says so.
- **RUN-33** A runner starts with a clean environment built by Fartlek: `HOME`, `USER`,
  `LOGNAME`, `SHELL`, `TMPDIR`, `LANG`, a `PATH`, and the runner's `env`. Nothing leaks in
  from the daemon's or the calling person's environment.
- **RUN-34** The default `PATH` on macOS is
  `/opt/homebrew/bin:/opt/homebrew/sbin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin`.
  An account may set its own ([accounts/spec.md](../accounts/spec.md), ACC-30).
- **RUN-35** When the runner's process dies unexpectedly, the service manager starts it
  again, waiting at least 10 seconds between attempts. After 5 deaths within 10 minutes
  the daemon stops the service and marks the runner `failed`. It dies unexpectedly
  whenever it ends while the runner should be running, whatever its exit code: GitHub's
  `run.sh` ends with success even when its listener failed. The count starts again when
  the daemon does.
- **RUN-36** A runner whose storage is unavailable, or whose account no longer exists, is
  not started. It is `blocked` with the reason. `fartlek start` for such a runner
  succeeds and leaves it blocked.

## Reconciling

- **RUN-40** The daemon continuously compares what the store says with what the service
  manager and the filesystem report, and corrects the difference: a runner that should be
  running and is not gets started; a service with no runner behind it is removed. It
  looks when it starts and every 5 seconds after that. A runner that is being added or
  removed is left to the operation that is doing so.
- **RUN-41** Reconciling never registers or deregisters anything with GitHub. It has no
  credential to do so (D-007).
- **RUN-42** A runner whose local registration files are missing or rejected by GitHub is
  marked `failed` with the reason `registration-lost`. The way out is
  `fartlek repair <name>`, which registers it again with a fresh token.
- **RUN-43** The daemon touches only services whose label starts with its own prefix and
  only directories under its storage root. It never changes a runner that Fartlek did
  not create.
- **RUN-44** Every step of an operation looks before it acts: it finds out what is
  already there and does only what is missing. A step can therefore be run again after
  the daemon dies, whether or not it took effect the first time.
- **RUN-45** Reconciling a runner counts as an operation on it (DMN-41). The reconciler
  never acts on a runner while another operation on it is in progress.
- **RUN-46** A directory among the runners' directories that belongs to no runner is
  never deleted by the daemon. There may be somebody's work in it. Each time the daemon
  starts, it reports such a directory once in its log if the directory's name could be
  a runner's. `fartlek doctor` lists every one. Only
  directories count, as for the reconciler: a link or a file is none. The finding names
  no command, because somebody has to look first.
- **RUN-49** `fartlek repair` also takes a runner that has not failed when its directory
  was given to a different user id than its account's user has now (ACC-45). Nothing
  else brings such a runner back. A busy one is refused unless `--now` is given. With
  `--now` the runner is stopped, repaired and started again.
- **RUN-48** `fartlek add` refuses a name whose directory is already there and belongs to
  no runner. It says where the directory is, and to move or delete it first. Otherwise
  the new runner would take the directory over, and removing that runner would delete
  what was in it. Anything in the directory's place counts: a file, a link, an empty
  directory. The command ends with exit code 2, as for a name another runner has. A
  default name is refused in the same way; `add` does not go on to the next number.
- **RUN-47** The reconciler does not look inside a runner's directory. A runner whose
  local registration is gone is started like any other. GitHub's runner then says what
  is missing and ends, and RUN-42 applies.

## Stopping and restarting

- **RUN-50** `stop` waits for the current job to finish and then stops the runner. While
  it waits the runner is `draining`. `--now` stops it at once and the job is cancelled.
- **RUN-51** A drain has a time limit, 6 hours by default. When it passes, the runner is
  left running and the stop is reported as timed out. `--now` is the way to force it.
  A command that was stopping one runner and timed out ends with exit code 7; CLI-15
  says how a command for several ends. A drain goes on across a restart of the daemon
  and keeps its limit. It cannot be taken back, only replaced by `--now`
  (DMN-45).
- **RUN-52** There is no way to tell GitHub to stop sending jobs to a registered runner,
  so a new job can arrive in the instant between one job ending and the runner stopping.
  When that happens the runner goes on draining. A job that arrives in the very moment
  the runner stops can still be cancelled.
- **RUN-53** Stopping asks the runner to stop and gives it 30 seconds before the service
  manager kills it. launchd kills only the service's own process, so Fartlek then kills
  what is left of its process group. The stop has ended when the process is gone, which
  is later than when launchd says that it has taken the request.
- **RUN-54** `restart` is `stop` followed by `start`, with the same choice of waiting or
  not.

## Removing

- ~~**RUN-60** Removing a runner stops it, removes its registration from GitHub, deletes its
  service, deletes its directory, and deletes its record, in that order.~~
  Replaced by RUN-94. The registration now goes first, because the client removes it and
  the daemon does the rest.
- ~~**RUN-61** Deregistration uses a removal token the client passed in, under the same
  rules as RUN-20 and RUN-21.~~
  Replaced by RUN-95. The token was handed to a script in the runner's directory, which a
  job can change. A removal token removes any runner of its repository or organisation.
- **RUN-62** If GitHub no longer knows the runner, removal carries on.
- **RUN-63** If GitHub cannot be reached, removal stops before anything is deleted and
  the runner is left as it was. `--local` removes everything on this machine anyway and
  prints the registration it left behind on GitHub. `--local` asks GitHub nothing, so it
  cannot know what is there. It names the target, the runner's name and the mark to look
  for.
- **RUN-64** A runner's directory is deleted by a process running as the runner's
  account. Root then removes only the empty directory itself. Root never follows a path
  inside a directory that a job could write to.
- **RUN-65** Removing a runner that is busy is refused unless `--now` is given. With
  `--now` the command waits until the runner has stopped, whatever it was told about
  waiting, because the registration is removed after that (RUN-94).
- **RUN-66** Removal can be run again after any failure and picks up where it stopped.
  `doctor` reports a removal that has been going for 10 minutes as one that stopped.
- ~~**RUN-67** The runner's own removal script can deregister it only while the runner's
  directory holds its local registration. When it does not, and GitHub still lists the
  runner, the client removes the registration through GitHub's API, finding it by name,
  before it asks the daemon to remove the rest.~~
  Replaced by RUN-95 and RUN-96. The API is now the only way, and a name alone is not
  enough to know whose registration it is.
- **RUN-68** A runner's record counts its registrations, and `status` reports the count.
  A removal request says which registration it was based on. If the runner has been
  registered again since the client looked, the daemon refuses and the client looks
  again.
- ~~**RUN-69** Until a removal has dealt with the registration, it changes nothing that
  cannot be put back: the runner is stopped, and if the removal gives up, the reconciler
  starts it again. Once the registration is dealt with, the removal cannot go back, and
  the runner shows `removing` until it is gone.~~
  Replaced by RUN-97.
- **RUN-94** Removing a runner removes its registration from GitHub, stops it and deletes
  its service, deletes its directory and its log, and deletes its record, in that order.
  A busy runner that is removed with `--now` is stopped before its registration is
  removed.
- **RUN-95** The client removes the registration through GitHub's API, as the person
  running the command, before it asks the daemon to remove the rest. The daemon never
  runs the removal script of GitHub's runner and is never given a token to remove a
  runner.
- **RUN-96** The client finds the registration by the runner's name and its mark
  (RUN-26). A runner that GitHub lists under the name without the mark was registered by
  something else. Removing a runner never removes it: `rm` says that it is there and that
  it was left alone. Only `--replace` takes a name from it (RUN-22, RUN-28).
- **RUN-97** Removing the registration is the point after which a removal cannot go back.
  Before it, nothing has changed, except that a busy runner removed with `--now` has been
  stopped, which `fartlek start` puts back. After it, running `fartlek rm` again finishes
  the removal, whatever interrupted it. Once the daemon has accepted a removal, the
  runner shows `removing` until it is gone.
- **RUN-98** A runner's record keeps the numeric user id that its directory was given to
  when the runner was created or last repaired. The directory is deleted by a process
  running under that id (RUN-64), whether or not a user with that id still exists. A
  runner can therefore be removed after its account's user has been deleted. That
  process belongs to no group but the system's group for nobody, and never runs under
  the id 0.

## Logs

- **RUN-70** The shim's output is captured to a log file per runner under the storage
  root. Files rotate at 10 MB and the 5 newest are kept. What the service manager
  captures from the shim itself, which is only why it could not write that log, goes to
  `services/<runner>.log` in the state directory (STO-27). It begins again with every
  start, and is deleted when the runner is removed.
- **RUN-71** `fartlek logs <name>` prints a runner's log; `--follow` keeps printing as it
  grows; `--since` and `--lines` choose where to start. The API streams the same thing.
  Several runners can be named (CLI-30). Each line then begins with its runner's name.
  Without `--follow` one log comes after the other; with it a line is printed once it is
  whole.
- **RUN-72** Log lines are shown as written. Fartlek adds nothing to them but, on
  request, the runner's name.
- **RUN-73** The runner's own diagnostic logs stay where the runner writes them. Fartlek
  does not parse them.
- **RUN-74** A log's directory belongs to root. The runner's log files in it belong to
  the runner's account, which writes them. The same holds for what RUN-70 keeps in the
  state directory, because launchd opens that with no more rights than the account has. A job can therefore put anything into the logs
  of its own account's runners, and nothing into another account's.
- **RUN-75** `--since` goes by the time Fartlek received a line, not by a time printed in
  it.
- **RUN-76** On a terminal and with `--json`, whatever could take over the terminal of
  whoever reads a log is shown escaped: control characters, and characters that reverse
  the order of text. On a terminal a tab stays a tab, and a carriage return at the end
  of a line is left out. Into a pipe the bytes go as they were written.
- **RUN-77** A follower that reads more slowly than the runner prints is told that it
  missed lines, and goes on from there. It is not disconnected.

## Jobs

- **RUN-80** The daemon reads each runner's output for the lines that announce a job
  starting and ending ([upstream.md](upstream.md)). From them it keeps a history: the
  runner, the job's name, when it started, when it ended and its result. A job whose end
  was never announced, or whose runner's process ended first, has the result `unknown`.
- **RUN-81** A runner is `busy` between a start line and its end line, and `idle` after
  it reports that it is listening. The next start line, and a line that says it is
  listening, also end the job before them.
- **RUN-82** A line Fartlek does not recognise is ignored. If the format changes and no
  job lines are recognised, runners still work; they show `idle` while running jobs, and
  history stops. `fartlek doctor` notices a runner that has produced output but no
  recognised lines. It waits 2 minutes after a start, because every runner prints
  something unknown before its first known line. If only the lines about jobs change, and
  the one that says it is listening does not, nothing notices.
- **RUN-99** The daemon can miss part of what a runner printed: the output was rotated
  away while no daemon ran, or it cannot be read. Then it does not know whether a job is
  running, and it does not guess. From the gap until the runner prints a start line, an
  end line or the line that says it is listening, the runner is shown as `busy` with no
  job named. `stop` waits for it (RUN-50), removing it is refused without `--now`
  (RUN-65), and a drain waits. `status` says that part of its output was missed, since
  when, and that `--now` ends whatever it is doing. The history gets no job that nobody
  heard start. This takes nothing from RUN-81: it says what holds when not all of
  RUN-81's lines were heard. No state is added: `busy` and `draining` have a job that may be
  unknown, and a runner in `starting` becomes `busy` in the same way. "Since when" is
  when the daemon found the gap. A job that was known before the gap is not named while
  nobody knows, and stays open in the history, so that its end line still gives its
  result. A log that can be read again and lacks nothing had no gap, for the daemon that
  saw the read fail; the next daemon cannot know that, and waits for the runner to say
  something. `ls` shows a dash for the job.
- **RUN-83** Job history is kept for 90 days. At most 100,000 jobs are kept for one
  runner. History stays when its runner is removed. `fartlek jobs <name>` shows it for a
  runner that is gone too, and ends with 6 only for a name that has neither a runner nor
  a history.
- **RUN-84** History is what the runner said, not what GitHub says. Fartlek does not ask
  GitHub about jobs in the MVP.

## Several runners

- **RUN-90** Any number of runners can exist. Each is independent: its own directory,
  service, log and state.
- **RUN-91** Several runners may share a target and an account. Several runners for one
  target is how one repository gets more than one job at a time.
  Runners added together with a count are a pool. A pool is nothing but its name in its
  runners' records: each runner is called by the pool's name, `-` and a number, and the
  pool is there as long as one of them is. No runner has the name of a pool and no pool
  that of a runner, or `rm web` could mean either. The daemon lets a runner be added to a
  pool that is there, which is how `apply` makes one larger; `add --count` refuses a name
  whose runners exist. Without `--name` a pool gets the first name of which nothing is
  taken, here or on GitHub.
- **RUN-92** Operations on different runners run at the same time, at most 4 at once by
  default.
  Only operations on runners count: creating an account does not wait for them. One that
  waits for its place shows its first step as in progress. A stop that waits for a job to
  end holds no place while it waits, because it can wait for hours. `stop --now` does not
  wait for a place either: stopping at once must never queue behind four installations.
  A command that adds or repairs more runners than there are places begins the next one
  only when one is done, so that no registration token waits for a place (GH-23). With
  `--no-wait` nobody can wait, so all of them begin and the last tokens are held a little
  longer. What the command prints is in the order of the names, whichever runner is done
  first.
- **RUN-93** Listing runners warns when more runners should be running than the machine
  has processor cores.

## Out of scope for the MVP

- Ephemeral and just-in-time runners, and scale sets (D-009).
- Pausing on a schedule or on battery power.
- Cleaning up workspaces and caches.
- Managing runner versions after installation.
- Asking GitHub for a runner's status or its jobs.
- GitHub Enterprise Server and other hosts.

## To be checked

- Whether a job can run a Homebrew tool. Checkpoint C-1, which showed already that a
  runner's service starts after a restart of the Mac without its user signing in, and that
  a job can build with Xcode and pass a UI test in the iOS simulator.
- Whether jobs need more open files than the 256 that launchd allows a service.
  Checkpoint C-1.
- GitHub's runner does not print an end line for every job. Until the next job or a
  restart such a runner looks busy, and a polite stop waits out its limit. Whether the
  shim can tell that the listener has no job running, as a second signal, is not known.
  F-016b left it open, and no item has it now.
