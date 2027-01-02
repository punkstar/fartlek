# The build plan

What gets built, in what order, and where it stands. Fable keeps this file. Opus builds
from it. Nick approves it by merging it, and approves each later change to it the same
way.

## Charter

| | |
|---|---|
| **Direction** | Build Fartlek's MVP: a daemon, a CLI and a TUI that set up and run GitHub Actions runners on a Mac |
| **Purpose** | Replace hand-configured runners on the Mac mini with something that sets them up by itself, keeps them under a separate account and on the external volume, and is a pleasure to use |
| **Owner** | Nick |
| **In scope** | macOS. Runners for personal repositories and for organisations. Several runners. Automatic set-up. Runners under a separate account. Runner data on an external volume. The CLI. The first version of the TUI. Runners with a desktop, for UI tests of Mac apps. Signed alphas, installed with Homebrew |
| **Not in scope** | Linux, scale sets, schedules, clean-up, notifications. Each has a place under "After the MVP" |
| **Finish** | The Mac mini's own CI runs on runners that Fartlek set up from one `fartlek.toml`, under an account that is not Nick's, with their data on the external volume. They come back after a restart with nobody signed in. They have run real jobs for 7 days without anyone touching them. `fartlek rm --all` then leaves nothing on the machine or on GitHub |
| **Stop and ask** | A spike shows an MVP requirement cannot be met as specified. A work item fails review twice. Building something shows a decision in [decisions.md](decisions.md) is wrong |
| **Human-only steps** | Listed under "What only Nick can do" |
| **Pace** | The MVP is built as one stack (D-012), and the stack has no limit on pull requests waiting. Outside the stack, at most 3 pull requests wait for Nick at once |

## How the plan works

There are four kinds of item.

| Kind | Who | What |
|---|---|---|
| `F-nnn` | Opus | A piece of the product: code and tests, one pull request |
| `P-n` | Fable | A piece of planning: a spec, a model or an amendment, one pull request |
| `S-n` | Opus with Nick | A spike on the Mac mini ([spikes/](spikes/README.md)) |
| `C-n` | Nick with Opus | A checkpoint: the product is used for real and what happened is written down |

An item is ready when everything it depends on has merged or, for an item in the stack,
is below it in the stack. The steps for picking one up, and what its pull request must
contain, are in [CLAUDE.md](../CLAUDE.md). In short: open a draft pull request first, so
the claim is visible; build only what the item says; show how each rule was proven; leave
a handoff note.

Each item says where it can be verified:

- **Anywhere** — in simulation mode, on any machine, including a Linux container.
- **macOS** — needs real launchd, accounts or volumes. Its tests run on a throwaway
  macOS machine in CI. It is not done until those pass.
- **Mac mini** — needs Nick's machine, his volume or his hands.

## The stack

The MVP is built as one stack of pull requests (D-012). Each is built on the one below
and they are merged from the bottom, with a merge commit.

Since F-028 the stack has been built as tracks side by side, which are joined into one
order before they are merged (D-015). What is merged is still one stack.

### Two tracks

The **stack** holds everything that can be verified anywhere. When it is finished, the
whole product works in simulation mode.

The **macOS track** holds the real implementations behind the platform seam. It is a
second stack, built on the first, and it waits for the spikes.

An item that needs a real Mac is built in two parts, and each part is a pull request of
its own, titled with the part: `F-016a`, `F-016b`.

| Item | Part `a`, in the stack | Part `b`, in the macOS track |
|---|---|---|
| F-011 | The token sources and the commands; a saved token goes through a keychain interface with a stand-in behind it | The macOS keychain |
| F-016 | The shim; starting, stopping and restart bookkeeping through the `Supervisor` trait | The launchd supervisor, after S-1 |
| F-021 | The `daemon` commands, through the platform seam | Installing the real system service; installable builds |
| F-030 | The accounts API and commands for managed accounts | Creating and deleting real users, after S-1 |
| F-032 | `doctor`'s findings about accounts, against planted faults | Isolation proven on a throwaway Mac |
| F-041 | Every availability rule, with the fake platform's volumes | Mount events on macOS, after S-2 |
| F-042 | The checks and their reports, with faked results | The real checks, after S-2 |
| F-043 | Homes laid out under the storage root | Real homes on a real volume |

Part `a` proves the item's rules against the fake platform. Part `b` proves the same
rules again on macOS. A spike blocks only part `b`.

Some items say "anywhere; once on macOS". Such an item is finished in the stack. Its
macOS proof is a test written now, marked to run only on macOS, and first run in the
macOS track.

### Order

The stack is built in this order. Planning items are part of it.

1. P-3 This amendment
2. F-001 Workspace and CI
3. F-002 API definitions and generated code
4. P-1 The runner lifecycle, modelled
5. F-005 Platform seam and the fake platform
6. P-4 The state directory and the storage root, reconciled
7. F-006 Store
8. F-003 Daemon skeleton
9. F-004 CLI foundations
10. F-007 Operations and events
11. P-5 Clarifications from M0
12. F-008 Simulation mode, end to end
13. F-010 GitHub client
14. F-011a Signing in
15. F-012 Runner packages
16. F-013 Runner records and listing
17. F-014 Existing accounts
18. F-015 Installing and registering
19. F-016a Services, in simulation
20. F-017 Logs
21. F-018 Jobs, live state and draining
22. F-019 Removing and repairing
23. P-6 Removal without a token
24. F-022 Removal through the API only
25. P-7 The model follows the code
26. F-020 Reconciling
27. F-021a The daemon commands
28. P-8 Clarifications from M1
29. F-023 Tests named for what P-8 wrote down
30. P-9 P-8 corrected
31. F-025 What F-023 found, fixed
32. F-024 The daemon runs an installed copy
33. P-10 Uninstalling and upgrading, after D-014
34. F-026 Uninstalling and upgrading, put right
35. F-030a Managed accounts
36. F-031 A runner's environment
37. F-032a Account findings in doctor
38. P-11 Clarifications from M2
39. F-027 What M2 found, fixed
40. F-040 The storage root
41. F-041a Availability
42. F-042a Storage checks
43. F-043a Homes on storage
44. F-050 Organisations
45. P-12 Clarifications from M3, and P-11 corrected
46. F-028 What M3 found, fixed
47. F-051 Pools and parallel work
48. F-052 Labels, environment and paths
49. F-053 The file: reading and planning
50. F-054 The file: applying and exporting
51. F-055 Doctor
52. F-056 Setup
53. F-057 CLI delights
54. F-060 The shell of the TUI
55. F-061 Dashboard
56. F-062 Runner view: overview and jobs
57. F-063 Runner view: logs
58. F-064 Actions
59. F-065 Adding a runner
60. F-066 Doctor and the palette
61. F-067 Demos and the README
62. P-13 Tracks, two tests that failed by luck, and a gap in what a runner said
63. F-029 Two tests that failed by luck
64. F-058 A runner that may be busy
65. P-14 What the tracks found
66. F-059 A process that outlived its storage
67. F-068 Two changes at once, and dry runs that ask
68. F-069 Stopping what has nothing to stop, and what cannot wait
69. F-070 Uninstalling leaves nothing
70. F-071 Free space in the header
71. F-072 Tests the tracks left thin
72. P-15 What the chains found
73. F-073 A key pressed while the window changes size
74. F-074 The TUI and a runner that may be busy
75. F-075 The jobs of a runner that is gone

Items 46 to 61 were not built in this order. They were built as four tracks and are
merged in the order D-015 gives. P-13 and F-029 are based on `main`, change nothing a
track changes, and can be merged at any time. F-058 changes what `status` says and how
the daemon listens, which the tracks also touch, so it is built on top of the joined
stack. So is F-059, which changes how the daemon looks after runners on storage. F-053
and F-054 were begun on top of F-051 once the first three tracks were joined, and are
joined on top of the TUI. P-14 is based on P-13. F-068 to F-072 come from what the tracks
noticed. They are small, and go on top of the joined stack in any order; F-071 needs the
TUI below it. P-15 is based on P-14. F-073 is built before F-066, because the fault it mends
can hold a check for half an hour. F-074 needs F-058 and the TUI below it. D-015 has the
order in which all of this is merged.

The macOS track follows, in this order, once its spikes have reported: F-014b, F-015b,
F-016b, F-021b, F-041b, F-040b, F-042b, F-042c, F-042d, F-030b, F-032b, F-011b, F-043b. The checkpoints C-1 to
C-4 come after the parts of the macOS track they use.

Building the stack showed three things the macOS track has to do that no item owned:

- **F-014b** Looking up real users and groups on macOS: the `Accounts` trait.
- **F-015b** Running a program as an account or under a bare user id, and making a
  directory or a file that belongs to one: the `Exec` and `Directories` traits. A
  process under a bare id drops every group, takes the system's group for nobody, and
  is refused for the id 0 (RUN-98). `give` goes by the id and group it is handed.
- **F-016b** also has to: end what is left of a runner's process group once launchd has
  ended its process, because launchd does not (RUN-53); wait until the process is gone,
  because `launchctl bootout` returns before that; keep `Supervisor::list` cheap, because it is called every 5
  seconds, and have it return only labels of runners; take `ignore` off
  `macos_track_dmn_7_run_40_run_43_launchd_is_made_to_match_the_store`; find out
  whether the shim can tell that no job is running when no end line was printed
  (RUN-81); make a changed `env` or `path` reach a runner that the machine starts after
  a restart, because launchd keeps a service's description on disk as it was when the
  service was made.

## Milestones

| | Milestone | Proves |
|---|---|---|
| M0 | Foundations | The skeleton stands: daemon, API, CLI, store and simulation mode, with nothing in them |
| S | Spikes | How macOS really behaves, before anything depends on a guess |
| M1 | One runner, end to end | A runner added with one command runs a real job, survives a restart and is removed cleanly |
| M2 | Accounts | Jobs run as an account Fartlek made, and cannot reach what they should not |
| M3 | Storage | Runner data lives on the external volume, and its absence is handled |
| M4 | Many runners, organisations, the file | One `fartlek.toml` describes the whole machine |
| M5 | TUI | The live terminal interface |
| M6 | Runners with a desktop | UI tests of Mac apps run on the mini while its screen is free for somebody else |
| M7 | Signed alphas | Fartlek is installed and upgraded on a Mac with Homebrew, signed and notarised |
| C-4 | The MVP in use | The charter's finish |

The milestones are built in the stack's order. The spikes can run at any time while the
stack is being built, and the sooner they run, the sooner the macOS track can start.

---

## M0 Foundations

### F-001 Workspace and CI
- **Goal:** A Cargo workspace holding the crates in [architecture.md](architecture.md) as
  empty shells, one command that checks everything, and CI that runs it.
- **Depends on:** nothing. **Verify:** anywhere.
- **Done when:**
  - `cargo xtask check` runs formatting, lints with warnings as errors, and tests, and passes.
  - CI runs it on Linux for every pull request and every push to `main`.
  - CI builds and tests on macOS only when `crates/fartlek-platform/` or the workflows
    change, and when started by hand. The repository is private and macOS minutes cost
    ten times Linux minutes, so macOS runs where it can find something.
  - Added by P-8: that was not enough. Two tests from F-018 failed only on macOS, because
    a Mac is faster, and went unseen for seven pull requests. The planner now also starts
    the macOS workflow by hand on the top of the stack at the end of each milestone, and
    before the stack is reported finished.
  - A newer push to a branch cancels the run for the older one. Changed by F-009: a run
    on `main` is left to finish.
  - The toolchain is pinned in the repository.
  - `fartlek --version` prints a version.
  - `.github/dependabot.yml`, which Nick added with its ecosystem left blank, covers
    Cargo and GitHub Actions.
- **PR:** #3

### F-002 API definitions and generated code
- **Goal:** The first Protobuf service and the machinery that keeps generated code up to date.
- **Rules:** DMN-30; architecture layout rules 4 and 5.
- **Depends on:** F-001. **Verify:** anywhere.
- **Done when:**
  - `proto/fartlek/daemon/v1` defines `DaemonService` with `GetInfo`.
  - `cargo xtask gen` regenerates `fartlek-api`, and the generated code is committed.
  - `cargo xtask check` fails when generated code is stale, when a definition breaks lint,
    and when a change is incompatible with `main`.
- **PR:** #4

### F-003 Daemon skeleton
- **Goal:** A daemon that starts, serves `GetInfo` over a local socket to the right
  callers only, and stops cleanly.
- **Rules:** DMN-1, DMN-3, DMN-5, DMN-11, DMN-12, DMN-20 to DMN-24, DMN-60, DMN-80, DMN-81.
- **Depends on:** F-002, F-005. **Verify:** anywhere.
- **Done when:**
  - `fartlek daemon run --simulate --dir <dir>` serves `GetInfo` on a socket in `<dir>`.
  - A caller outside the control group is refused; the test proves it with a second user
    or an injected credential.
  - A second daemon on the same directory exits with a clear failure. A stale socket is
    replaced.
  - Without `--simulate` and without root, it refuses to start.
