# Daemon

**Status:** draft for review · **Capability:** `daemon` · **API:** `fartlek.daemon.v1`

The daemon is the one process that owns Fartlek's state and does Fartlek's work. This spec
covers the process itself, its socket, the rules every API call follows, and the store.

## The process

- **DMN-1** The daemon is started with `fartlek daemon run`. It stays in the foreground,
  logs to standard error, and exits cleanly on SIGTERM or SIGINT, giving calls in
  progress 5 seconds to finish.
- **DMN-2** In normal use it runs as root, started by the operating system at boot.
  `fartlek daemon install` registers it as a system service and `fartlek daemon uninstall`
  removes it. On macOS the service's label is `tech.nickjones.fartlek.daemon`.
- **DMN-3** Started without root, the daemon refuses to run and says why, unless it is in
  simulation mode.
- **DMN-4** In simulation mode (`fartlek daemon run --simulate`) it uses the fake platform
  and the fake GitHub, keeps everything under one directory it is given, needs no
  privileges and never touches a real account, service or volume. The libraries it is
  built on may read what the operating system says about itself and about what the
  process may use (shared libraries, limits, the number of processors, random numbers).
  They only read it, and it says nothing about the machine's people or their files.
- **DMN-5** Only one daemon runs per machine. A second one finds the first, reports it
  and exits with a failure.
- **DMN-6** Stopping the daemon does not stop any runner. Runners are services of the
  operating system (D-008).
- **DMN-7** On start the daemon reconciles: it compares what the store says should exist
  with what the operating system reports, and repairs the difference
  ([runners/spec.md](../runners/spec.md), RUN-40 onwards). It answers callers while it
  does so.
- **DMN-8** `fartlek daemon run --simulate --dir <directory>` keeps the simulated machine
  in that directory, and a later simulated daemon given the same directory finds its
  store, its runners and their files as they were left. What the fake GitHub held is not
  kept: after a restart it lists none of the machine's runners. Neither are changes made
  to pretend users through the simulation-only API. Its runners go on running after the daemon stops, as real ones do
  (DMN-6), until the directory is deleted: deleting it is how a person cleans up. Without
  `--dir` the daemon makes a temporary directory, prints it and the `FARTLEK_SOCKET` to
  use, and deletes it when it stops. A simulated daemon that is killed outright leaves
  its temporary directory behind.
- **DMN-9** A simulated machine starts with six pretend runners, so that there is
  something to look at. `--empty` starts a new one with no runners and no accounts, and
  does nothing to a machine that is already there. The fake GitHub listens on a Unix
  socket beside the daemon's. A client learns where from the simulation-only API, and
  asks only a daemon that says it is simulated, so DMN-25 holds unchanged for a real
  one.

## Where things live

| Thing | macOS | Linux |
|---|---|---|
| State directory (store, daemon settings) | `/var/db/fartlek` | `/var/lib/fartlek` |
| Socket | `/var/run/fartlek/daemon.sock` | `/run/fartlek/daemon.sock` |
| Daemon log | `/var/log/fartlek/daemon.log` | the journal |
| Default storage root | `<state directory>/data` | the same |

- ~~**DMN-10** The state directory is owned by root and readable only by root.~~
  Replaced by DMN-12. Read strictly, it would lock a runner's account out of the default
  storage root, which is inside the state directory (STO-1).
- **DMN-11** These paths come from the platform seam's `Layout`. Nothing else in the code
  spells them out.
- **DMN-12** The state directory is owned by root with mode `0755`. Only root can create
  anything in it, and every file directly in it, the store included, is readable only by
  root. Other users can see the names of what is in it and pass through to the default
  storage root. Its directory `services` belongs to root with mode `0711`, and holds what
  the service manager captures from each runner's service (RUN-70, RUN-74). GitHub's
  runner refuses to start unless it can list every directory above
  its own ([upstream.md](../runners/upstream.md)).
- **DMN-13** The daemon's service runs a copy of `fartlek` that `daemon install` makes in
  a place only root can change (D-014). The place comes from `Layout` and is the same
  however Fartlek was installed. Installing again replaces the copy and restarts the
  daemon, also when the program is the same. `daemon uninstall` deletes it. Runners'
  services run the shim from that copy. The copy is written under another name and
  given its own name only when it is whole, so that no service ever runs half a program.
- **DMN-14** `daemon uninstall` refuses while any runner has a service, and names the
  runners to stop or remove first. A runner's service runs the shim from the installed
  copy, so once the copy is gone it could not start again, and nothing would be left to
  look after it. Stopped runners stay in the store, and `uninstall` says so. It looks
  for runners' services once more after the daemon has stopped and before it deletes
  the copy, because an operation that was in progress could have made one meanwhile. If
  it finds one then, it deletes nothing. The daemon is left stopped and installed, and
  the message says to start it again, stop the runner and run `uninstall` once more.
- **DMN-15** When `daemon uninstall` has deleted the service and the copy, it deletes the
  state directory too, if nothing of anyone's is left in it: the store has no runner and
  no account, and the default storage root holds nothing but what Fartlek keeps there for
  every runner, its marker and the packages it downloaded. Then nothing of Fartlek is left
  on the machine (CLI-55, REL-15). If something is left, the state directory stays, and
  `uninstall` says what is in it and names the command that removes each thing. The same
  holds for a storage root that is somewhere else: what Fartlek itself wrote there goes,
  and the directory that the person chose stays, empty. When that storage is not there,
  `uninstall` says where it was. It never deletes, as root, inside a directory that a
  runner's account could write to.

## The socket

- ~~**DMN-20** The daemon listens on a Unix domain socket and nowhere else. It opens no
  network port.~~ Replaced by DMN-25 (D-023).
