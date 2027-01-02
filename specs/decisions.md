# Decisions

Each decision has a number, a status and the reason it was made. A decision is changed by
adding a new one that supersedes it, never by rewriting the old one. Nick approves every
decision by merging the pull request that adds it.

| # | Decision | Status |
|---|---|---|
| D-001 | Rust, one binary | Accepted 2026-12-29 |
| D-002 | macOS first, Linux second | Accepted 2026-12-29 |
| D-003 | MIT licence, and mac-runner is a feature reference only | Accepted 2026-12-29 |
| D-004 | Fable plans, Opus implements, Nick merges | Accepted 2026-12-29 |
| D-005 | No Takumi for now; the plan lives in this repository | Accepted 2026-12-29 |
| D-006 | A root daemon behind one Protobuf API | Accepted 2026-12-29 |
| D-007 | The daemon keeps no GitHub credentials | Accepted 2026-12-29 |
| D-008 | The operating system supervises runners | Accepted 2026-12-29 |
| D-009 | Persistent runners first, scale sets later | Accepted 2026-12-29 |
| D-010 | State in SQLite, configuration in TOML | Accepted 2026-12-29 |
| D-011 | Simulation mode is a first-class part of the product | Accepted 2026-12-29 |
| D-012 | The MVP is built as one stack, simulation first | Accepted 2026-12-29 |
| D-013 | Only the client removes a registration | Accepted 2026-12-30 |
| D-014 | The daemon runs an installed copy of the program | Accepted 2026-12-30 |
| D-015 | Tracks are built side by side and joined into one order | Accepted 2026-12-30 |
| D-016 | Fartlek is public, and alphas come out early and often | Accepted 2026-12-31 |
| D-017 | Releases are made by a workflow of our own | Accepted 2026-12-31 |
| D-018 | One repository holds the program, the website and the brand | Accepted 2026-12-31 |
| D-019 | Cloudflare builds and publishes the website | Accepted 2027-01-01 |
| D-020 | Linux runners may have a GitHub credential on the Mac | Accepted 2027-01-01 |
| D-021 | A Linux job gets a virtual machine of its own | Accepted 2027-01-01 |
| D-022 | The action that falls back to GitHub's runners is kept here | Accepted 2027-01-01 |
| D-023 | Metrics are a page that Prometheus reads | Accepted 2027-01-01 |
| D-024 | Linux jobs for x64 are translated by macOS | Accepted 2027-01-02 |

A decision is accepted on the day that the pull request which adds it merges, or earlier if Nick
made it in conversation. The pull request writes "Accepted" and the date, because nothing else
can be true of it on `main`. One that a later decision replaces says "Superseded by" and that
decision's number. D-013 to D-015, D-017, D-019 and D-021 were proposed by the planner, and Nick
accepted them by merging. D-006 to D-011 were accepted when the plan merged on 2026-12-29.

## D-001 Rust, one binary

Fartlek is written in Rust and ships as one executable named `fartlek`. That executable is
the daemon, the CLI and the TUI.

- Rust matches Takumi, so the toolchain, the crate layout and the conventions carry over.
- Strict types suit a privileged daemon that creates accounts and starts processes.
- One binary means one thing to install, sign and upgrade, and the client can never be
  a different build from the daemon it ships with.

The libraries are named in [architecture.md](architecture.md). Go with Charm's libraries
was the alternative considered.

## D-002 macOS first, Linux second

Every capability is built and proven on macOS before its Linux version starts. Linux
follows once the MVP is running on macOS. Windows is not planned.

- Everything that differs between operating systems sits behind the platform seam
  (see [architecture.md](architecture.md)), so Linux is an added implementation and not a rewrite.
- The code compiles and its platform-independent tests pass on Linux from the first day,
  because that is where most development sessions and CI jobs run.

## D-003 MIT licence, and mac-runner is a feature reference only

Fartlek is released under the MIT licence.

