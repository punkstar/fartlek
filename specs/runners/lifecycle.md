# The runner lifecycle, modelled

> **This model is one step behind the rules.** P-6 changed how a runner is removed
> (RUN-94 to RUN-98, D-013). The model in this file still shows removal with a token, as
> RUN-60 to RUN-69 had it. The model that shows the new rules is in [next/](next/lifecycle.md)
> and is checked in CI beside this one. It takes this one's place in P-7, once F-022 has
> changed the code: a test ties the names of the code's steps to this file, so the code
> has to move first.

[lifecycle.tla](lifecycle.tla) is a TLA+ model of one runner's life. It exists because a
runner's life has more ways to go wrong than anyone can hold in their head: the daemon can
die at any step, GitHub can be unreachable or can forget a runner by itself, and two
people can act on the same runner at once. The model checker tries every order in which
those things can happen.

## What it models

One runner, since runners share no state. It can be added, started, stopped, repaired and
removed. Around it:

- the daemon dies at any moment and restarts, losing whatever token it held;
- a step that was in flight when the daemon died may or may not have taken effect;
- GitHub becomes unreachable and comes back;
- GitHub drops the runner's registration by itself;
- any client may send any request at any time;
- the reconciler acts whenever it is allowed to.

## What it checks

| Property | Meaning |
|---|---|
| `OneService` | A runner never has two services |
| `RemovedIsGone` | A removed runner has no service, no directory and no local registration |
| `NoSilentOrphan` | A registration is left on GitHub only when the person was told so |
| `Gone` | Whatever was interrupted, a person who keeps trying to remove a runner succeeds |
| `CredsNeedDir`, `SecretOnlyInOperation`, `RemovingHasRecord` | Housekeeping the others rely on |

The first, second and fourth are the three properties the runners spec asked for. The
third was added because modelling showed it could fail.

With the daemon allowed to die twice, GitHub to go away twice and to forget once, and the
runner to be registered twice, the model has 52,221 distinct states and all the
properties hold.

## What it found

Five rules are in the specs because the model breaks without them. Each was confirmed by
removing the rule from the model and watching the checker find the failure.

| Rule | Without it |
|---|---|
| RUN-44: every step looks before it acts | A daemon that died after creating a service, but before recording that it had, creates a second one. `OneService` fails |
| RUN-45: the reconciler never acts on a runner while an operation on it is in progress | The reconciler restarts a runner in the middle of its removal, and the removal finishes with the service still there. `RemovedIsGone` fails |
| RUN-67: when the machine holds no local registration, the client removes the registration through GitHub's API | An add that was interrupted after GitHub accepted it leaves a registration that the runner's own removal script cannot remove. Removing the runner then leaves it on GitHub with nobody told. `NoSilentOrphan` fails |
| RUN-68: a removal request says which registration it was based on | One person looks and sees no registration; a second repairs the runner; the first then removes it locally, leaving the new registration behind. `NoSilentOrphan` fails |
| DMN-43: an operation that lost its token is dropped, not resumed | A removal that needs its token waits for ever after a restart, and nobody can remove the runner. `Gone` fails |

RUN-25 and RUN-69 are in the spec for the same reason: the model needed the states they
describe in order to say what happens after an interruption.

## What it leaves out

- Jobs. Draining, and what a job does while a runner stops, are not modelled.
- More than one runner, accounts and storage. A blocked runner is not modelled.
- Time. Nothing here says how long anything takes.
- The steps inside GitHub's own runner.

## Running it

The model is checked in CI whenever it changes. To run it by hand, with Java installed
and `tla2tools.jar` from the TLA+ project's releases beside the files:

```
java -cp tla2tools.jar tlc2.TLC -config lifecycle.cfg lifecycle.tla
```

It finishes in a few seconds and ends with "No error has been found".

## Keeping it true

The model is a spec. When the lifecycle rules in [spec.md](spec.md) change, the model
changes in the same pull request, and the checker must still pass. Code that implements
the lifecycle names its states and steps as the model does, so the two can be compared by
reading them side by side.
