# Specs

Fartlek is built by intent-driven design: what a thing must do is written down and
agreed before it is built, and stays written down afterwards as the contract the code is
tested against.

## Read in this order

1. [decisions.md](decisions.md) — what has been decided, and why.
2. [architecture.md](architecture.md) — how the pieces fit together.
3. [plan.md](plan.md) — what gets built, in what order, and where it stands.
4. The capability specs, as the plan reaches them:

| Spec | Status |
|---|---|
| [daemon](daemon/spec.md) | Accepted |
| [runners](runners/spec.md), with [what GitHub's runner does](runners/upstream.md) | Accepted |
| [github](github/spec.md) | Accepted |
| [accounts](accounts/spec.md) | Accepted |
| [storage](storage/spec.md) | Accepted |
| [config](config/spec.md) | Accepted |
| [cli](cli/spec.md) | Accepted |
| [tui](tui/spec.md) | Accepted |
| [gui](gui/spec.md) | Accepted |
| [linux](linux/spec.md) | Accepted |
| [metrics](metrics/spec.md) | Accepted |
| [release](release/spec.md) | Accepted; "Later" is an outline |
| [site](site/spec.md) | Accepted |

5. [spikes/](spikes/README.md) — the experiments that settle what a desk cannot.

## How a spec is written

- **Plain words, stated as decided.** A spec says what Fartlek does, in the present
  tense, so that it can be argued with. What is not yet known goes under "To be checked"
  and never hides inside a confident sentence.
- **Numbered rules.** Every rule has an id, such as `RUN-21`. Ids are never reused or
  renumbered. A rule that is withdrawn stays in the file, struck through, with what
  replaced it. A rule's wording may be made clearer in place when building it showed it
  could be read two ways; the pull request that does so says which reading was chosen.
- **Behaviour, not mechanism.** A rule says what must be true. How the code makes it
  true is the implementer's choice, unless the mechanism is itself something a person
  would notice.
- **Observed and believed are kept apart.** A fact about the outside world is either
  observed, with where it was observed, or listed as believed and waiting for a check.
- **Out of scope is written down.** Each spec says what it leaves out, so nobody builds
  it by accident or wonders whether it was forgotten.

## How a spec is used

- Every rule is proven by at least one test, and the test names the rule: a test for
  `RUN-21` has `run_21` in its name.
- A pull request that changes behaviour says which rules it implements.
- Code never gets ahead of its spec. If building something shows the spec is wrong, the
  spec changes first ([CLAUDE.md](../CLAUDE.md)).

## Statuses

| Status | Meaning |
|---|---|
| Outline | The shape of the capability and what is wanted. Not ready to build from |
| Accepted | The contract for that capability. Complete enough to build from |
| Accepted; "Later" is an outline | The same, except for the section with that name |

A status says what is true on `main`. Merging is how Nick accepts a spec, so the pull request
that carries one already says "Accepted", and that it is waiting for Nick is said by the pull
request being open. After that the spec changes only through another pull request. What is
built and what is not is in [plan.md](plan.md), and never in a status.

A spec's status is on its third line and in the table above. `cargo xtask check` fails when
the two differ, when a spec is missing from the table, when a status is not one of these, and
when a line under "To be checked" waits for a checkpoint whose evidence says that it is
finished. It checks the table of [decisions.md](decisions.md) in the same way.

Whoever finishes the item, the spike or the checkpoint that settles a line under "To be
checked" takes that line out in the same pull request, or says in it what is still open and
where that will be found out.