- **PR:** #9

### F-004 CLI foundations
- **Goal:** The rules every command follows, built once, with one real command using them.
- **Rules:** CLI-1 to CLI-8, CLI-10 to CLI-13, CLI-56, DMN-61.
- **Depends on:** F-003. **Verify:** anywhere.
- **Done when:**
  - `fartlek version` prints client and daemon versions as a table and as `--json`, and
    warns when they differ.
  - With no daemon it exits 3 and says which of the three cases in CLI-13 applies.
  - A mistyped command gets a suggestion. Colour follows CLI-3.
  - `fartlek completions <shell>` prints a script for bash, zsh and fish.
  - A snapshot test harness exists, and these behaviours are snapshot tests.
- **PR:** #10

### F-005 Platform seam and the fake platform
- **Goal:** The traits the daemon is written against, and the in-memory implementation
  that simulation mode and tests use.
- **Rules:** the platform seam in [architecture.md](architecture.md).
- **Depends on:** F-001. **Verify:** anywhere.
- **Done when:**
  - `Layout`, `Accounts`, `Exec` and `Supervisor` exist with only the methods M1 needs.
  - `fake` implements them under one directory and can be told to fail any call.
  - `macos` and `linux` exist as modules that compile and return "not implemented".
- **PR:** #6

### F-006 Store
- **Goal:** The database, its migrations and nothing in it yet.
- **Rules:** DMN-70 to DMN-73; the store's file permissions in DMN-12.
- **Depends on:** F-001. **Verify:** anywhere.
- **Done when:**
  - The daemon creates the database on first start and migrates it on later starts.
  - A database newer than the code is refused. A copy is taken before each upgrade and
    three are kept.
  - No other crate can open the database; the dependency graph shows it.
- **PR:** #8

### F-007 Operations and events
- **Goal:** The machinery for long-running work and for live updates, proven with a
  pretend operation.
- **Rules:** DMN-31 to DMN-35, DMN-40 to DMN-44, DMN-50, DMN-51, CLI-40, CLI-41, CLI-43.
- **Depends on:** F-003, F-006. **Verify:** anywhere.
- **Done when:**
  - A simulated multi-step operation can be started, followed and seen to finish.
  - Killing the daemon at each step and restarting it leaves the operation finished or
    undone, never stuck; a test does this for every step.
  - `Watch` gives a snapshot, then changes. A client that stops reading is disconnected
    and the daemon is unaffected.
  - The CLI follows an operation as a live checklist (CLI-40, CLI-41).
- **PR:** #11, #12, #13, #14

### F-008 Simulation mode, end to end
- **Goal:** One command starts a believable pretend machine, and a harness runs CLI
  commands against it in tests.
- **Rules:** D-011, DMN-4, GH-40; the exit code in CLI-41.
- **Depends on:** F-004, F-005, F-007. **Verify:** anywhere.
- **Done when:**
  - Ctrl-C while following an operation exits 130, and shell completion does not offer
    hidden commands. Both were left by F-007.
  - `fartlek daemon run --simulate` starts with a fake platform and a fake GitHub that
    answers `GET /user`.
  - A test helper starts a simulated daemon in a temporary directory, runs a CLI command
    against it and returns its output and exit code.
  - Nothing outside the temporary directory is read or written; a test checks.
- **PR:** #16

### F-009 CI that starts warm
- **Goal:** A pull request's first run starts from what `main` has already compiled, and
  a run spends less time compiling and waiting.
- **Depends on:** F-001. **Verify:** anywhere; the cache only once this is on `main`.
- **Outside the stack.** It is built on `main`, because a cache that `main` saved is the
  only one that every pull request can read. Nick asked for it on 2026-12-30 and the
  planner built it.
- **Found by:** the first 146 runs on Linux. The first run of every pull request, 68 of
  68, found no cache: one pull request cannot read what another saved, a push to a
  branch of the stack runs nothing, and every run on `main` was cancelled by the next
  merge. With a cache, a run still took five and a half minutes, most of it tests that
  wait on a clock while two run at a time.
- **Done when:**
  - a run on `main` is left to finish when a newer push arrives, so that it saves its
    cache; of the pushes that arrive meanwhile, the newest runs next. Anywhere else a
    newer push still cancels the run for the older one;
  - only a run on `main` saves a cache, and a pull request starts from `main`'s;
  - CI compiles without debug information and runs eight tests at once. Both are set in
    the workflows, so `cargo xtask check` on anyone's machine is as it was;
  - the same checks run as before: no lint and no test is dropped or loosened.
- **PR:** #80

### P-1 The runner lifecycle, modelled
- **Goal:** A TLA+ model of a runner's life, checked, before the code that implements it.
- **Depends on:** this plan merging. **Blocks:** F-015, F-019, F-020.
- **Done when:** `specs/runners/lifecycle.tla` models installing, registering, starting,
  stopping, removing, daemon crashes at any step, and two clients acting at once; the
  three properties in [runners/spec.md](runners/spec.md) hold; the runners spec is
  amended wherever the model found a hole.
- **Result:** the model holds, and it added RUN-25, RUN-44, RUN-45 and RUN-67 to RUN-69.
  [runners/lifecycle.md](runners/lifecycle.md) says what it found. CI checks the model
  whenever it changes. P-6 later changed the model and withdrew RUN-25, RUN-67 and
  RUN-69.
- **PR:** #5

### P-5 Clarifications from M0
- **Goal:** What building M0 showed the specs left open, written down.
- **Depends on:** F-007.
- **Done when:** each reading an implementer had to take in F-003, F-004, F-006 and F-007
  is either a rule or a clearer sentence in a spec.
- **PR:** #15

### P-4 The state directory and the storage root, reconciled
- **Goal:** DMN-10 and STO-1 no longer contradict each other.
- **Depends on:** nothing. Found by F-005.
- **Done when:** DMN-12 replaces DMN-10, and the items that implement it name it.
- **PR:** #7

### P-3 The plan amended for one stack
- **Goal:** The plan and [CLAUDE.md](../CLAUDE.md) say how the MVP is built as one stack
  (D-012).
- **Depends on:** nothing. It is the bottom of the stack.
- **Done when:** the stack's order and its two tracks are in this plan; F-001 says how CI
  runs; CLAUDE.md says how an item in the stack is picked up.
- **PR:** #2

---

## Spikes

### S-1 Services and accounts
- [The spike](spikes/S-1-services-and-accounts.md). **Verify:** Mac mini.
- **Blocks:** F-016, F-030.
- **Result:** [findings](spikes/S-1/findings.md). What a restart does is still open, and is
  found out in C-1.
- **PR:** #138

### S-2 Storage and privacy
- [The spike](spikes/S-2-storage-and-privacy.md). **Verify:** Mac mini.
- **Blocks:** F-041, F-042, F-043.
- **Result:** [findings](spikes/S-2/findings.md).
- **PR:** #169

### S-3 Desktop session
- [The spike](spikes/S-3-desktop-session.md). **Verify:** Mac mini.
- **Blocks:** nothing in the MVP, but its place is right after C-1: Nick needs UI tests of
  Mac apps soon, and those need a desktop.
- **Result:** [findings](spikes/S-3/findings.md). They turned the `gui` outline into a spec, and M6
  is built from it.
- **PR:** #157, #161

### P-2 Specs amended from the spikes
- **Goal:** Each spike's findings turned into spec changes.
- **Depends on:** the spike. One pull request per spike.
- **Done when:** every "To be checked" line the spike answers is replaced by a rule or
  removed, and any work item the answer changes is updated here.
- **PR:** #151 and #158 after S-1 and the first day of C-1, #186 after S-2 (P-20), #161 after S-3

---

## M1 One runner, end to end

On the Mac mini, with an existing account and the default storage root:
`fartlek add owner/repo` produces a runner that runs a real job.

### F-010 GitHub client
- **Goal:** The calls in [github/spec.md](github/spec.md) for repositories, and the fake
  GitHub that answers them.
- **Rules:** GH-10 to GH-12, GH-20 to GH-23, GH-30, GH-32 to GH-34, GH-40.
- **Depends on:** F-001. **Verify:** anywhere.
- **Done when:** each call works against the fake; each refusal in GH-30 to GH-34 has a
  test showing the message a person would read; retries follow GH-22.
- **PR:** #17

### F-011 Signing in
- **Goal:** `fartlek auth status`, `login --with-token` and `logout`.
- **Rules:** GH-1 to GH-7.
- **Depends on:** F-004, F-010. **Verify:** anywhere; the keychain part on macOS.
- **Done when:** each token source in GH-1 is found in order, with a test per source;
  a token never appears in any output, checked by a test that greps for it.
- **PR:** #18, part `b` #177

### F-012 Runner packages
- **Goal:** Find, download, verify and cache GitHub's runner.
- **Rules:** RUN-10 to RUN-13, RUN-15.
- **Depends on:** F-005, F-006. **Verify:** anywhere, against a fake release server; one
  test against the real release, run on demand.
- **Done when:** a tampered package is refused and deleted; two installs at once download
  once; old versions are pruned; the facts under "Packages" in
  [runners/upstream.md](runners/upstream.md) are confirmed or corrected.
- **PR:** #19

### F-013 Runner records and listing
- **Goal:** Runners exist in the store and the API, and can be listed, before they can do
  anything.
- **Rules:** RUN-1 to RUN-6, RUN-90, RUN-91, RUN-93; the registration count of RUN-68.
- **Depends on:** F-007. **Verify:** anywhere.
- **Done when:** `fartlek.runners.v1` has get, list and watch; every validation rule has
  a test in `fartlek-core`; `fartlek ls` and `fartlek status` show simulated runners as
  tables and as JSON. Creating a record without installing anything is in the
  simulation service; `CreateRunner` came with F-015.
- **PR:** #20

### F-014 Existing accounts
- **Goal:** Record an existing user as an account, with the checks that keep it safe.
- **Rules:** ACC-2 to ACC-4, ACC-10 to ACC-14, ACC-26, ACC-27.
- **Depends on:** F-007. **Verify:** anywhere; the group checks on macOS.
- **Done when:** `fartlek account adopt`, `ls` and `rm` work; root, an administrator and
  a member of the control group are each refused as the spec says.
- **PR:** #21, part `b` #152

### F-015 Installing and registering
- **Goal:** `fartlek add` works end to end in simulation.
- **Rules:** RUN-14, RUN-20 to RUN-25, RUN-44, DMN-35, CLI-50, CLI-51.
- **Depends on:** F-010, F-011, F-012, F-013, F-014, P-1. **Verify:** anywhere.
- **Done when:** in simulation, `fartlek add owner/repo` gets a token from the fake
  GitHub, the daemon unpacks and configures as the account, and the runner is listed as
  `stopped`; the token appears in no file, log or process list, checked by a test; a
  refused registration leaves nothing behind.
- **PR:** #22, #23, #24, part `b` #154, part `c` #159

### F-016 Services on macOS
- **Goal:** A registered runner runs as a launchd service, through the shim.
- **Rules:** RUN-30 to RUN-36, RUN-44, DMN-6.
- **Depends on:** F-015, S-1 and its P-2. **Verify:** macOS.
- **Done when:** on a throwaway Mac, a runner's service starts, restarts after its
  process is killed, gives up after repeated deaths, and stops within 30 seconds;
  `fartlek start` and `fartlek stop --now` drive it; the shim refuses to run as root.
- **PR:** #25, #26, #27, #28, part `b` #155

### F-017 Logs
- **Goal:** Capture, rotate and show a runner's output.
- **Rules:** RUN-70 to RUN-73.
- **Depends on:** F-016 for real output; buildable against simulation first.
  **Verify:** anywhere.
- **Done when:** `fartlek logs <name>` prints, follows and starts where asked; rotation
  happens at the size limit and following survives it.
- **PR:** #29, #30, #31, #262

### F-018 Jobs, live state and draining
- **Goal:** Know when a runner is busy, keep a history of its jobs, and stop it politely.
- **Rules:** RUN-50 to RUN-54, RUN-80 to RUN-84.
- **Depends on:** F-017. **Verify:** anywhere, with recorded real runner output as
  fixtures.
- **Done when:** recorded output produces the right states and history; unrecognised
  lines change nothing; `fartlek stop` drains and `--now` does not; `fartlek jobs` lists
  history.
- **PR:** #32, #33, #34

### F-019 Removing and repairing
- **Goal:** `fartlek rm` and `fartlek repair`.
- **Rules:** RUN-42, RUN-60 to RUN-69, CLI-20 to CLI-22.
- **Depends on:** F-016, P-1. **Verify:** anywhere; directory deletion on macOS.
- **Done when:** removal succeeds from every state a runner can be in, including after a
  failure halfway; with GitHub unreachable it stops before deleting anything; `--local`
  prints what it left on GitHub; a symbolic link planted in a runner's directory is not
  followed by root, proven by a test.
