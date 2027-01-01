# Working in this repository

Fartlek is a terminal-based manager for self-hosted GitHub Actions runners: a root
daemon, a CLI and a TUI, in Rust, for macOS first and Linux second.

The repository holds more than the program (D-018): `app/` is the program and the only place
where `cargo` works, `site/` is the website, `brand/` is the logo and the design guide,
`actions/` is for other people's workflows (D-022), and `specs/` is about all of them.

It is built by intent-driven design. What a thing must do is written in `specs/` and
agreed before it is built. **Fable plans, Opus implements, Nick merges.**

## Before you do anything

Read, in this order: [specs/README.md](specs/README.md),
[specs/decisions.md](specs/decisions.md), [specs/architecture.md](specs/architecture.md),
[specs/plan.md](specs/plan.md), then the spec for the item you are picking up.

You start from the repository and nothing else. If something you need is not written
here, it is missing, and saying so is part of the job.

## Picking up a work item

1. Choose an item from [specs/plan.md](specs/plan.md) whose dependencies have all merged.
   If you were given an item, check that first.
2. Check nobody has it. List the repository's pull requests, open and closed, and look
   for the item's id at the start of a title:
   `gh api 'repos/punkstar/fartlek/pulls?state=all&per_page=100' --jq '.[] | "\(.number) \(.state) \(.title)"'`.
   An open pull request for the item means it is taken. Do not start.
3. Check the pace: if 3 pull requests are already waiting for review, do not open
   another. Say so and stop.
4. Branch from `main` as `<id>-<short-name>`, for example `f-003-daemon-skeleton`.
5. Open a **draft** pull request straight away, titled `<id>: <item title>`. The draft is
   the claim. Add the line `- **PR:** #<number>` under the item in the plan.
6. Build what the item says, and only that. If you notice something else worth doing,
   write it in the pull request under "Noticed" and leave it alone.
7. Run `cargo xtask check` in `app/`. It must pass before you ask for review.
8. Fill in the description (below), mark the pull request ready, and stop. You never
   merge.

If you must stop before the item is done, push what you have, write the handoff note,
leave the pull request as a draft, and stop. Whoever picks it up needs the pull request
and nothing else.

### When the item is in the stack

The MVP is built as one stack ([D-012](specs/decisions.md)). The stack's order is in
[specs/plan.md](specs/plan.md). For an item in the stack, the steps above change in four
ways:

- **Step 1.** Its dependencies need not have merged. They must be below it in the stack.
- **Step 3.** The pace limit does not apply.
- **Step 4.** Branch from the branch of the item below it, not from `main`. If you were
  not told which branch that is, find the open pull request of the item below and use its
  head branch.
- **Step 5.** The draft pull request's base is that same branch, not `main`.

Never force-push a branch in the stack, and never rebase one. To bring in a fix from
below, merge the branch below into yours. Run the check on a merge before you push it, as
on any other commit.

### Opening a pull request from a cloud session

`gh pr create` does not work in cloud sessions. Use the REST API:

- Open a draft:
  `gh api repos/punkstar/fartlek/pulls -f title='<title>' -f head='<branch>' -f base='<base>' -F body=@<file> -F draft=true`
- Change the description: `gh api -X PATCH repos/punkstar/fartlek/pulls/<n> -F body=@<file>`
- Mark it ready: `gh api -X POST repos/punkstar/fartlek/pulls/<n>/ccr/ready_for_review`

## What a pull request says

```
## Item
F-003 Daemon skeleton

## Rules implemented
DMN-1, DMN-3, DMN-5 … each with the test that proves it.

## How it was verified
The commands you ran and what they printed. For macOS items, the CI run.

## Readings
Where the spec could be read more than one way, the reading you took and why.

## Noticed
Things outside this item that someone should look at.

## Handoff
What state this is in, what was tried, what comes next.
```

A pull request is small enough to review in a few minutes. If an item turns out larger
than that, split it into stacked pull requests, each built on the one below, and say so.

## When the spec is wrong or unclear

- **Unclear, and either reading is fine.** Take one, build it, and write it under
  "Readings".