Fartlek rebuilds the idea of [mac-runner](https://github.com/ditto-assistant/mac-runner),
which is under the Business Source License 1.1 until 2030-12-21. Work derived from its
code would stay under that licence. So:

- Nobody working on Fartlek copies, ports or paraphrases mac-runner's source code.
- Implementers do not read mac-runner's source at all. The specs in this repository are
  the only description of what to build.
- The specs were written from mac-runner's public feature list, from the source of
  GitHub's own runner (MIT), from GitHub's documentation and from first principles. They
  describe a different design: a root daemon, operating-system services, no sudoers
  rule and no dependency on the `gh` tool.

This is the cautious reading of the licence, not legal advice.

## D-004 Fable plans, Opus implements, Nick merges

- **Fable plans.** It writes and changes the specs, the decisions and the plan.
- **Opus implements.** It writes code and tests for one work item at a time, from the
  specs.
- **Nick merges.** Nothing reaches `main` without him. Nobody merges their own pull
  request.

An implementer who finds a spec wrong or unclear does not quietly build something else.
[CLAUDE.md](../CLAUDE.md) says what to do instead.

## D-005 No Takumi for now; the plan lives in this repository

Work is not tracked in Takumi yet. [plan.md](plan.md) is the tracker: it lists every work
item and its state. A pull request's description is its handoff note. When Fartlek moves
into Takumi, the plan's charter becomes an objective and its work items become threads.

## D-006 A root daemon behind one Protobuf API

A daemon running as root owns all of Fartlek's state and does all of its work. The CLI
and the TUI are clients. They talk to the daemon through one gRPC API, defined in
Protobuf, over a local socket.

- Creating accounts, starting processes as another user and managing system services
  all need root. Doing that work in one long-lived daemon with a small, typed API is
  safer than giving a user's shell a sudoers rule.
- Clients and any later front end (a menu bar app, an MCP server) see the same daemon
  through the same interface.
- Whoever can call the API can run code as a runner account and create accounts, so the
  socket is open only to root and to members of one control group. See
  [daemon/spec.md](daemon/spec.md).

Consequence: installing Fartlek needs an administrator once, to install the daemon.

## D-007 The daemon keeps no GitHub credentials

The daemon never stores a GitHub token. The CLI or the TUI, running as the person using
it, asks GitHub for a short-lived registration token and hands it to the daemon for one
operation. Removing a registration is done by the CLI or the TUI itself (D-013).

- A long-lived token with rights over repositories and organisations does not sit in a
  root-owned store on a machine that runs other people's code.
- The daemon cannot be turned against GitHub by a job that escapes its account.

Consequences:

- Adding and removing runners needs a person, or a script with a token, at the keyboard.
- The daemon cannot repair a lost registration by itself. It reports it and waits.
- Anything that needs a credential at rest, such as scale sets (D-009), will be a
  separate, explicit decision.

## D-008 The operating system supervises runners

Each runner is a service of the operating system's own service manager: launchd on macOS,
systemd on Linux. The daemon creates, starts, stops and removes those services. It does
not parent runner processes itself.

- Runners keep working while the daemon restarts or is upgraded.
- The operating system already knows how to start a process as another user, in the
  right session, and restart it when it dies.

The service runs a small part of `fartlek` itself, the shim, which starts GitHub's runner
and stays alive as its parent. See [runners/spec.md](runners/spec.md). Which launchd
domain a runner's service belongs to is settled by spike S-1.

## D-009 Persistent runners first, scale sets later

The MVP registers ordinary, long-lived runners with GitHub's registration tokens. Each
runner listens for one repository or one organisation and runs one job at a time.

GitHub's scale set API would let one daemon share a few slots between many repositories
and start a one-job runner on demand. It is the more interesting model for personal
repositories, which cannot share an organisation-level runner. It is left for later because
its client is a public preview, it needs a credential at rest (D-007), and whether it
works for repositories under a personal account is unconfirmed.

## D-010 State in SQLite, configuration in TOML

The daemon keeps what it manages in a SQLite database that only it reads and writes.
People describe what they want in a TOML file, `fartlek.toml`, and `fartlek apply` makes
the machine match it. The file is an input, not the store: runners added with
`fartlek add` are just as real as runners applied from a file, and `fartlek export`
writes the current state back out as TOML.

## D-011 Simulation mode is a first-class part of the product

The daemon can run with a fake operating system and a fake GitHub. In that mode it needs
no privileges, touches nothing outside a temporary directory and behaves like a machine
with runners on it.

- Most of Fartlek can then be built and tested on any machine, including Linux
  containers, although the first real platform is macOS.
- The CLI's and the TUI's tests, and the recorded demos, run against it.

Simulation mode is built in the first milestone and every capability keeps it working.

## D-012 The MVP is built as one stack, simulation first

Nick asked for the whole project to be built as stacked pull requests. So the MVP is built
as one stack: each item's pull request is built on the pull request of the item below it,
and the stack is merged from the bottom.

- The limit of three pull requests waiting for review does not apply to the stack. It
  still applies to anything outside it.
- The stack holds everything that can be proven on any machine: the whole product,
  running against the fake platform (D-011). This part is the planner's reading of the
  request.
- An item that needs a real Mac is split in two. Part `a` is everything the fake platform
  can stand in for, and it goes in the stack. Part `b` is the real implementation behind
  the platform seam and its proof on a throwaway Mac. Part `b` goes in a second stack, the
  macOS track, which waits for the spikes.
- A pull request in the stack is merged with a merge commit. Then nothing above it needs
  rebuilding. If one is squashed or rebased instead, the planner restacks what is above.

Consequences:

- A mistake low in the stack is carried by everything above it until it is fixed. The
  planner therefore checks each pull request against its item before the next is built on
  it.
- A fix is made in the pull request it belongs to and carried upward by merging each
  branch into the one above. Branches in the stack are not force-pushed.
- When the stack is finished, Fartlek works end to end in simulation and has never
  touched a real Mac. The MVP's finish still needs the macOS track and the checkpoints.

## D-013 Only the client removes a registration

When a runner is removed, the CLI or the TUI removes its registration through GitHub's
API, as the person using it. The daemon does everything on the machine and is never given
a token for a removal.

- The first plan handed GitHub's runner a removal token and let its own script take the
  registration back. That script lives in the runner's directory, which the runner's jobs
  can write to. A job could replace it and wait to be handed a token that removes any
  runner of the repository or organisation. Building F-019 showed this.
- The first plan already needed the API for a runner whose local registration was gone.
  One way to remove a registration is simpler than two.
- GitHub's API removes a registration by its number, and Fartlek has to find the number
  by the runner's name. Another machine can hold the same name. So every registration
  carries a mark that Fartlek chose (RUN-26), and Fartlek removes only what carries it.

Consequences:

- Removing a runner needs the same rights on GitHub as before: the ones that manage the
  target's runners.
- Registering still hands a token to GitHub's script, as the runner's account (RUN-21).
  The script is the one from the verified package (RUN-29), but anything else running as
  that account at that moment can read the token. That is why runners sharing an account
  trust each other completely ([accounts/spec.md](accounts/spec.md), ACC-44).
- A registration that someone strips of its mark on GitHub's website is no longer
  recognised. `rm` then says that a runner of that name is there and was left alone.

## D-014 The daemon runs an installed copy of the program

`fartlek daemon install` copies the program it is running as to a place only root can
change, and the daemon's service runs that copy. Runners' services run the shim from it
too.

- The daemon is root. If its service pointed at a program that somebody else can change,
  changing that program would be a way to become root. A Homebrew installation belongs
  to a person, not to root, and so does a build in a home directory. Building F-021a
  showed this: with no rule, the only safe thing it could do was refuse both.
- Refusing would have made Homebrew unusable for Fartlek (REL-12). Copying keeps it: the
  person runs `sudo fartlek daemon install` once, and from then on nothing they or their
  programs can change is run as root.
- The service then points at one path however Fartlek was installed, which REL-13 wants
  anyway.

Consequences:

- Upgrading has a second step: after the new program is in place, `sudo fartlek daemon
  install` again. Until then the client is newer than the daemon. `fartlek version`
  shows both, and `doctor` names the command.
- On macOS the copy is a bare program and not inside an application bundle. Spike S-2 found
  that System Settings gives a permission to one.

## D-015 Tracks are built side by side and joined into one order

From F-028 on, the stack was built as four tracks at the same time, each from `main`, by
four implementers. Before they are merged they are put into one order, each track on top
of the one before, by merging. The owner still merges one stack from the bottom (D-012).

- One stack built one item at a time spent most of its time waiting: for a check, for a
  merge, for the item below. Nick asked for the waiting to stop (2026-12-30).
- The tracks were chosen so that their items do not need each other: what storage left
  over and pools (F-028, F-051); labels, environment and the CLI's delights (F-052,
  F-057); `doctor` and `setup` (F-055, F-056); the TUI (F-060 onwards).