- **Changed by:** P-6 and F-022. Building this item showed that the removal token was
  handed to a script a job could have changed. RUN-25, RUN-60, RUN-61, RUN-67 and RUN-69
  are withdrawn, and F-022 rebuilds removal on what this item made.
- **PR:** #35, #36, #37, #38

### P-6 Removal without a token
- **Goal:** The daemon is never handed a token to remove a runner, and Fartlek can tell
  a registration it made from anything else under the same name.
- **Depends on:** F-019, which found the hole.
- **Done when:** D-013 is recorded; RUN-94 to RUN-98 replace RUN-60, RUN-61, RUN-67 and
  RUN-69; RUN-26 to RUN-29 replace RUN-25 and say how a registration is marked and made
  again; a TLA+ model follows the new order and checks that a runner something else
  registered is never removed; [runners/upstream.md](runners/upstream.md) says what
  GitHub's runner does when its registration is gone; F-022 is in this plan.
- **Result:** the new model holds with 245,571 distinct states. It no longer needs
  RUN-45, which stays for a reason [runners/lifecycle.md](runners/lifecycle.md) gives.
  The new model was first put in `specs/runners/next/`, beside the old one, because a
  test ties the code's step names to the old one's file. P-7 moved it into place after
  F-022.
- **PR:** #39

### F-022 Removal through the API only
- **Goal:** A runner is removed without the daemon ever holding a token, and Fartlek
  never removes a registration it did not make.
- **Rules:** RUN-26 to RUN-29, RUN-94 to RUN-98, GH-23 to GH-25. RUN-62 to RUN-66 and
  RUN-68 are proven again under the new order.
- **Depends on:** F-019, P-6. **Verify:** anywhere; directory deletion on macOS.
- **Done when:**
  - every registration carries the runner's mark, the record keeps it and `status` shows
    it; a label that starts with `fartlek-` is refused wherever labels are given;
  - `fartlek rm` finds the registration by name and mark, removes it through the API and
    only then asks the daemon for the rest;
  - the daemon's removal takes no token and starts no program from the runner's
    directory; its steps are named as they are in the model in `specs/runners/next/`,
    and the test that ties them to `specs/runners/lifecycle.tla` still passes; the API
    has no removal token, and neither the GitHub client nor the fake GitHub knows the
    removal-token call;
  - a runner of the same name without the mark is left alone by `rm` and by `repair`, and
    each says so; `repair --replace` takes the name over;
  - `repair` removes the runner's own earlier registration through the API before it
    registers again;
  - a busy runner removed with `--now` is stopped before its registration is removed; a
    refusal from GitHub leaves the runner as it was;
  - a runner whose account's user no longer exists is removed, with and without
    `--local`; the platform seam can run a program under a user id that has no user, and
    the fake platform does;
  - a removal interrupted at any step is finished by running `fartlek rm` again; the
    cases match the model in `specs/runners/next/`, `ForeignUntouched` included.
- **PR:** #40, #41, #42, #43

### P-7 The model follows the code
- **Goal:** One model again, showing removal as it is built.
- **Depends on:** F-022.
- **Done when:** the files in `specs/runners/next/` have replaced `lifecycle.tla`,
  `lifecycle.cfg` and `lifecycle.md`, and the directory is gone; CI checks one model;
  the test that ties the code's step names to the model passes against it;
  [runners/spec.md](runners/spec.md) points at one model.
- **Result:** done. The model F-022 was built against, which was in
  `specs/runners/next/`, is now [runners/lifecycle.tla](runners/lifecycle.tla).
- **PR:** #44

### F-020 Reconciling
- **Goal:** The daemon makes the machine match the store, at start and continuously.
- **Rules:** DMN-7, RUN-40, RUN-41, RUN-43, RUN-45.
- **Depends on:** F-016, F-019, F-022, P-1. **Verify:** anywhere; once on macOS.
- **Done when:** a runner whose service was removed behind the daemon's back is started
  again; a service with no runner is removed; a service Fartlek did not create is left
  alone; the cases match the TLA+ model.
- **PR:** #45, #46

### F-021 The daemon as a system service
- **Goal:** `fartlek daemon install`, `uninstall`, `status` and `restart` on macOS.
- **Rules:** DMN-2, CLI-14, CLI-52, REL-1, REL-2.
- **Depends on:** F-016. **Verify:** macOS.
- **Done when:** after `sudo fartlek daemon install` the daemon is running and comes back
  after a restart of the machine; `uninstall` leaves no service behind; runners keep
  running across `daemon restart`; a build can be installed on a Mac with one command.
- **PR:** #47, #48, part `b` #156

### P-8 Clarifications from M1
- **Goal:** What building M1 showed the specs left open, written down.
- **Depends on:** F-021a.
- **Done when:** each reading an implementer had to take from F-010 to F-022 is a rule or
  a clearer sentence in a spec; what the macOS track has to pick up is in this plan; what
  has not been proven is listed.
- **Result:** new rules DMN-8, DMN-9, DMN-45, CLI-9, CLI-57, GH-8, GH-9, GH-35, RUN-46,
  RUN-47, RUN-74 to RUN-77 and ACC-5 say what was already built. ACC-45 is new work, for
  F-032a. D-014 and DMN-13 answer the question F-021a asked, and F-024 builds them. No
  rule was withdrawn.
- **PR:** #49

### F-023 Tests named for what P-8 wrote down
- **Goal:** Every rule P-8 numbered has a test that names it, and every sentence P-8 made
  clearer is true of the code.
- **Rules:** DMN-8, DMN-9, DMN-45, CLI-9, CLI-57, GH-8, GH-9, GH-35, RUN-46, RUN-47,
  RUN-74 to RUN-77, ACC-5.
- **Depends on:** P-8. **Verify:** anywhere.
- **Done when:** each of those rules has a test with its number in its name, by renaming
  a test that already proves it or by adding one; each sentence P-8 added to DMN-7,
  CLI-20, CLI-52, GH-22, GH-25, RUN-5, RUN-10, RUN-11, RUN-13, RUN-26, RUN-27, RUN-30, RUN-31,
  RUN-35, RUN-36, RUN-40, RUN-51, RUN-52, RUN-63, RUN-65, RUN-70, RUN-80, RUN-81, RUN-83,
  RUN-98, ACC-4, ACC-11 and ACC-13 is checked against the code and has a test; where the
  code does something else than P-8 wrote, the pull request says so and changes
  nothing, because then the spec is wrong and changes first.
- **PR:** #50

### P-9 P-8 corrected
- **Goal:** The specs say what the code does, where F-023 showed that P-8 did not.
- **Depends on:** F-023.
- **Done when:** each of the eighteen places F-023 listed is corrected in the spec, or is
  a rule for F-025 where the code was the one at fault; F-057 no longer asks for what
  F-019 had already built.
- **Result:** fifteen sentences corrected in DMN-8, DMN-9, DMN-45, CLI-9, CLI-20, GH-22,
  GH-35, RUN-10, RUN-13, RUN-31, RUN-46, RUN-51, RUN-74, RUN-76 and RUN-77, and one row
  of the calls table. Two were the code's fault and are now rules: RUN-48, because
  taking over a directory of no runner loses what was in it, and ACC-5 by user id.
  CLI-15 writes down how a command for several names ends.
- **PR:** #51

### F-025 What F-023 found, fixed
- **Goal:** The two places where F-023 found the code at fault are put right.
- **Rules:** RUN-48, ACC-5, CLI-15.
- **Depends on:** P-9. **Verify:** anywhere.
- **Done when:** `fartlek add` refuses a name whose directory is there and belongs to no
  runner, the directory and what is in it are as they were, and the message says where
  it is; an operating-system user that is already an account cannot be adopted again
  under another name for the same user id; CLI-15 has a test with its number, for some
  failing and for all failing; the tests F-023 named for RUN-46 and ACC-5 prove the
  whole rule.
- **PR:** #52

### F-024 The daemon runs an installed copy
- **Goal:** Nothing that anybody but root can change is ever run as root, and Fartlek
  can still be installed with Homebrew or from a home directory.
- **Rules:** DMN-13.
- **Depends on:** F-021a, P-8. **Verify:** anywhere; the real place on macOS in F-021b.
- **Done when:** `daemon install` copies the program through the platform seam to the
  place `Layout` names, and the installed service runs the copy; the fake platform does
  so inside its directory; installing again replaces the copy and restarts the daemon;
  `uninstall` deletes the copy; `install` no longer refuses a program that others can
  change, and does refuse when the place for the copy can be changed by others;
  `daemon status` shows the installed copy's path and version beside the client's.
- **PR:** #53

### P-10 Uninstalling and upgrading, after D-014
- **Goal:** The rules that D-014 made wrong are right again.
- **Depends on:** F-024, which found them.
- **Done when:** DMN-61 names the command that really brings a daemon level with a newer
  client; a rule says what `daemon uninstall` does while runners have services; the
  readings F-025 took for CLI-15 and RUN-48 are in the specs.
- **Result:** DMN-61 corrected, DMN-14 and ACC-46 new. F-026 builds DMN-14 and DMN-61.
- **PR:** #54

### F-026 Uninstalling and upgrading, put right
- **Goal:** Nobody is told to run a command that does not help, and nothing of Fartlek's
  is left running with nothing to look after it.
- **Rules:** DMN-14, DMN-61.
- **Depends on:** P-10. **Verify:** anywhere.
- **Done when:** the warning for a client newer than the daemon names
  `sudo fartlek daemon install`, and for a daemon newer than the client says to upgrade
  the client; `daemon uninstall` refuses while a runner has a service, names those
  runners and the command that stops them, and changes nothing; with every runner
  stopped it removes the service and the copy and says that the stopped runners are
  still in the store; `--dry-run` says the same without changing anything.
- **PR:** #55

### C-1 The first real runner
- **Who:** Nick with Opus. **Verify:** Mac mini.
- **Done when:** on the Mac mini, a runner added to a scratch repository with
  `fartlek add` runs a real workflow, is still there after a restart, and is gone from
  the machine and from GitHub after `fartlek rm`. What happened, including everything
  that went wrong, is written to `specs/evidence/C-1.md`. One of the jobs runs a UI test in
  the iOS simulator, which S-1 left open.
- **Result so far:** [evidence/C-1.md](evidence/C-1.md). Real jobs run, that UI test
  included, and the runner came back after a restart. The removal is still to come.
- **PR:** #160, #178

---

## M2 Accounts

### F-030 Managed accounts on macOS
- **Rules:** ACC-1, ACC-20 to ACC-25.
- **Depends on:** F-014, S-1 and its P-2. **Verify:** macOS.
- **Done when:** `fartlek account create` and `rm` make and delete a hidden user as S-1
  found; running either twice, or after a failure halfway, finishes the job.
- **PR:** #56, #57, #58, #168

### F-031 A runner's environment
- **Rules:** RUN-33, RUN-34, RUN-3 for `env`, ACC-30, ACC-31.
- **Depends on:** F-016. **Verify:** anywhere; once on macOS.
- **Done when:** a job's environment contains exactly what the spec lists, proven by a
  job that prints it; nothing from the daemon's or the caller's environment appears.
- **PR:** #59

### F-032 Isolation, proven
- **Rules:** ACC-40 to ACC-46.
- **Depends on:** F-030. **Verify:** macOS.
- **Done when:** on a throwaway Mac, a process running as a runner's account fails to
  read another account's runner directory, the daemon's state and the daemon's socket,
  and fails to use `sudo`; `doctor` reports each weakness in ACC-43 when one is planted;
  `fartlek add` warns, and `doctor` reports, when runners for different targets share an
  account (ACC-44, in part `a`); `doctor` reports a runner whose directory belongs to
  another user id than its account's user now has (ACC-45, in part `a`), and two accounts
  whose users have the same id (ACC-46, in part `a`).
- **PR:** #60, #61

### C-2 A real job under a managed account
- **Who:** Nick with Opus. **Verify:** Mac mini.
- **Done when:** one of Nick's real workflows passes on a runner under a managed account.
  Whatever it needed that the account lacked is written to `specs/evidence/C-2.md` and
  becomes a spec change or a documented limit.
- **Result so far:** [evidence/C-2.md](evidence/C-2.md). On GitHub's Mac a managed account is made and
  deleted, and a UI test passes under it. None of Nick's workflows has run under one yet.
- **PR:** #178

---

## M3 Storage

### P-11 Clarifications from M2
- **Goal:** What building M2 showed the specs left open, written down.
- **Depends on:** F-032a.
- **Done when:** each reading an implementer took in F-026, F-030a, F-031 and F-032a is a
  clearer sentence or a rule; the decisions' table lists D-013 and D-014; the two
  commands the CLI lacked for RUN-3 and ACC-30 are in its table.
