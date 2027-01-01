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
| [daemon](daemon/spec.md) | Draft for review |
| [runners](runners/spec.md), with [what GitHub's runner does](runners/upstream.md) | Draft for review |
| [github](github/spec.md) | Draft for review |
| [accounts](accounts/spec.md) | Draft for review; mechanism waits on S-1 |
| [storage](storage/spec.md) | Draft for review |
| [config](config/spec.md) | Draft for review |
| [cli](cli/spec.md) | Draft for review |
| [tui](tui/spec.md) | Draft for review |
| [gui](gui/spec.md) | Draft for review |
| [linux](linux/spec.md) | Draft for review |
| [metrics](metrics/spec.md) | Draft for review |
| [release](release/spec.md) | Draft for review; upgrades and complete removal are an outline |
| [site](site/spec.md) | Draft for review |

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
| Draft for review | Complete enough to build from once Nick has merged it |
| Accepted | Merged, and the contract for that capability |

A spec becomes accepted when the pull request carrying it merges. After that it changes
only through another pull request.