- They still change the same files: the list of commands, the help text, the output
  code, generated code, the plan. So they do not merge in any order as they stand. That
  was found by trying it, after the planner had said they would.

How it works:

- A track's pull requests are a stack of their own. Its bottom one is based on `main`.
- A **join** puts a finished track on top of another. The lower track's top branch is
  merged into the upper track's bottom branch. Conflicts are resolved so that both
  tracks' behaviour survives. Generated files and snapshots are made again, not edited.
  The check is run, and the merge is carried up branch by branch, with the check on each.
  Nothing is rebased and nothing is force-pushed.
- The order is: F-052 and F-057; then F-055 and F-056; then F-028 and F-051; then the
  TUI as far as its logs (F-060 to F-063); then the first part of F-072; then F-053 and
  F-054; then F-058, F-059 and F-068 to F-070; then the rest of F-072; then the rest of
  the TUI. What came after the first four tracks was built in chains beside each other,
  on top of F-051, and each chain is joined onto the one before it by its own
  implementer. A pull request that must not be merged yet is a draft.
- A track that is still being built when the track below it is joined merges its own
  bottom branch again afterwards.

Consequences:

- A join is work of its own and can go wrong. Each one is described in the "Handoff" of
  the top pull request of the track that was joined.
- A rule that says "wherever", such as CLI-30, becomes true only at the join, so the join
  has to finish it.