- **Result:** RUN-49 is new, for F-027. Sentences added to ACC-21, ACC-24, ACC-25,
  ACC-30, ACC-31, RUN-3 and DMN-14. `fartlek env` and `fartlek account path` are in the
  CLI's table, for F-052.
- **PR:** #62

### F-027 What M2 found, fixed
- **Goal:** The fix a finding names works, and an uninstall cannot be overtaken.
- **Rules:** RUN-49, DMN-14.
- **Depends on:** P-11. **Verify:** anywhere.
- **Done when:** `fartlek repair` takes a runner that has not failed when ACC-45 reports
  it, and refuses every other runner that has not failed, as before; the finding names a
  command that then works; `daemon uninstall` looks for runners' services again after
  the daemon has stopped and before the copy is deleted, proven by an operation that
  makes a service in between; every sentence P-11 added to ACC-21, ACC-24, ACC-25,
  ACC-30, ACC-31 and RUN-3 has a test, and where the code does something else the pull
  request says so and changes nothing.
- **PR:** #63

### F-040 The storage root
- **Rules:** STO-1 to STO-4, STO-10 to STO-14.
- **Depends on:** F-013. **Verify:** anywhere, with the fake platform's volumes.
- **Done when:** `fartlek storage init` and `status` work; each refusal in STO-12 has a
  test; the layout matches the spec; the storage root's directories are made by this
  item's code and never by a package download, which makes `data` today (STO-21);
  `daemon uninstall` names the storage root that is in use when it says what it left.
- **PR:** #64, #65, #66

### F-041 Availability
- **Rules:** STO-20 to STO-25, RUN-36.
- **Depends on:** F-040, F-020, S-2 and its P-2. **Verify:** anywhere for the rules;
  macOS for mount events.
- **Done when:** with the volume absent, runners are `blocked` and nothing is created at
  its path; when it appears they start; when it disappears they are stopped and marked;
  availability is known before the daemon first reconciles, so that a runner whose
  volume is absent is `blocked` and never `registration-lost`, and it is checked before
  a service is started.
- **PR:** #67, #68, #69

### F-042 Storage checks
- **Rules:** STO-30 to STO-35.
- **Depends on:** F-041. **Verify:** macOS, then Mac mini.
- **Done when:** each check reports correctly on a machine where its condition is true
  and one where it is false, and names the fix S-2 found.
- **PR:** #70, #73

### F-043 Homes on storage
- **Rules:** ACC-23, ACC-28, STO-3.
- **Depends on:** F-030, F-040. **Verify:** macOS.
- **Done when:** a managed account's home is on the storage root and a job's caches land
  there; an existing account whose home is elsewhere gets the warning.
- **PR:** #78

### P-17 Storage on a real Mac
- **Goal:** Nick asked for external storage now. What S-2 can show without the mini is in
  the specs, and what is left of M3 is split so that only the advice waits for the mini.
- **Depends on:** S-2, as far as GitHub's own Mac could answer it.
- **Result:** STO-12 is stricter: a directory that a runner's user could replace is
  refused, whatever lets them. It names the command that turns ownership on. F-040b and
  F-042c are new.
- **PR:** #170

### F-041b Mounts on macOS
- **Rules:** STO-23, STO-20, STO-21.
- **Depends on:** P-17. **Verify:** macOS.
- **Done when:** on GitHub's Mac the daemon is told when a disk image is attached and
  detached, without waiting for its next look.
- **PR:** #171

### F-040b Nobody can put another directory in the storage root's place
- **Rules:** STO-12.
- **Depends on:** F-041b. **Verify:** anywhere; the command on macOS.
- **Done when:** each way in which somebody who is no administrator could replace the
  directory is refused, with the command that puts it right; on GitHub's Mac those
  commands, and the one that turns ownership on, do what the refusal says.
- **PR:** #173

### F-042b The checks on macOS
- **Rules:** STO-31 to STO-35.
- **Depends on:** F-040b. **Verify:** macOS.
- **Done when:** on GitHub's Mac each check is right about the Mac's own disk and about a
  disk image, encrypted ones included, and the installed daemon chooses a storage root on
  an image, notices when it goes and comes back, and makes nothing in its place.
- **PR:** #174

### P-20 What S-2 found
- **Goal:** S-2's findings from the Mac mini turned into spec changes (P-2).
- **Depends on:** S-2.
- **Result:** STO-32, STO-33 and STO-35 name what a person has to do. STO-33 also covers what
  the checks cannot reach without the permission.
- **PR:** #186

### F-042c What S-2 found, said
- **Rules:** STO-32, STO-33, STO-35.
- **Depends on:** F-042b, P-20. **Verify:** anywhere, then in C-3.
- **Done when:** `after_s_2.rs` is gone: each check names the setting, the permission and
  the program that S-2 found; choosing a storage root and STO-30 name the permission when
  the privacy system hides the marker; what macOS 27 says of a setting that is not there is
  understood; and the README says how to use an external disk.
- **PR:** #187

### P-21 Nothing for launchd on the storage root
- **Goal:** Runners start from an external volume on a real Mac. In C-3 none did: launchd
  may not open a service's log there, whatever Fartlek's program is allowed.
- **Depends on:** P-20.
- **Result:** STO-27 is new. RUN-31, RUN-70, RUN-74 and DMN-12 say where the service starts
  and where what it prints goes. S-2's findings say what the spike had missed.
- **PR:** #190

### F-042d Runners start from an external volume
- **Rules:** STO-27, RUN-31, RUN-70, RUN-74, DMN-12, DMN-15.
- **Depends on:** F-042c, P-21. **Verify:** anywhere and on GitHub's Mac, then in C-3.
- **Done when:** nothing that a runner's service gives the service manager is on the storage
  root; the shim starts GitHub's runner in its directory, also for a service that an older
  Fartlek made; removing a runner deletes what was captured, and `daemon uninstall` leaves
  nothing of it; and on GitHub's Mac a service that launchd runs does the same.
- **PR:** #191

### P-23 The brand and the design guide
- **Goal:** Nick asked for a brand and a design guide, for the site and for whatever else
  people see of Fartlek.
- **Depends on:** nothing.
- **Result:** [`brand/`](../brand/README.md) is new: the guide, the logo, the fonts, and the
  colours, type and spacing as CSS. No spec changes. The TUI keeps the terminal's own colours
  (TUI-7), and the brand keeps clear of the colours that mean something (TUI-10, TUI-11).
- **PR:** #197

### P-28 Even letters in the logo
- **Goal:** Nick did not like the stretched and squeezed letters of the wordmark, and chose
  the terminal's typeface in their place.
- **Depends on:** P-23.
- **Result:** the wordmark and the lockup are drawn from JetBrains Mono, and the link preview
  and the guide follow. The mark is as it was. No spec changes.
- **PR:** #231

### C-3 The external volume, for real
- **Who:** Nick with Opus. **Verify:** Mac mini.
- **Done when:** with the storage root on the external volume: runners come up after a
  restart with nobody signed in; ejecting the volume blocks them; attaching it resumes
  them; a real job's workspace and caches are on the volume; and all of that still holds
  after an upgrade, without allowing the program again. Written to
  `specs/evidence/C-3.md`.

---

## M4 Many runners, organisations, the file

### P-12 Clarifications from M3, and P-11 corrected
- **Goal:** The specs say what M3 built, P-11's mistakes are corrected, and a lost disk
  has a way out.
- **Depends on:** F-043a. F-027 found the mistakes; F-041a found the missing way out.
- **Done when:** the five places F-027 listed are corrected; what F-040 to F-042a read is
  in the storage spec; the model has the repair of RUN-49; a rule says how runners and
  accounts are removed when their volume is gone for good.
- **Result:** STO-26 is new, for F-028. Corrected: ACC-21, ACC-24, ACC-25, ACC-31, RUN-3
  and the `.env` line of `upstream.md`. The model has `ReqRepair` and holds with 257,215
  distinct states. "Not proven yet" loses its first row: the real release was checked.
- **PR:** #82

### F-028 What M3 found, fixed
- **Goal:** A lost disk has a way out, only Fartlek's own users have their programs
  ended, and no advice is given that nobody has tried.
- **Rules:** STO-26, ACC-24, STO-12.
- **Depends on:** P-12. **Verify:** anywhere.
- **Done when:** with storage unavailable, `fartlek rm --leave-data` and
  `fartlek account rm --leave-data` remove a runner and a managed account and leave
  every file where it is, ask first, and say what they left; both are refused while
  storage is available; after them another storage root can be chosen; a user without
  Fartlek's mark never has what it runs ended, whatever its name and id; `storage init`
  no longer names `diskutil enableOwnership`; every sentence P-12 added to STO-22,
  STO-23, STO-24, ACC-21, ACC-25, ACC-31, RUN-3 and RUN-49 has a test, and where the
  code does something else the pull request says so and changes nothing.
- **PR:** #83

### P-13 Tracks, two tests that failed by luck, and a gap in what a runner said
- Planning only. D-015 records how the stack has been built since F-028: four tracks
  side by side, joined into one order. DMN-4 says what the libraries under the daemon
  may read. RUN-99 says what holds when the daemon missed part of a runner's output.
  F-029 and F-058 are added. "Not proven yet" gains what the tracks could not show.
- **PR:** #104

### F-029 Two tests that failed by luck
- **Goal:** No check fails because of how many threads happened to run, or because of
  the moment at which a file was looked at.
- **Rules:** DMN-4, DMN-6, DMN-8, RUN-70, RUN-81.
- **Depends on:** P-13. **Verify:** anywhere.
- **Done when:** the test of DMN-4 lets the C library read
  `/sys/devices/system/cpu/online`, which it does when it counts processors, and lets
  through nothing else that is new; it still complains when that file is written to and
  when another file beside it is read; it makes the read happen on every run. Every test
  that gives a pretend runner an order writes the order aside and renames it, through one
  helper, and a test shows that an order is never seen half written. The two tests that
  failed on 2026-12-30, of DMN-4 and of a runner that goes on without the daemon, each
  pass 300 times in a row with 8 at once on a loaded machine, and the pull request gives
  the counts before and after.
- **PR:** #105

### F-058 A runner that may be busy
- **Goal:** A job is never cancelled because the daemon missed its start.
- **Rules:** RUN-99.
- **Depends on:** P-13. **Verify:** anywhere.
- **Done when:** in simulation, a runner that starts a job and then prints more than its
  logs keep, while no daemon runs, is shown as `busy` by the next daemon; `stop` without
  `--now` waits; `rm` without `--now` is refused; `status` says what was missed and since
  when. The same holds when its output cannot be read. A start line, an end line and the
  listening line after the gap each settle it, with a test for each. The history gains no
  job that nobody heard start.
- **PR:** #112, #116

### P-14 What the tracks found
- Planning only. F-028 checked every sentence P-12 added and found five that the code
  does not do. Four are corrected here: STO-22, the order of `stopped` and `blocked` in
  STO-24, ACC-21 and ACC-25. The fifth is the code's fault and becomes F-059. The readings
  that the four tracks took are written into the specs they belong to.
  Where a track noticed that the code and a rule disagree and the rule should win, there
  is an item: F-068 to F-072. DMN-15 is new: `daemon uninstall` deletes the state
  directory when nothing is left in it. CFG-22 gains the two rows it lacked, for an
  account that is in the file and on the machine and is not the same. D-015's order is
  corrected: the file comes after the TUI. `CLAUDE.md` gains what three failed checks
  taught.
  The readings that F-053 and F-054 took are in the config spec, and CFG-22 now lets
  `apply` choose a storage root that can still be chosen.
- **PR:** #110

### F-059 A process that outlived its storage
- **Goal:** No runner goes on with files it lost.
- **Rules:** STO-24.
- **Depends on:** F-041, F-028, P-14. **Verify:** anywhere.
- **Done when:** in simulation, a runner whose storage went away and came back before the
  daemon looked at the runner is stopped at that look and started again, and its log says
  that its storage had gone; the same after the daemon was restarted in between, if the
  storage was gone when the old daemon last looked; a runner started after the storage
  came back is left alone; the test
  `sto_24_a_process_goes_on_if_the_storage_is_back_before_its_runner_is_looked_at`, which
  records what the code did, is replaced by one that shows the rule.
- **PR:** #118

### F-068 Two changes at once, and dry runs that ask
- **Goal:** No change to a runner's variables is undone by another made at the same
  moment, and a dry run finds what the real command would find.
- **Rules:** RUN-3, CLI-22.
- **Depends on:** F-052, F-057, P-14. **Verify:** anywhere.
- **Done when:** two `fartlek env` commands that set different variables of one runner
  at the same moment both hold afterwards, shown by a test that makes them overlap on
  purpose and not by luck; `env --dry-run` and `account path --dry-run` ask the daemon
  and are refused where the real command would be, for a runner that another operation
  is changing and for a name that does not exist; a daemon too old to answer that is
  told apart, as `add --dry-run` does it; the pull request lists every other command
  that takes `--dry-run`, says whether it asks the daemon, and changes none of them.