- **DMN-25** The daemon serves its API on a Unix domain socket and nowhere else. It opens no
  network port, except the one for metrics when somebody has turned that on
  ([metrics/spec.md](../metrics/spec.md), MET-1).
- **DMN-21** The socket belongs to root and the control group, with mode `0660`. The
  control group is `admin` on macOS and `fartlek` on Linux.
- **DMN-22** For every connection the daemon reads the caller's user id from the socket's
  peer credentials. It serves the caller only if it is root or a member of the control
  group. Anyone else gets `PERMISSION_DENIED` and nothing more. Membership is looked up
  again for every call, so someone taken out of the group loses access at once.
- **DMN-23** The caller's user id and name are recorded with every change it makes.
- **DMN-24** A stale socket left by a daemon that died is replaced. A socket held by a
  live daemon is not (DMN-5).

Why the group matters: whoever can call the API can run code as a runner account and
create accounts. That is administrator power, so only administrators hold it. A runner's
account must never be in the control group ([accounts/spec.md](../accounts/spec.md), ACC-12).

## Rules for every API call

- **DMN-30** The API is gRPC, defined in `proto/`. One service per capability.
- **DMN-31** Every request is validated by `fartlek-core` before anything happens.
  A request that fails validation changes nothing and returns `INVALID_ARGUMENT` with the
  field and the reason.
- **DMN-32** Inputs are typed fields. No request carries a command line, a shell
  fragment or a path that the daemon executes as given.
- **DMN-33** Every error carries a stable, machine-readable reason code as well as a
  sentence for people. The CLI's exit codes and messages are built from the reason code,
  never by matching text. The one exception is the refusal in DMN-22, which carries
  nothing.
- **DMN-34** A call that only reads never waits on a call that changes something.
- **DMN-35** Secrets that arrive in a request, such as a registration token, are held in
  memory for the one operation that needs them. They are never written to the store, to
  a log or to an error message.

### Operations

Work that takes more than a moment, such as installing and registering a runner, is an
operation.

- **DMN-40** A call that starts an operation returns at once with the operation's id.
  The caller follows it with `WatchOperation`, which streams each step as it starts and
  ends, and then the final result.
- **DMN-41** One operation at a time may change a given runner. A second call for the
  same runner is refused with `FAILED_PRECONDITION` and the id of the operation in
  progress. Operations on different runners run side by side. DMN-45 has the one
  exception.
- **DMN-42** Each step of an operation is recorded in the store before it starts and
  when it ends. If the daemon dies in the middle, the next start finds the record and
  either finishes the operation or undoes it. No operation is ever left in a state that
  nothing can move it out of.
- **DMN-43** An operation that needed a secret and lost it when the daemon died cannot
  continue. It is marked failed with a reason that tells the person to run the command
  again.
- **DMN-44** Finished operations are kept for 7 days, then deleted.
- **DMN-45** A stop that waits for a job can last hours (RUN-50). A stop, restart or
  removal with `--now` for the same runner ends that wait and takes its place. Every
  other call that would change the runner is refused while it waits. DMN-41 says how,
  unless the call is refused for a reason of its own first, as a repair is when nothing
  is wrong with the runner.

### Events

- **DMN-50** `Watch` streams every change to runners, accounts, storage and operations.
  The TUI and `--watch` are built on it. A client that connects gets the current state
  first and changes after that, so it never has to poll.
- **DMN-51** A slow client never slows the daemon. A client that falls too far behind is
  disconnected and reconnects for a fresh snapshot.

### Versions

- **DMN-60** `GetInfo` returns the daemon's version, the API version, the platform,
  whether it is simulated, and when it started.
- **DMN-61** A client whose version differs from the daemon's still works for everything
  the two share. The CLI prints one warning line. When the client is the newer one, the
  line names `sudo fartlek daemon install`, which copies the newer program and restarts
  the daemon (D-014). When the daemon is the newer one, it says to upgrade the client.
  An API change never breaks a client one version older.

## The store

- **DMN-70** The store is one SQLite database in the state directory. Only the daemon
  opens it.
- **DMN-71** The schema changes only through numbered migrations that run when the
  daemon starts. A daemon that finds a schema newer than it knows refuses to start and
  says so. It never downgrades.
- **DMN-72** When a start of the daemon finds migrations to run on an existing database,
  it copies the database beside itself once, before the first of them. The three most
  recent copies are kept, so the database as it was three upgrades ago can be recovered.
- **DMN-73** The store holds what should exist (runners, accounts, storage settings),
  what was observed about it, operations, and job history. It holds no secrets.

## Logging

- **DMN-80** The daemon's log has one line per event, with a time, a level and the
  runner or operation it concerns. `--log-format json` writes the same events as JSON.
- **DMN-81** The log never contains a token, a registration credential or the contents of
  a job's output.
- **DMN-82** Where the daemon's log is a file, it never fills the disk. The daemon looks at
  its size when it starts and once a minute after that. A log of 10 MB or more becomes
  `daemon.log.1`, the one that had that name becomes `daemon.log.2` and so on, and a new
  `daemon.log` begins. The 5 newest files are kept, the current one included. No event is
  lost or split while this happens. If it cannot be done, the daemon goes on in the file it
  has, says so in it once, and tries again. `daemon uninstall` deletes all of them. A daemon
  that somebody runs in a terminal, or whose output they sent to a file of their own, leaves
  that alone: only the log of the installed service is rotated.

## Out of scope

- A network API or remote control of another machine's daemon.
- More than one daemon per machine.
- Finer-grained permissions than "in the control group or not".

## To be checked

- How peer credentials are read through the gRPC library on each platform. The rule is
  DMN-22; the mechanism is the implementer's to find.