- "Depends on" no longer names everything that must be below an item: F-054 needs F-052's
  commands and does not list them. The planner checks this before an item starts.

## D-016 Fartlek is public, and alphas come out early and often

The repository is public. The first release is `1.0.0-alpha.1`, and as many alphas follow
as it takes until Fartlek is good and tested. They are signed, notarised and installed with
Homebrew like any later release. Nick decided both on 2026-12-31.

- Homebrew downloads without signing in to anything. While the repository was private, that
  needed either a second, public place for the downloads or a token on every Mac.
- GitHub's machines are free for a public repository, the Macs among them.
- `1.0.0-alpha.N` says which release is being worked towards, and sorts below `1.0.0` for
  Cargo and for Homebrew.

Consequences:

- Everything in the repository, its history, its pull requests and its CI logs can be read by
  anybody, for good. What a spike or a checkpoint finds is written with that in mind.
- Strangers can open pull requests. No workflow that runs for a pull request has a secret or
  may write anything, and the repository never uses a self-hosted runner: whoever opens a
  pull request would run code on that machine.
- D-007 and D-014 now also protect people the project does not know.

## D-017 Releases are made by a workflow of our own

[architecture.md](architecture.md) named dist for releases. Fartlek makes them with a
workflow of its own and a small command in `xtask`.

- dist signs macOS programs but does not notarise them. That was so in version 0.34.0, the
  newest one when this was written.
- A release is one program for one system for now. What dist adds on top, such as installers
  for many systems, is not needed.
- The workflow that holds the certificate should be short enough to read in one sitting.

Consequence: when Linux comes (M8), its archives are added by hand to this workflow. If that
grows, dist can be looked at again.

## D-018 One repository holds the program, the website and the brand

The repository is a monorepo. Nick decided it on 2026-12-31, when they asked for a website
that lives beside the code. How the folders are cut is the planner's:

| Folder | What it holds |
|---|---|
| `app/` | The program: the Rust workspace, its API definitions and its tools |
| `site/` | The website, fartlek.nickjones.app |
| `brand/` | The logo, the colours and type, and the guide to using them |
| `specs/` | What each of them must do, the decisions and the plan |