- **PR:** #121

### F-069 Stopping what has nothing to stop, and what cannot wait
- **Goal:** `stop --all` succeeds when everything that ran was stopped, and `--now` is
  never kept waiting behind installations.
- **Rules:** CLI-30, RUN-92.
- **Depends on:** F-051, P-14. **Verify:** anywhere.
- **Done when:** on a machine with a failed runner, `stop --all` and `stop` of its pool
  stop the others, leave the failed one alone, say so with `--verbose` and end with 0;
  `stop` of the failed runner by its own name is refused as before; `start --all` with a
  failed runner still ends with 5; while 4 runners are being installed, `stop --now` of
  a fifth begins at once, and a plain `stop` waits for its place as before.
- **PR:** #124

### F-070 Uninstalling leaves nothing
- **Goal:** After the steps of CLI-55 nothing of Fartlek is on the machine.
- **Rules:** DMN-15, CLI-55.
- **Depends on:** F-026, F-055, P-14. **Verify:** anywhere; the real directories in
  F-021b.
- **Done when:** in simulation, after `rm --all`, `account rm` for each managed account
  and `daemon uninstall`, the pretend machine's state directory is gone, and `doctor`
  says that nothing is left and names no directory; with a stopped runner still in the
  store, with an account, and with a directory in the storage root that belongs to no
  runner, `uninstall` leaves the state directory, says what is in it and names the
  command for each; a storage root somewhere else loses what Fartlek wrote there and
  keeps its directory; a test plants a link inside a directory that a runner's account
  could write to and shows that nothing is deleted through it.
- **PR:** #125, #126

### F-071 Free space in the header
- **Goal:** The dashboard shows how much room the storage root has, as the spec's
  picture does.
- **Rules:** TUI-20, TUI-11, STO-34.
- **Depends on:** F-061, F-042, P-14. **Verify:** anywhere.
- **Done when:** what `Watch` sends about storage says how much room there is, measured
  through the platform seam without starting a process, and sent again at least once a
  minute while it changes and somebody watches; the fake platform can be told how much
  room there is; the header shows it, and below STO-34's threshold it is amber with what
  to do, each with a snapshot; a daemon too old to say it leaves the header as it is
  today.
- **PR:** #149, #150, #153

### F-072 Tests the tracks left thin
- **Goal:** What the tracks tested too little, or by luck, is tested.
- **Rules:** CLI-31, CLI-42, CLI-54, DMN-23, DMN-50, RUN-70, STO-26.
- **Depends on:** F-051, F-056, F-057. **Verify:** anywhere.
- **Done when:** the completion test's snapshot lists every option that takes a value,
  with the kind of name it completes or that it completes none, so that a new option
  which names something and is not mapped is seen in review; `jobs --watch` with a
  pool's name has a test; `setup` without any token has a test in simulation that shows
  what it does: the steps before the sign-in are done, it ends with the exit code that
  CLI-12 gives a missing sign-in, and run again after signing in it goes on from there;
  the test `dmn_23_dmn_50_accounts_are_watched_and_changes_are_logged_with_who_made_them`
  waits for the line it reads and passes 300 times in a row with 16 at once; the test
  `run_70_dmn_6_what_a_runner_prints_while_no_daemon_runs_is_kept`, and the helper
  `expect_lines` beside it, join the pieces of a line that was logged in two because its
  runner was interrupted in the middle of it, which RUN-70 allows, and the test passes
  300 times in a row with 8 at once on a loaded machine (F-029 saw it fail 29 times in
  300); no test in `unplugged.rs` acts on a runner while the daemon may still be putting
  it in order after its storage went: each waits until the daemon is done with the
  runner, through one helper, and
  `sto_26_what_goes_wrong_with_leave_data_says_so_with_the_same_option`, which failed in
  CI on 2026-12-30 because its `rm` was refused for that reason (DMN-41, RUN-45), passes
  300 times in a row with 8 at once on a loaded machine; the test
  `run_31_the_shim_waits_for_a_runner_that_does_not_want_to_stop`, which failed once on
  the build machine for a reason nobody has shown, is run 300 times the same way, and is
  fixed if it fails and left with the count if it does not; the test
  `cli_31_names_are_the_ones_that_the_daemon_has_at_that_moment`, which failed in CI on
  2026-12-30 with no names because a daemon that had just started did not answer within
  the 300 ms that completion gives it (CLI-31), no longer depends on how fast the daemon
  answers: it tells an answer from no answer in time, and passes 300 times in a row with
  8 at once on a loaded machine.
- **PR:** #119, #135, #136

### P-15 What the chains found
- Planning only. The readings of F-058, F-059, F-064 and F-065 are written into the
  specs. F-064 found a fault in the TUI's terminal that can hold a check for half an
  hour: F-073. RUN-83 says what `fartlek jobs <name>` does for a runner that is gone:
  F-075. TUI-60, TUI-24 and TUI-71 say what the TUI shows of what was built beside it,
  which F-066 builds, and TUI-30 what it shows of RUN-99, which F-074 builds. D-015 has
  the order the stack now has.
- **PR:** #127

### F-073 A key pressed while the window changes size
- **Goal:** No key is lost, and no check waits for one for half an hour.
- **Rules:** TUI-7, TUI-81.
- **Depends on:** F-060, F-065, P-15. **Verify:** anywhere.
- **Done when:** a key that reaches the terminal in the same moment as a change of its
  size is acted on without another key being pressed, shown by a test that sends the two
  together 200 times, with the count before the change (F-064 saw the key lost 28 times
  in 60); the pull request says where the key was lost and how that was shown (F-064 took
  it to be the terminal library dropping the terminal's readiness when a resize signal
  arrives with it); every test that drives a terminal fails within a minute, saying what
  it was waiting for, in place of waiting for ever; the Linux and macOS checks have a
  time limit of 20 minutes in the workflow.
- **PR:** #128, #132

### F-074 The TUI and a runner that may be busy
- **Goal:** The TUI says what `status` says about a runner whose output was partly
  missed.
- **Rules:** TUI-30, TUI-50, RUN-99.
- **Depends on:** F-058, F-064, P-15. **Verify:** anywhere.
- **Done when:** a runner that is `busy` or `draining` with no job named is shown by its
  state, on the dashboard and in its view, with a snapshot of each; the overview has
  `status`'s line about the missed output; the questions for stopping, restarting and
  removing such a runner name no job, with a test for each.
- **PR:** #184

### F-075 The jobs of a runner that is gone
- **Goal:** History that was kept can be asked for.
- **Rules:** RUN-83, CLI-12.
- **Depends on:** F-018, F-051, P-15. **Verify:** anywhere.
- **Done when:** `fartlek jobs <name>` lists the jobs of a runner that was removed, and
  says that the runner is gone; a name that has neither a runner nor a history ends with
  6; completion offers no name of a runner that is gone; `--json` has the same jobs.
- **PR:** #185

### P-25 The version in the TUI
- **Goal:** Nick wants to see in the TUI which version is running.
- **Depends on:** nothing.
- **Result:** TUI-26 is new, and TUI-20's picture shows it. F-076 builds it.
- **PR:** #206

### F-076 The version in the header
- **Goal:** A person who looks at the TUI sees which version of Fartlek it is.
- **Rules:** TUI-26, TUI-20, TUI-70.
- **Depends on:** F-061, P-25. **Verify:** anywhere.
- **Done when:** the header and the help show the program's own version, each with a
  snapshot at both sizes; a test at every width from 60 columns shows that the version
  takes no word from the daemon, storage or GitHub; and a test of the real program finds
  there what `fartlek --version` prints.
- **PR:** #207

### F-050 Organisations
- **Rules:** GH-10, GH-11, GH-31; the `group` field.
- **Depends on:** F-015. **Verify:** anywhere.
- **Done when:** `fartlek add <org>` registers an organisation runner in simulation; a
  token without the needed permission gets the message in GH-31.
- **PR:** #79, #81