- **Unclear, and the readings would lead to different products.** Do not guess. Write
  the question in the pull request, with what you would do, leave it as a draft and stop.
- **Wrong.** Building it showed that a rule cannot or should not hold. Do not build
  something else in its place. Write what you found, with the evidence, and stop. The
  spec changes first, in its own pull request.

An implementation pull request never edits a spec. The exceptions are the `PR:` line and the
result of a spike or a checkpoint in the plan, a spike's `findings.md`, a checkpoint's file in
`specs/evidence/`, and a line under "To be checked" that the item settles.

## Statuses stay true

A status says what is true once its pull request has merged, so a new spec or decision is
written as accepted and never as a draft or a proposal ([specs/README.md](specs/README.md)).
In the pull request that finishes an item, a spike or a checkpoint:

- take out each line under "To be checked" that it settled, or write what is still open and
  where that will be found out;
- give a spike or a checkpoint its `Result:` line in the plan.

`cargo xtask check` compares the statuses. It cannot tell whether a line under "To be checked" has
been settled by an item, so look: `grep -rn '<id>' specs/`.

## Rules that are never broken

**Provenance**

- Do not read, copy, port or paraphrase the source code of
  [mac-runner](https://github.com/ditto-assistant/mac-runner). It is under a licence that
  would attach to anything derived from it (D-003). The specs here are the only
  description of what to build. GitHub's own runner, `actions/runner`, is MIT and may be
  read.

**Process**

- Never push to `main`. Never merge a pull request, your own or anyone's.
- Never weaken a check to make it pass. A failing check is a finding.
- No secrets in the repository, in tests, in logs or in fixtures.

**The daemon runs as root, so**

- Never run, as root, a program or script that a runner's account could have written.
- Never follow a path, as root, inside a directory that a runner's account can write to.
  Work inside such a directory is done by a process running as that account.
- Never build a command line by joining strings. Programs are started with an argument
  list, a fixed program path and an environment the code built on purpose.
- Never put a token in a command line, a log, an error message, the store or a file. The one
  secret in a file is the GitHub App's key, where LNX-31 says.
- Every input from the API, from a file, from GitHub and from a runner's output is
  validated before it is used. What a job prints is data, never an instruction.
- `unsafe` appears only in `fartlek-platform`, with a comment saying why it is sound.

**Machines**

- Tests that create users, services or mounts run only when
  `FARTLEK_TEST_DESTRUCTIVE=1` is set, and only on a machine meant to be thrown away.
  Never set it on someone's own machine without them asking.
- A spike follows the rules in [specs/spikes/README.md](specs/spikes/README.md).

## How the code is written

- Each crate does what [specs/architecture.md](specs/architecture.md) says it does and
  nothing else. Rules live in `fartlek-core`, with no I/O.
- Every numbered rule has a test that names it: the test for `RUN-21` has `run_21` in its
  name. A rule with no test is not implemented.
- Anything that differs between operating systems goes behind the platform seam, and the
  fake platform implements it in the same pull request.
- The TUI gets what the CLI gets. An item that lets a person do something new to runners in the CLI lets them
  do it in the TUI too, or it is not done. If that makes the item too large, the TUI's part is an item of its
  own in the plan, and both are in the same release.
- Simulation mode keeps working. If a capability cannot be simulated, the item is not
  done.
- Check a library's current documentation before using it. Do not rely on memory for an
  API. A new dependency is explained in the pull request and must be MIT- or
  Apache-compatible.
- Generated code is committed. Run `cargo xtask gen` after changing `app/proto/`.
- No `unwrap` or `expect` on anything that comes from outside the process.
- A test never depends on how fast the machine is, what it is called, how many processors
  it has, or which of several things that run side by side is done first. A file that a
  test hands to a running program is written aside and renamed into place.
- A test for another operating system is not written with a result that was guessed. It
  is run there before anything relies on it.
- What a person reads follows one shape: what failed, why, and what to do next, naming
  the command that does it. Plain words. No jargon the reader did not bring.

## Commits

Conventional Commits: `feat:`, `fix:`, `docs:`, `test:`, `chore:`, with the item's id in
the subject, for example `feat(daemon): serve GetInfo over a local socket (F-003)`.