- The Rust workspace moves into `app/`. It could have stayed at the top with the other
  folders beside it, but then every command and every file at the top would belong to one
  part and look as if it belonged to all.
- `specs/` stays at the top, because decisions and the plan are about all the parts.
- The README, the licence, `CLAUDE.md` and `.github/` stay at the top, where GitHub and
  agents look for them.
- No tool that manages monorepos. One part is Rust and one is a small website, and each has
  a tool of its own that does the job.

Consequences:

- `cargo` commands, `cargo xtask` among them, are run in `app/`.
- The version of the program stays in one place, now `app/Cargo.toml`. A release still
  begins when that changes, and what comes out of it is the same.
- Each part's checks run only for a change that can break it. The program's tests read
  `specs/` and `.github/`, so a change there still runs them.

## D-019 Cloudflare builds and publishes the website

Workers Builds, which is part of Cloudflare, watches `main` and publishes what is in
`site/`. GitHub Actions checks the site, and publishes nothing.

- Publishing from GitHub Actions needs a Cloudflare credential in this repository. REL-22
  says that only the release has credentials, and a test holds the repository to it.
- Cloudflare keeps the credential, so nobody who changes a workflow here can reach it.

Consequence: a step of the set-up is in Cloudflare's dashboard and not in this repository.
`site/README.md` says what it is.

## D-020 Linux runners may have a GitHub credential on the Mac

Nick decided on 2027-01-01 that a GitHub App's key may be kept on the Mac, for Linux runners
only. D-007 holds for everything else, and the daemon is still given no credential.

- Every job gets a machine of its own (D-021), and every machine a registration for one job.
  GitHub removes a one-job runner that has not connected for a day, so registrations cannot
  be prepared in advance by a person at the keyboard. Something has to ask for them at night.
- One long-lived registration kept in the machine was the alternative. A job could copy it
  and pose as the runner for later jobs.

How it is kept:

- The App is the person's own, private, and installed only on the repositories or the
  organisation that use Linux runners. There is one for each account or organisation, not one for each
  repository, because GitHub installs a private App only where it belongs.
- There is no App of Fartlek's that everybody shares. Its one key would open the repositories of all who
  installed it, and somebody would have to keep that key for them.
- A small service with an account of its own holds the key, in a file that only that account can
  read. It does one thing: it asks GitHub for a registration for one job, for the runner that
  asks. Neither the daemon nor a runner is given the key.
- No job can read the key. Whoever becomes root on the Mac can.
- It is not in a keychain. A person's keychain opens only when they sign in, and Linux runners work after
  a restart without that. The system's keychain opens by itself with a secret that root can read, so it
  would keep the key from nobody that the file's owner and mode do not. The Secure Enclave, which a key
  cannot leave, does not take the RSA keys that GitHub Apps have.

Consequences:

- A stolen key can do what the App may do. For an organisation, GitHub asks only for the
  permission to manage self-hosted runners. For a repository it asks for "Administration",
  which can also delete the repository and add people to it. The documentation recommends an
  organisation and says why.
- D-009 left one-job runners for later because of the credential. That reason is gone for
  Linux runners. Scale sets stay as they are.

## D-021 A Linux job gets a virtual machine of its own

Nick asked for the best lightweight, isolated way to run Linux jobs on a Mac. Each job gets
a small Linux virtual machine, made for it and deleted after it. Apple's Virtualization
framework runs it, and Fartlek calls that framework itself. See the
[spec](linux/spec.md).

- Separate accounts keep files and rights apart and are no sandbox
  ([accounts/spec.md](accounts/spec.md)). A machine has its own kernel.
- The framework is part of macOS, so nothing else has to be installed, and Fartlek decides
  what the machine is given: no shared directory, and a network that it controls.
- Apple's own [`container`](https://github.com/apple/container) also runs one machine per
  container. It is a per-user agent, and its usual network lets the Mac and the container
  reach each other. Fartlek would depend on a second program and then have to restrict it.
- Docker Desktop and similar programs put all containers in one machine.

