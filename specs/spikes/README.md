# Spikes

A spike is a short experiment on a real Mac that answers questions the specs cannot answer
from a desk. The first three decide how the macOS half of Fartlek is built, and the others
which Linux jobs it can run. Each runs before the work that depends on it.

| Spike | Question | Decides |
|---|---|---|
| [S-1](S-1-services-and-accounts.md) | How should a runner's service and its account be set up? | `runners`, `accounts` |
| [S-2](S-2-storage-and-privacy.md) | Can a service use an external volume, and what must be granted? | `storage`, `release` |
| [S-3](S-3-desktop-session.md) | How does a runner get a desktop session? | `gui` |
| [S-4](S-4-linux-machines.md) | Can a service run Linux virtual machines? | `linux` |
| [S-5](S-5-x64-linux-jobs.md) | Can whole Linux jobs run as x64? | `linux` |

## Rules for running one

1. A spike needs an administrator on the Mac, and the Mac it runs on is the Mac mini that
   will run Fartlek, because the answers depend on its macOS version, its volume and its
   settings.
2. A spike is throwaway. Its scripts live in `specs/spikes/<spike>/` and are never used
   by the product.
3. A spike creates only things whose names start with `fartlek-spike` or
   `_fartlek-spike`, and removes every one of them at the end. It never touches the
   runners already on the machine.
4. Before a command runs with `sudo`, the session says what it does. Nothing destructive
   runs without the person at the keyboard agreeing.
5. The result is a `findings.md` beside the spike. For each question it records the
   macOS version, exactly what was run, what happened, and the answer. An answer is
   either observed, with the output that shows it, or it is marked as still unknown.
6. A spike changes no spec. The planner reads the findings and amends the specs in a
   pull request of its own (plan item P-2).

A session running a spike checks every command against the Mac's own manual pages first.
The steps in each spike say what to find out, not exactly what to type.