### F-051 Pools and parallel work
- **Rules:** RUN-92, CFG-3, CLI-30.
- **Depends on:** F-015. **Verify:** anywhere.
- **Done when:** `--count 3` adds three runners that share one download; a pool's name
  works wherever a runner's does; a failure in one does not stop the others; `fartlek rm
  --all` removes every runner, which the removal steps of CLI-55 need.
- **PR:** #88, #90, #95

### F-052 Labels, environment and paths
- **Rules:** RUN-3 for labels; the labels call in [github/spec.md](github/spec.md); the
  commands `fartlek env` and `fartlek account path`, and `--path` for `account create`
  and `adopt`, in [cli/spec.md](cli/spec.md).
- **Depends on:** F-015, F-031. **Verify:** anywhere.
- **Done when:** `fartlek label` changes a runner's labels on GitHub and in the store
  without registering it again; the runner's mark (RUN-26) is still among its labels on
  GitHub after every change; `fartlek env` shows, sets, unsets and clears a runner's
  variables, refuses the names RUN-4 refuses, and says when a change applies;
  `fartlek account path` shows, sets and resets an account's `PATH`. F-031 built both
  in the API; this adds the commands.
- **PR:** #85, #89

### F-053 The file: reading and planning
- **Rules:** CFG-1 to CFG-7, CFG-10, CFG-20 to CFG-25.
- **Depends on:** F-051, F-040, F-014. **Verify:** anywhere.
- **Done when:** every error in CFG-6's form has a snapshot test; each row of the table in
  CFG-22 has a test; planning is pure and lives in `fartlek-core`.
- **PR:** #109, #113, #114

### F-054 The file: applying and exporting
- **Rules:** CFG-30 to CFG-35, CFG-40, CFG-41.
- **Depends on:** F-053, F-019. **Verify:** anywhere.
- **Done when:** applying twice changes nothing the second time; an interrupted apply
  finishes when run again; `export` then `plan` shows no changes.
- **PR:** #115, #117, #134, #137

### F-055 Doctor
- **Rules:** CLI-53, CLI-55, RUN-46, RUN-82, ACC-43, STO-30 to STO-35.
- **Depends on:** F-032, F-042. **Verify:** anywhere, with planted faults; once on Mac mini.
- **Done when:** every check has a healthy and an unhealthy test, and each finding names
  its rule and its fix; a client and an installed daemon of different versions are a
  finding that names `sudo fartlek daemon install` (D-014); after the removal steps in CLI-55, `doctor` reports that nothing
  of Fartlek's is left.
- **PR:** #86, #91

### F-056 Setup
- **Rules:** CLI-54.
- **Depends on:** F-021, F-030, F-040, F-011. **Verify:** anywhere; once on macOS.
- **Done when:** on a machine with nothing, `fartlek setup` leads to a running runner;
  run again, it changes nothing.
- **PR:** #96, #98

### F-057 CLI delights
- **Rules:** the MVP list under "Delights" in [cli/spec.md](cli/spec.md); CLI-31, CLI-42.
- **Depends on:** F-054. **Verify:** anywhere.
- **Done when:** each delight has a snapshot test; completion completes live names within
  half a second; `fartlek add --dry-run` asks the daemon whether it would accept the
  runner, so that it reports a name that is taken or a directory that is in the way
  (RUN-48).
- **PR:** #92, #94, #97

---

## M5 TUI

Built against simulation mode. Can start once F-013 has merged.

### F-060 The shell of the TUI
- **Rules:** TUI-1 to TUI-8, TUI-25, TUI-70, TUI-80, TUI-81.
- **Depends on:** F-013. **Verify:** anywhere.
- **Done when:** `fartlek` opens, draws before the daemon answers, shows help, handles
  resizing and a too-small window, restores the terminal on exit and on panic, and has a
  frame-snapshot harness.
- **PR:** #87, #93

### F-061 Dashboard
- **Rules:** TUI-10 to TUI-12, TUI-20 to TUI-24.
- **Depends on:** F-060. **Done when:** every state in the table has a snapshot; the list
  updates live from `Watch`; filtering, ordering and multi-select each have a key test.
- **PR:** #99, #100, #101

### F-062 Runner view: overview and jobs
- **Rules:** TUI-30, TUI-31. **Depends on:** F-061, F-018.
- **PR:** #102, #103

### F-063 Runner view: logs
- **Rules:** TUI-32, TUI-33. **Depends on:** F-061, F-017.
- **Done when:** following, searching and wrapping work, and a test feeds 100,000 lines
  quickly without the view falling behind or memory growing without bound.
- **PR:** #106, #107

### F-064 Actions
- **Rules:** TUI-50 to TUI-52. **Depends on:** F-061, F-019.
- **PR:** #108, #111, #120

### F-065 Adding a runner
- **Rules:** TUI-40 to TUI-43. **Depends on:** F-061, F-050.
- **PR:** #122, #123

### F-066 Doctor and the palette
- **Rules:** TUI-60, TUI-71, TUI-24. **Depends on:** F-061, F-055, F-073, P-15.
- **Done when:** besides what every item in M5 is done by: the dashboard's count of what
  needs a person includes the machine's findings; with no runners on a machine that has
  not been set up the dashboard names `fartlek setup`; the palette runs `repair`.
- **PR:** #139, #142, #143, #146, #147, #148

### F-067 Demos and the README
- **Rules:** TUI-82.
- **Depends on:** the rest of M5.
- **Done when:** the README shows recorded demos of adding a runner, the dashboard and the
  log view, regenerated by `cargo xtask demo`, and explains installing and first use.
- **PR:** #141

Every item in M5 is verified anywhere, and is done when each rule it names has a frame
snapshot and each key it adds has a test.

---

## M6 Runners with a desktop

A UI test of a Mac app runs on the Mac mini in a runner that Fartlek set up. Nick needs
this soon, so it comes before what is left of the macOS halves of M2 and M3: it needs only
an existing account and the default storage root, and both work. The items are built one
on top of the other, and are not part of the MVP's stack.

### P-16 No option for a shared desktop
- **Goal:** GUI-5 without `--allow-shared-desktop`. Whoever can run `add` is refused as an
  account already (ACC-12), so the option could never have had an effect.
- **PR:** #163

### F-080 A runner that asks for a desktop
- **Rules:** GUI-1 to GUI-3, GUI-5, GUI-6, GUI-9, RUN-2 for `gui`.
- **Depends on:** [gui/spec.md](gui/spec.md) agreed. **Verify:** anywhere.
- **Done when:** `add --gui` and `gui = true` make such a runner in simulation, each
  refusal and warning has a test that shows its message, and a store from before this
  item opens with every runner headless.
- **PR:** #164

### F-081 Signing in and out
- **Rules:** GUI-4, GUI-11, GUI-14, GUI-16.
- **Depends on:** F-080. **Verify:** anywhere.
- **Done when:** the platform seam has `Sessions`, and in simulation a runner blocks when
  its user signs out and comes back when they sign in, also across a restart of the
  daemon and while it drains.
- **PR:** #165

### F-082 The service in the session
- **Rules:** GUI-2, GUI-10, GUI-12, GUI-13, and GUI-4 on a real Mac.
- **Depends on:** F-081, S-3. **Verify:** macOS.
- **Done when:** on GitHub's Mac a test has the daemon start a service in the session of
  the user who is signed in there, which opens a window and prints its environment. After
  that user's job has removed the service, it comes back.
- **PR:** #166

### F-083 What the Mac needs, said
- **Rules:** GUI-7, GUI-8, GUI-15.
- **Depends on:** F-082. **Verify:** anywhere; once on macOS.
- **Done when:** `doctor` and `add --gui` name the command while the Mac still asks for a
  password, say nothing when it does not or when there is no runner with a desktop, and
  the README has its section.
- **PR:** #167

### P-24 A desktop from the TUI
- **Goal:** Nick could not ask for a desktop when adding a runner in the TUI. M6 had given
  that to the command line and the file only, and no rule said so.
- **Depends on:** nothing.
- **Result:** TUI-44 is new. TUI-41 and GUI-1 name it.
- **PR:** #203

### F-084 Adding a runner with a desktop in the TUI
- **Rules:** TUI-44, TUI-41, GUI-1, GUI-3, GUI-6.
- **Depends on:** F-065, F-080, P-24. **Verify:** anywhere.
- **Done when:** in simulation a person adds a runner with a desktop from the TUI, with the
  keys alone; the refusal and the warning each have a test that shows what is said; and the
  form has frame snapshots with a desktop at both sizes.
- **PR:** #205

### C-5 The first UI test of a Mac app
- **Who:** Nick with Opus. **Verify:** Mac mini.
- **Depends on:** F-083.
- **Done when:** a workflow in the scratch repository passes a UI test of a Mac app: with
  the login window on screen, with Nick at work on the screen, after a night in the
  background, and after the runner's user has signed out and in. What happened is in
  `specs/evidence/C-5.md`, and answers what [gui/spec.md](gui/spec.md) has under "To be
  checked".
- **Result so far:** [evidence/C-5.md](evidence/C-5.md). Real jobs run on runners with a desktop. Whether
  they held such a UI test, and what signing out does, is still to come.
- **PR:** #178, #201

---

## M7 Signed alphas

Fartlek is installed on a Mac with `brew install punkstar/tap/fartlek`, signed and
notarised. Nick asked for it on 2026-12-31, before the MVP is done, so that it is tested the
way people will get it. The items are built one on top of the other, and are not part of the
MVP's stack.

### P-18 Signed alphas
- **Goal:** [release/spec.md](release/spec.md) complete for what an alpha needs, D-016 and
  D-017, and these items.
- **PR:** #172

### F-090 An archive that Homebrew installs
- **Rules:** REL-2, REL-17, REL-20, REL-23, REL-25.
- **Depends on:** P-18. **Verify:** anywhere; once on macOS.
- **Done when:** the version is `1.0.0-alpha.1`; `cargo xtask release` checks a version and
  writes the formula; and on GitHub's Mac Homebrew installs the archive, the installed
  program is the one that was built, bit for bit, and each shell has its completion.
- **PR:** #175

### F-091 The signed release
- **Rules:** REL-3, REL-10, REL-11, REL-12, REL-16, REL-19, REL-21, REL-22, REL-24.
- **Depends on:** F-090. H-8 and H-9 before it is merged. **Verify:** what needs no
  credential, in its pull request; the rest in C-6.
- **Done when:** merging a changed version ends in a draft with a signed and notarised
  archive, publishing it updates the tap, and without credentials the run fails and says
  which one is missing.
- **PR:** #176

### F-092 The README for people who install it
- **Rules:** REL-2.
- **Depends on:** C-6's first release. **Verify:** anywhere.
- **Done when:** the README installs Fartlek with Homebrew, upgrades and removes it, and says
  what an alpha is. Building from source moves to its end.
- **PR:** #179, #193, #202

### P-29 Every test before a draft
- Nick asked on 2027-01-01 that the full tests on a Mac run by themselves for a release. Until then
  they ran only when platform code changed, and somebody had to start them by hand. REL-27 says it.
- **PR:** #234

### F-120 Every test before a draft
- **Rules:** REL-27.
- **Depends on:** P-29. **Verify:** its pull request runs the Mac's tests; the rest with the next release.
- **Done when:** a release whose tests fail on the Mac makes no draft.
- **PR:** #235

### C-6 The first alpha
- **Who:** Nick with Opus. **Verify:** Mac mini.
- **Depends on:** F-091.
- **Done when:** `1.0.0-alpha.1` is published and installed on the mini with Homebrew in
  place of the build that is there, the runners go on working, and `1.0.0-alpha.2` has
  replaced it with `brew upgrade` and `sudo fartlek daemon install`. What happened is in
  `specs/evidence/C-6.md`.
- **Result:** [evidence/C-6.md](evidence/C-6.md). Finished.
- **PR:** #181, #189, #200, #204

### P-19 The daemon's log
- Planning only. Nothing said what becomes of `/var/log/fartlek/daemon.log`, and nothing
  makes it smaller, so a daemon that runs for months fills the disk a little at a time.
  DMN-82 says how it is rotated, as RUN-70 does for a runner's log. F-093 builds it. Not
  macOS's own `newsyslog`: launchd opens the file and hands it to the daemon, so the daemon
  would go on writing to the one that was moved away.
- **PR:** #182

### F-093 The daemon's log is rotated
- **Goal:** The daemon's log cannot fill the disk.
- **Rules:** DMN-82.
- **Depends on:** P-19, F-021b. **Verify:** anywhere; once on macOS.
- **Done when:** in simulation, an installed daemon whose log is over the limit goes on in a
  new file, and the 5 newest are kept; a line written while the files change is in one of
  them, whole; a daemon whose output goes elsewhere leaves that file alone; a failure is
  said once and does not stop the daemon; and on GitHub's Mac the daemon that launchd
  started does the same, and `daemon uninstall` leaves none of the files.
- **PR:** #183

---

## The website

Nick asked on 2026-12-31 for a website at fartlek.nickjones.app that lives in this
repository, and for a brand with a design guide. It is no part of the MVP. The items are
built one on top of the other.

### P-22 The monorepo and the website
- **Goal:** [site/spec.md](site/spec.md), D-018 and D-019, the new layout in
  [architecture.md](architecture.md), and these items.
- **PR:** #196

### F-100 The program moves into `app/`
- **Goal:** The repository has the layout in D-018, and the program is what it was.
- **Depends on:** P-22. **Verify:** anywhere; once on macOS.
- **Done when:** the Rust workspace is in `app/`, and `cargo xtask check` passes there with
  every test there was; the API is still compared with the one on `main`, also while `main`
  has it in the old place; every workflow runs as before, and starts for the same changes;
  the archive of a release still holds the licence and the README; `CLAUDE.md` and the
  README say where commands are run.
- **PR:** #198

### F-101 The website
- **Goal:** A person who has never heard of Fartlek learns what it is and installs it.
- **Rules:** SITE-1 to SITE-12.
- **Depends on:** F-100. **Verify:** anywhere; SITE-5 once it is published.
- **Done when:** each rule has a test; `npm run check` in `site/` passes, and GitHub Actions
  runs it when `site/` or `brand/` changes; `site/README.md` says how to work on the site
  and how it is connected to Cloudflare (H-11).
- **PR:** #199

### P-35 Diagrams on the website
- **Goal:** Nick asked on 2027-01-01 for a new front page, for developers, on which moving
  diagrams explain isolation, security, setup and observability at a glance. SITE-2 and
  SITE-13 to SITE-16, what [`brand/`](../brand/README.md) says about diagrams, and the item
  below.
- **PR:** #252

### F-103 A front page that shows how it works
- **Goal:** A developer who glances at the front page knows what happens to a job, what it
  can reach, and what setting Fartlek up takes.
- **Rules:** SITE-1 to SITE-4, SITE-9 to SITE-16.
- **Depends on:** P-35, F-101. **Verify:** anywhere.
- **Done when:** each rule has a test; `npm run check` in `site/` passes; and the page was
  looked at on a phone's width and a wide screen, in light and in dark, moving and still.
- **PR:** #253

### P-36 A scene instead of diagrams
- **Goal:** Nick looked at the page on 2027-01-01 and asked for better than its diagrams, for no
  pause buttons, and for "a love letter to the web" with beautiful visualisations. SITE-11,
  SITE-13 to SITE-17, what [`brand/`](../brand/README.md) says about motion and the scene, and
  the item below.
- **PR:** #258

### F-104 The scene on the front page
- **Goal:** A developer scrolls through one scene, and at each stop sees what Fartlek does.
- **Rules:** SITE-1 to SITE-4, SITE-9 to SITE-17.
- **Depends on:** P-36, F-103. **Verify:** anywhere; once on an iPhone.
- **Done when:** each rule has a test; `npm run check` in `site/` passes; and every chapter was
  looked at on a phone's width and a wide screen, moving, still, and without JavaScript.
- **PR:** #259

### P-37 Ordinary scrolling
- **Goal:** Nick looked at the scene on 2027-01-02: "I love it. I hate scroll jacking though." So
  the scenes stay, each in a section of its own, and the page scrolls as any other. SITE-11,
  SITE-13 to SITE-17, what [`brand/`](../brand/README.md) says about motion, and the item below.
- **PR:** #260

### F-105 A scene in each section
- **Goal:** The front page looks as it did, and scrolling is the reader's own again.
- **Rules:** SITE-10, SITE-11, SITE-13 to SITE-17.
- **Depends on:** P-37, F-104. **Verify:** anywhere; once on an iPhone.
- **Done when:** each rule has a test; `npm run check` in `site/` passes; and every section was
  looked at on a phone's width and a wide screen, moving, still, and without JavaScript.
- **PR:** #261

### P-39 Mac and Linux, both plain to see
- **Goal:** Nick looked at the site on 2027-01-02: "Its not clear that xcode, mac runners are
  supported extremely well. It should show mac + linux support clearly. It goes straight into 'one
  linux job'." So SITE-18, a scene for Mac jobs in SITE-13, and the item below.
- **PR:** #267

### F-106 Mac jobs on the front page
- **Goal:** Somebody who builds apps sees at once that Fartlek is for them, and that it runs Linux
  jobs too.
- **Rules:** SITE-3, SITE-13 to SITE-15, SITE-18.
- **Depends on:** P-39, F-105. **Verify:** anywhere; once on an iPhone.
- **Done when:** each rule has a test; `npm run check` in `site/` passes; and every section that
  changed was looked at on a phone's width and a wide screen.
- **PR:** #268

### P-40 A list of contents, and a terminal that lives
- **Goal:** Nick asked on 2027-01-02 for "a table of contents or something as we're scrolling down
  the site", and for the terminal interface to be "living and animated", in the window of a
  terminal app. Nick agreed to the names of the parts and their order. SITE-16, SITE-19, SITE-20,
  and the item below.

### F-107 The contents and the living terminal
- **Goal:** Somebody sees where they are on the front page, and can try the terminal interface there.
- **Rules:** SITE-10 to SITE-12, SITE-16, SITE-19, SITE-20.
- **Depends on:** P-40, F-106. **Verify:** anywhere; once on an iPhone.
- **Done when:** each rule has a test; `npm run check` in `site/` passes; and both were looked at on
  a phone's width and a wide screen, and used with the keyboard and by touch.
- **PR:** #279

### P-41 Counting visits
- **Goal:** Nick put Umami on the front page on 2027-01-02 (#285), and the browser refused it, as
  SITE-9 then said. SITE-9 now allows that one script, and the item below makes it work.
- **PR:** #287

### F-108 Visits are counted
- **Goal:** The script from `t.nickjones.app` loads and sends its counts, and everything else from
  another address is still refused.
- **Rules:** SITE-9.
- **Depends on:** P-41, F-107. **Verify:** anywhere; once in Umami, by Nick.
- **Done when:** the rule has a test; `npm run check` in `site/` passes; and a browser loaded the
  page and refused nothing that it needs.
- **PR:** #288

---

## M10 Linux runners on the Mac

Nick asked on 2027-01-01 for this to ship now. The first version is F-110 to F-116, built as one stack
in this order. F-117 comes after it.

### P-26 Linux runners
- **Goal:** D-020 and D-021, [linux/spec.md](linux/spec.md), the spike below, and these items.
- **PR:** #214

### S-4 Linux machines
- [The spike](spikes/S-4-linux-machines.md), with its [findings](spikes/S-4/findings.md). **Verify:** Mac mini.
- **Blocks:** nothing any more. Whether a machine lasts for days is seen in use.
- **PR:** #214

### F-110 The gateway
- **Goal:** A guest's network, as a library that is given the guest's packets and opens the
  connections that it may.
- **Rules:** LNX-22 to LNX-25.
- **Depends on:** P-26. **Verify:** anywhere.
- **Done when:** a test plays the guest and gets a name, a TCP and a UDP answer through it; every kind
  of address in LNX-23 is refused, also when a name leads there; and made-up packets never end it
  or make it grow.
- **PR:** #215

### F-111 The machine
- **Goal:** `fartlek machine`, which runs one machine from an image, with the gateway as its network.
- **Rules:** LNX-11 to LNX-14, LNX-20 to LNX-22, LNX-26.
- **Depends on:** F-110. **Verify:** anywhere for what is not Apple's; Mac mini for the machine.
- **Done when:** the platform seam has a part for machines, which the fake has too; releases are signed with
  the entitlement; and on the mini the guest of S-4 reaches a public address and not the Mac.
- **PR:** #216

### F-112 The image
- **Goal:** The image, the workflow that builds and signs it, and the daemon fetching it.
- **Rules:** LNX-40 to LNX-45.
- **PR:** #217, #224
- **Depends on:** F-111. **Verify:** anywhere, in an emulator; then Mac mini.
- **Done when:** the image starts in an emulator, takes its settings and runs Docker; a changed, an
  unsigned and an older image are refused.

### F-113 The key keeper
- **Goal:** `fartlek linux connect` and `disconnect`, and the service that gets registrations.
- **Rules:** LNX-6, LNX-10, LNX-30 to LNX-35.
- **PR:** #218
- **Depends on:** P-26. **Verify:** anywhere, against the fake GitHub; once with the real one.
- **Done when:** each rule has a test, and one shows that a runner's user cannot read the key or
  get a registration for another runner.

### F-114 Linux runners in the daemon
- **Goal:** Creating, running, draining and removing a Linux runner, also in simulation.
- **Rules:** LNX-1 to LNX-4, LNX-7, LNX-15 to LNX-17, LNX-27.
- **Depends on:** F-111 to F-113. **Verify:** anywhere.
- **PR:** #219

### F-115 Linux runners for a person
- **Goal:** `add --linux`, `set`, `fartlek.toml`, `plan`, `apply`, `export`, what `ls`, `status`, the TUI and
  `doctor` show, and the README, with what is not promised.
- **Rules:** LNX-1 to LNX-5, LNX-7, LNX-45.
- **Depends on:** F-114. **Verify:** anywhere.
- **PR:** #220, #221

### F-116 The attack
- **Goal:** A workflow that tries to break every promise from inside a job, and says what it could do.
- **Rules:** LNX-11, LNX-20 to LNX-27.
- **Depends on:** F-115. **Verify:** Mac mini.
- **PR:** #222, #246

### F-119 An App for each owner
- **Goal:** one Mac serves a person's own repositories and those of organisations.
- **PR:** #228
- **Rules:** LNX-30, LNX-31, LNX-39.
- **Depends on:** F-115. **Verify:** anywhere, against the fake GitHub.

### F-118 The App in the browser
- **Goal:** `fartlek linux connect` makes the GitHub App, so that nobody fills in a form or handles a key
  file, and `add --linux` offers it. Nick asked for this on 2027-01-01, before the first release with
  Linux runners.
- **PR:** #230
- **Rules:** LNX-7, LNX-30, LNX-36 to LNX-38.
- **Depends on:** F-119. **Verify:** anywhere, against the fake GitHub; then Mac mini.
- **Done when:** on a machine without an App, `fartlek add <owner/name> --linux` leads to a runner with no
  step but two pages of GitHub and a password.

### C-7 The first Linux jobs
- **Who:** Nick with Opus. **Verify:** Mac mini.
- **Done when:** the attack of F-116 got nowhere, a real job with `docker run` passed, and the next job
  found nothing of it. Evidence in `specs/evidence/C-7.md`. No real project uses a Linux runner before this.
- **Result:** [evidence/C-7.md](evidence/C-7.md). The attack got nowhere. One look at a log is left.
- **PR:** #225, #240, #246

### P-30 Linux runners share the memory while they work
- Nick asked for it on 2027-01-01, when a third Linux runner was refused: "They're not all going to be
  running at the same time though." LNX-4 counted runners that do nothing. It counts jobs now, and LNX-8 and
  LNX-9 say what becomes of the machines that wait.
- **PR:** #236

### F-121 Linux runners share the memory while they work
- **Rules:** LNX-4, LNX-8, LNX-9.
- **Depends on:** P-30, F-115. **Verify:** anywhere; on the mini with C-7.
- **Done when:** any number of Linux runners can be added; while the jobs of some use the memory, the others
  lose their waiting machines and get them back; and a machine that GitHub has given a job stays.
- **PR:** #237

### P-31 Linux runners in the TUI
- Nick asked for it on 2027-01-01: "We need to be able to create linux runners from the TUI too. This keeps
  getting missed." TUI-45 is new, and `CLAUDE.md` says that the TUI gets what the CLI gets.
- **PR:** #238

### F-122 Linux runners in the TUI
- **Rules:** TUI-45, TUI-41, TUI-43, LNX-1, LNX-3, LNX-7.
- **Depends on:** P-31, F-121. **Verify:** anywhere.
- **Done when:** in simulation a person adds a Linux runner from the TUI with the keys alone, also on a
  machine without an account; each limit can be set, and a wrong one is refused in the form; a missing GitHub
  App is said before anything is added; and the form has frame snapshots at both sizes.
- **PR:** #239

### F-117 The sticky cache disk
- **Goal:** `--cache`.
- **Rules:** LNX-50 to LNX-54.
- **Depends on:** C-7. **Verify:** anywhere; then Mac mini.

### P-38 Linux jobs that run as x64
- **Goal:** Nick asked for it on 2027-01-02: "I want x64 jobs for Linux really." The spike below, D-024, LNX-60 to
  LNX-66, and the items after it, which are built as one stack in this order.
- **PR:** #263

### S-5 Linux jobs that run as x64
- [The spike](spikes/S-5-x64-linux-jobs.md), with its [findings](spikes/S-5/findings.md). **Verify:** Mac mini.
- **Result:** GitHub's runner for x64 works, through macOS's translator.
- **PR:** #263

### F-140 The image for x64
- **Goal:** An image with a second Ubuntu, for Intel, in which GitHub's runner for x64 runs, and the workflow that
  builds, tries, signs and publishes it beside the other.
- **Rules:** LNX-61, LNX-62, LNX-65 for what is published.
- **Depends on:** P-38. **Verify:** anywhere, in an emulator with QEMU's translator in the place of macOS's.
- **PR:** #269
- **Done when:** in the emulator a small program in the place of GitHub's runner sees x64, becomes root, installs a
  package and runs a container for `linux/amd64`; and a Fartlek that knows only the other image still gets that one.

### F-141 The machine for x64
- **Goal:** The platform seam can say whether there is a translator and give it to a machine, and the attack tries to change it.
- **Rules:** LNX-20, LNX-63, and LNX-64 for what the platform says.
- **Depends on:** F-140. **Verify:** anywhere for what is not Apple's; Mac mini for the machine.
- **PR:** #272
- **Done when:** the fake platform has it too; a machine for `arm64` is given no directory; the attack also writes into the
  translator while nothing uses it; and the translator's own store was measured on the mini, and is on if it helps.

### F-142 x64 runners in the daemon
- **Goal:** A runner knows what it is for, gets the image and the labels for it, and says when it cannot run, also in simulation.
- **Rules:** LNX-5, LNX-60, LNX-64, LNX-65.
- **Depends on:** F-141. **Verify:** anywhere.
- **PR:** #273
- **Done when:** the runners that a Mac has already are for `arm64` after an upgrade, with nothing to do; and the image for x64 is
  fetched only while a runner needs it.

### F-143 x64 runners for a person
- **Goal:** `add --linux --arch x64`, `fartlek.toml`, `plan`, `apply`, `export`, what `ls`, `status` and `doctor` show, the form in the
  TUI, and the README, which still says that programs for Intel do not run.
- **Rules:** LNX-60, LNX-64, LNX-66.
- **Depends on:** F-142. **Verify:** anywhere.
- **PR:** #276

### C-9 The first x64 jobs
- **Who:** Nick with Opus. **Verify:** Mac mini.
- **Depends on:** F-143, in a published alpha.
- **Done when:** the attack got nowhere in a machine for x64; a real job passed with `actions/checkout`, `setup-node`,
  `docker build` and `container:`; and one passed after a restart with nobody signed in. Evidence in `specs/evidence/C-9.md`.

---

## The fallback action

Nick asked on 2027-01-01 to bring this action into the repository, with full credit and its
licence. It is no part of the MVP.

### P-27 The fallback action
- **Goal:** D-022, the new folder in [architecture.md](architecture.md) and `CLAUDE.md`, and
  the item below.
- **PR:** #208

### F-102 An action that falls back to GitHub's runners
- **Goal:** A workflow runs its job on a self-hosted runner when one is free, and on GitHub's
  otherwise, with an action from this repository.
- **Depends on:** P-27. **Verify:** anywhere; then once in a real workflow.
- **Done when:** the action is in `actions/runner-fallback/` with the licence it had, and its
  README credits the people who made it; it runs on Node 24, and nothing it ships has a known vulnerability;
  GitHub Actions runs its tests, checks that `dist/` is what its source builds, and starts it
  once, without a secret and without a self-hosted runner; its README says where it comes
  from, what was changed, and how to use it from here with the least token that works.
- **PR:** #210

### P-33 The fallback action's token
- **Goal:** GH-50 to GH-56, and the items below. Nick asked for it on 2027-01-01.
- **PR:** #242

### F-125 The fallback action's token, from the command line
- **Goal:** One command gives a repository the secret `RUNNER_CHECK_TOKEN`.
- **Rules:** GH-50 to GH-56.
- **Depends on:** P-33, F-102. **Verify:** anywhere, against the fake GitHub; then once for a real
  repository.
- **Done when:** each rule has a test; the fake GitHub opens what was encrypted and finds the token;
  no output ever has the token in it; and the action's README names the command.
- **PR:** #243

### P-34 The fallback action's token, in the TUI
- **Goal:** TUI-72 to TUI-74, and the item below.
- **PR:** #247

### F-126 The fallback action's token, from the TUI
- **Goal:** The palette offers the same for a runner's repository, so that the TUI is not left behind.
- **Rules:** TUI-72 to TUI-74, and through them GH-50 to GH-56.
- **Depends on:** F-125, P-34. **Verify:** anywhere, against the fake GitHub; then once for a real
  repository.
- **Done when:** each rule has a test; the real program saves a token from the palette in simulation;
  and no frame ever has the token in it.
- **PR:** #248

---

## Metrics

Nick asked on 2027-01-01 for metrics in Grafana and Prometheus. It is no part of the MVP. The
items are built one on top of the other.

### P-32 Metrics
- **Goal:** [metrics/spec.md](metrics/spec.md), D-023, DMN-25 in place of DMN-20, and the items
  below.
- **PR:** #241

### F-130 The page
- **Goal:** Prometheus can read how the runners are doing.
- **Rules:** MET-1 to MET-5, MET-10 to MET-14, MET-20 to MET-25, MET-40, DMN-25.
- **Depends on:** P-32. **Verify:** anywhere; the listening once on macOS.
- **Done when:** in simulation, `fartlek metrics on` serves the page, and Prometheus's own
  `promtool check metrics` finds nothing wrong with it; a job that runs and fails moves the
  counters by one, also when the daemon was restarted while it ran; the setting survives a
  restart; a taken port, an address that is not there and a request that never ends do what
  the rules say; and a test with a secret-looking repository, label, variable and job name
  finds none of them on the page.
- **PR:** #245

### F-131 The dashboard, the file and the README
- **Goal:** From nothing to a dashboard with what the README says.
- **Rules:** MET-6, MET-30, MET-31.
- **Depends on:** F-130. **Verify:** anywhere.
- **Done when:** a Prometheus and a Grafana started for the test show a simulated machine's
  runners on the imported dashboard with no panel empty, the README's configurations and
  alerts pass `promtool` and Alloy's own check, and applying an exported file changes nothing.
  Tests read the example in [config/spec.md](config/spec.md), so `[metrics]` is added to it here.
- **PR:** #249

### C-8 The mini in Grafana
- **Who:** Nick with Opus. **Verify:** Mac mini.
- **Depends on:** F-131, in a published alpha.
- **Done when:** the mini's runners are on Nick's dashboard, real jobs are counted as
  `fartlek jobs` lists them, and what "To be checked" asks is answered in
  `specs/evidence/C-8.md`.

---

## Warnings that can be followed

Nick looked at the mini's two warnings on 2027-01-02. Their advice could not be followed for
runners with a desktop, and there was no way to say that they are fine. It is no part of the
MVP. The items are built one on top of the other.

### P-40 Warnings that can be followed
- **Goal:** ACC-47 to ACC-51, CLI-58, TUI-61, and the items below.
- **PR:** #275

### F-150 The right advice for a runner with a desktop
- **Goal:** Whoever does what a warning about accounts says gets where it says.
- **Rules:** ACC-47.
- **Depends on:** P-40. **Verify:** anywhere.
- **Done when:** in simulation, what ACC-28 and ACC-44 advise for a runner with a desktop was done
  as it is written, and the finding was gone; and the warnings of `add --gui`, `adopt` and the
  TUI's form say nothing that is refused.
- **PR:** #277

### F-151 Accepting a warning
- **Goal:** `fartlek doctor accept`, and a `doctor` that is healthy after it.
- **Rules:** ACC-48 to ACC-51, CLI-58.
- **Depends on:** F-150. **Verify:** anywhere.
- **Done when:** each rule has a test; what was accepted is so after a restart of the daemon; and a
  client and a daemon of which one is older still work together (DMN-61).
- **PR:** #280

### F-152 Accepting a warning in the TUI
- **Goal:** The same from the doctor's page.
- **Rules:** TUI-61, and through it ACC-48 to ACC-50.
- **Depends on:** F-151. **Verify:** anywhere.
- **Done when:** each key has a test, and the real program accepts a warning and takes it back in
  simulation.
- **PR:** #282

---

## Statuses

Nick asked on 2027-01-01 that the statuses of the specs are right, and stay right.

### P-35 Statuses that stay true
- **Goal:** The statuses in [README.md](README.md), in each spec and in
  [decisions.md](decisions.md) say what is so, and a check fails when they no longer do.
- **Verify:** anywhere.
- **Done when:** every status and every line under "To be checked" was compared with what is
  merged; `cargo xtask check` refuses a status that cannot be true on `main`; and
  [CLAUDE.md](../CLAUDE.md) says who changes what when an item is finished.
- **PR:** #254

---

## C-4 The MVP in use

- **Who:** Nick with Opus. **Verify:** Mac mini.
- **Done when:** the charter's finish holds, with the evidence in `specs/evidence/C-4.md`:
  the `fartlek.toml` used, the restart test, seven days of job history, and the state of
  the machine and of GitHub after `fartlek rm --all` on a test copy.

---

## After the MVP

Each becomes a milestone with its own specs and items when its turn comes.

| | What | Waits on |
|---|---|---|
| M9 | The rest of release: a script to install with, upgrades in one step, complete removal | The `release` spec |
| M8 | Linux: systemd, accounts, storage | Specs for the Linux half of the platform seam |
| Later | Scale sets and one-job runners; signing in through the browser; clean-up of workspaces and caches; pausing on a schedule; notifications; job statistics; a machine view in the TUI; an MCP server; reporting into Takumi | Decisions of their own |

## Not proven yet

The stack proves the product against a fake platform and a fake GitHub. These have never
run for real, and nothing in CI stands in for them.

| What | First proven by |
|---|---|
| The GitHub client against the real GitHub: every call in [github/spec.md](github/spec.md). Adding and repairing a repository's runner worked in [C-1](evidence/C-1.md) | C-1 |
| Removing a real registration through the API, and what GitHub answers for a busy runner | C-1 |
| An organisation's runner, and what GitHub says to someone who may not manage its runners (GH-31) | C-1, with a real organisation (H-4) |
| Runners whose external volume is taken away and comes back. They do run from one on the Mac mini ([C-6](evidence/C-6.md)) | C-3 |
| That a program a job left running in a session of its own can be ended | S-1 |
| `doctor` and `setup` on a real Mac, beyond what `doctor` says on one without Fartlek (CLI-53, CLI-54) | C-1 for `doctor`. `setup`'s test for a real Mac makes a managed account, so F-030b |
| The zsh and fish completion scripts, which no test has run | Nobody yet: the build machine has neither shell |
| That a completion script made by one version of the completion library works with the next: the library calls that part of itself unstable | By hand at each upgrade of the library; its version is fixed in `Cargo.lock` |
| That GitHub lists repositories with the one last pushed to first when asked with `sort=pushed`, and which permission it names when it will not list organisations: both are from memory | C-1 |
| That `plan` and `apply` find `/etc/fartlek/fartlek.toml` (CFG-10), and that a long `apply` never fails on a registration token that ran out (CFG-35) | C-4 |
| A key pressed while a real terminal window changes its size, on a Mac's terminals (TUI-7) | C-4 |
| The TUI on a Mac's terminals, and with a token that has expired | C-4 |

Proven since this list was first written:

- That a release reports a digest for each asset, and a real package download. The "Real
  release" workflow ran on `main` on 2026-12-30 against release v2.339.1 and passed.

## What only Nick can do

| | Step | When |
|---|---|---|
| H-1 | Merge this plan, then protect `main` so that nothing reaches it without a pull request | Now |
| H-2 | Decide where macOS tests run (see below) | Before F-016 |
| H-3 | Be at the Mac mini for the spikes: an administrator's password, and clicks in System Settings | S-1, S-2, S-3 |
| H-4 | Provide a scratch repository, and an organisation to test against | Before C-1 and F-050 |
| H-5 | Grant whatever privacy permission S-2 finds is needed | After S-2 |
| H-6 | Provide a Developer ID certificate. Part of H-8 | See H-8 |
| H-7 | Take part in each checkpoint | C-1 to C-6 |
| H-8 | Make the repository public, and put the Developer ID certificate and a key for Apple's notary service into its `release` environment | Before F-091 is merged |
| H-9 | Create the public repository `punkstar/homebrew-tap`, and give the `release` environment a key that can write to it | Before F-091 is merged |
| H-10 | Publish each release | C-6, and after |
| H-11 | Connect the repository to Cloudflare, so that it publishes the website. `site/README.md` has the settings | Once F-101 is merged |
| H-12 | Create a private GitHub App, installed only on the repositories that use Linux runners (D-020) | Before C-7 |

## Open for Nick

Each has what the planner would do. Merging the plan accepts these; a comment changes one.

1. **Where macOS tests run.** Settled when the plan merged: on GitHub's hosted macOS
   machines, which are thrown away after each job, and only when platform code changes
   (F-001). If the cost in minutes still matters, the alternatives are a virtual machine
   on the Mac mini, or making the repository public, which makes hosted machines free.
2. **Where Opus works.** Settled when the plan merged: in cloud sessions for the stack,
   and in a session on the Mac mini for spikes, checkpoints and anything marked Mac mini.
3. **Names.** Service labels start with `tech.nickjones.fartlek`. The control group on
   macOS is `admin`. Managed users are named `_fartlek-<name>`.
4. **Which macOS.** The MVP supports the macOS version on the Mac mini and promises
   nothing about older ones until someone tests them.
5. **Where the daemon's program lives.** Decided in D-014 while you were away:
   `fartlek daemon install` copies the program to a place only root can change and the
   daemon runs the copy. Without that, a Homebrew installation, which belongs to you and
   not to root, would let anything running as you become root. The cost is that an
   upgrade needs `sudo fartlek daemon install` again. Say so if you would rather have it
   another way.
6. **A runner the daemon lost track of.** Decided in RUN-99 while you were away: when the
   daemon has missed part of what a runner printed, it shows the runner as `busy` and
   protects it until the runner says something that settles it. The other choice is to
   believe the last thing heard. That is what the code did, and in simulation it let a
   plain `stop` cancel a job. The cost of RUN-99 is that a runner which was in fact idle
   stays `busy` until its next job, or until someone uses `--now`. A real runner prints a
   few lines for each job, so the gap needs a long time without a daemon or a runner
   printing in a loop.
7. **Tracks.** Decided in D-015 after you said to stop waiting: four tracks side by side,
   joined into one order before you merge. You still merge one stack from the bottom.
8. **A runner whose storage came back.** STO-24 says a process that was running when the
   storage went is always stopped. F-028 found that the code lets it go on when the
   storage is back before the daemon has looked at that runner. The planner has kept the
   rule and called the code wrong (F-059): a process whose volume was taken away may hold
   files that are no longer there, and a job that fails oddly an hour later is worse than
   a runner that restarts. The cost is a restart, and a lost job, after an absence that
   the runner might have survived.
9. **An account that is in the file and on the machine, and not the same.** CFG-22 had
   no row for it. Decided while you were away, because F-053 needed it: a different
   `path` is changed in place; a different `kind` or `user` is refused, with the runners
   in the file that use it, and the rest of the plan goes on. The other choice is to
   replace the account, which deletes a home.
   Also decided for F-053: `apply` chooses the storage root itself on a machine that has
   no runner and no managed account, after asking. CFG-22 had said to refuse always, and
   CFG-31 had storage first among the changes. The charter's finish is a machine set up
   from one file with its data on the external volume, so the file has to be able to say
   where the data goes. On a machine that has runners it is still refused (STO-14).
10. **What `daemon uninstall` deletes.** REL-15 and CLI-55 say that nothing is left.
    F-055 found the state directory still there, with the default storage root in it.
    Decided in DMN-15, built by F-070: `uninstall` deletes it when the store has no
    runner and no account and the storage root holds only what Fartlek put there for
    itself. Otherwise it stays, and `uninstall` says what is in it. The other choice is
    to leave it always and have `doctor` name the command that deletes it, which is what
    the code does today.
11. **The dashboard's order.** The spec's picture had a blocked runner in its place by
    name. The TUI puts whoever needs a person at the top, also when that parts a pool.
    The planner kept the code and changed the picture (TUI-21).
12. **Stopping.** Two decisions from what F-051 noticed, built by F-069: `stop --all`
    leaves a failed runner alone and succeeds, where today it ends with 5; and
    `stop --now` no longer waits for one of the 4 places.
13. **Five more small items.** F-068 to F-072 come from what the tracks noticed. None
    changes what the product is for. Say if you would rather leave any of them until
    after the MVP. F-072, the tests, is the one the planner would keep in any case.
14. **A key that was lost.** F-064 found that a key pressed in the moment the window
    changes its size is lost until another is typed: 28 times out of 60 when the two are
    sent together. It held one check for 30 minutes. The fault is in F-060, which is
    among the pull requests the planner called ready. F-073 mends it before anything
    else is built on the TUI, and gives the checks a time limit.
15. **The jobs of a runner that is gone.** RUN-83 keeps a removed runner's history, and
    `fartlek jobs <name>` ended with 6 for it. Decided: it shows the history (F-075).
16. **What the TUI does not do.** It has no key for `repair`, which the palette gets
    (TUI-71). The form for adding a runner has no lines for a group, variables,
    `--stopped` or `--replace`. A pool cannot be selected as one. Variables cannot be
    changed, and accounts cannot be made. The planner left all but `repair` for after
    the MVP: the CLI does them, and TUI-6 asks only that the TUI do nothing the CLI
    cannot. Say if one of them belongs in.