[Spike S-4](spikes/S-4/findings.md) saw the framework run a machine from a system service with
nobody signed in, which was the condition for this. An Apple engineer calls it "not daemon safe"
all the same, so a new version of macOS may break it. If one does, the fallback is libkrun.

## D-022 The action that falls back to GitHub's runners is kept here

`actions/runner-fallback/` is a copy of
[runner-fallback-action](https://github.com/mikehardy/runner-fallback-action) by Jimmy Chen,
Mike Hardy and others, which is MIT. A workflow uses it to run a job on a self-hosted runner
when one is free, and on GitHub's otherwise. Nick asked for it on 2027-01-01, with full
credit and its licence.

- People with a Fartlek runner need this, and GitHub has nothing for it.
- The newest version there, 1.1.0, asks for Node 20, which GitHub took off its runners in
  September 2026. Here it can be kept working.
- The action is handed a token that can read a repository's settings. Kept here, its code
  changes only when Nick merges a change.

How it is kept:

- Its `LICENSE` stays as it is. Its README names the people who made it, and says which
  commit the copy comes from and what was changed. `dist/licenses.txt` has the licences of
  what is built into it.
- The commits of the original are not in this repository's history. Nick wants the credit in
  the README instead (2027-01-01).
- It has no spec of its own. Its README says what it does, and its own tests prove it.
- It is no part of the program: `app/` takes nothing from it, and releases do not hold it.

Consequences:

- Nothing arrives from the original by itself. A later version is copied in by hand, and the
  README then names the new commit and whoever else worked on it.
- Whoever uses it writes `punkstar/fartlek/actions/runner-fallback@<commit>`. Tags here are
  the program's versions.
- D-016 still holds: no workflow in this repository uses a self-hosted runner, so the action
  is tested here without one.

## D-023 Metrics are a page that Prometheus reads

Nick asked on 2027-01-01 for metrics in Grafana and Prometheus, and chose this way. When somebody turns it on,
the daemon serves its metrics as a page over HTTP, in Prometheus's text format. It is off
until then. See the [spec](metrics/spec.md).

- Prometheus works by fetching such pages. Grafana shows what Prometheus holds. Grafana Cloud
  gets the same page through Grafana's own agent, Alloy, which runs beside Fartlek.
- Sending the metrics out was the alternative. Fartlek would then keep a credential for the
  place they go to, and the daemon, which is root, would open connections to an address
  somebody typed. Alloy does that work already, as a user of its own.
- The page could have been served by a second, unprivileged service. That is one more service
  to install, supervise and upgrade, and it would need a way to ask the daemon, which answers
  only administrators (DMN-22). The page takes no input but the request for it, so the
  daemon serves it itself.

Consequences:

- The daemon opens a network port, which DMN-20 ruled out. It does so only when told to, only
  for this page, and on the Mac itself unless an address is given. gRPC stays on the socket.
- The page has no password. Whoever can reach it can read it, jobs on the Mac among them. So
  it holds no repository, no job's name and nothing a job printed.

## D-024 Linux jobs for x64 are translated by macOS

Nick asked on 2027-01-02 for whole Linux jobs that run as x64, on a Mac with an Arm processor. They get
a machine as in D-021, for Arm, with a second Ubuntu for Intel inside it. GitHub's runner for x64 runs there, and macOS's own
translator runs its programs. See the [spec](linux/spec.md).

- [Spike S-5](spikes/S-5/findings.md) saw it work on the mini, from two to six times slower than Arm for calculations.
- macOS gives the translator to a machine only as a shared directory. D-021 promised none. This is the one exception, and
  only machines for x64 have it.
- QEMU needs no shared directory. It crashed on Node in an emulator, and Node is what actions are written for.
- Translating the whole machine, with its services and Docker, would gain nothing and put more at risk.
- A real Intel processor is faster. That is Fartlek on a Linux server (M8), or GitHub's own runners.

Consequences:

- There are two images to build, try and sign.
- It rests on a part of macOS that Apple can take away. Apple has said that Rosetta for Mac programs ends with macOS 27, and
  nothing was found that it promises about Linux. A new macOS is tried before the mini gets it.
