# The runner lifecycle, modelled

[lifecycle.tla](lifecycle.tla) is a TLA+ model of one runner's life. It exists because a
runner's life has more ways to go wrong than anyone can hold in their head: the daemon can
die at any step, GitHub can be unreachable or can forget a runner by itself, another
machine can register a runner under the same name, and two people can act on the same
runner at once. The model checker tries every order in which those things can happen.

## What it models

One runner, since runners share no state. It can be added, started, stopped, repaired and
removed. A repair can also be asked for a runner that has not failed (RUN-49). Around it:

- the daemon dies at any moment and restarts, losing whatever token it held;
- a step that was in flight when the daemon died may or may not have taken effect;
- GitHub becomes unreachable and comes back;
- GitHub drops the runner's registration by itself;
- something else registers a runner under the same name, and may remove it again;
- any client may send any request at any time;
- the reconciler acts whenever it is allowed to.

Removal is in two parts, as in the product. The client looks at GitHub and removes the
registration through GitHub's API. Then it asks the daemon, which stops the runner and
deletes what is on the machine. The daemon holds a token only while it adds a runner.

## What it checks

| Property | Meaning |
|---|---|
| `OneService` | A runner never has two services |
| `RemovedIsGone` | A removed runner has no service, no directory and no local registration |
| `NoSilentOrphan` | A registration is left on GitHub only when the person was told so |
| `ForeignUntouched` | A runner that something else registered under the same name is never removed unless the person asked for the name |
| `Gone` | Whatever was interrupted, a person who keeps trying to remove a runner succeeds |
| `NamesUnique`, `CredsNeedDir`, `SecretOnlyWhileAdding`, `RemovingHasRecord` | Housekeeping the others rely on |

`OneService`, `RemovedIsGone` and `Gone` are the three properties the runners spec asked
for. `NoSilentOrphan` was added because modelling showed it could fail.
`ForeignUntouched` was added when building the removal showed that a registration found
by its name alone might be somebody else's.

With the daemon allowed to die twice, GitHub to go away twice and to forget once, the
runner to be registered twice, and its name to be taken by something else once, the model
has 257,215 distinct states and all the properties hold.

## What it found

These rules are in the specs because the model breaks without them. Each was confirmed by
removing the rule from the model and watching the checker find the failure.

| Rule | Without it |
|---|---|
| RUN-44: every step looks before it acts | A daemon that died after creating a service, but before recording that it had, creates a second one. `OneService` fails |
| RUN-95: the client removes the registration before it asks the daemon to remove the rest | A removal that is accepted while GitHub still lists the runner leaves the registration there with nobody told. `NoSilentOrphan` fails |
| RUN-68: a removal request says which registration it was based on | One person looks and sees no registration; a second repairs the runner; the first then removes it, leaving the new registration behind. `NoSilentOrphan` fails |
| RUN-96: the client finds the registration by the runner's name and its mark | A runner's registration fails, and another machine then registers a runner under the same name. Removing the failed runner removes the other machine's. `ForeignUntouched` fails |
| RUN-28: GitHub's runner is told to replace a registration only when the person asked | While a runner is being added or repaired, another machine registers a runner under its name. The registration then takes the name from it. `ForeignUntouched` fails |
| DMN-43: an operation that lost its token is dropped, not resumed | An add that was interrupted waits for ever for a token nobody will give it, and while it waits the runner cannot be removed. `Gone` fails |

RUN-27 is in the spec for the same reason: the model needed the state it describes in
order to say what happens after an interruption.

### What changed, and what the model no longer shows

The first version of this model, and the first build of removal, handed GitHub's runner a
removal token and let its script take the registration back. The model had steps for that
and three rules that came from them: RUN-67, RUN-69 and a use of DMN-43 for removal.
Building it showed that the token went to a script a job could have changed, so removal
now goes through the API alone (D-013), the steps are gone, and RUN-94 to RUN-97 replace
RUN-60, RUN-61, RUN-67 and RUN-69.

One rule the first version needed is no longer needed by this one. RUN-45 says the
reconciler never acts on a runner while an operation on it is in progress. Before, a
removal began by stopping the runner while its record still said it should run, and
without RUN-45 the reconciler started it again. Now a record says `removing` from the
moment the daemon accepts the removal (RUN-97), and the reconciler leaves such a runner
alone whether or not it holds back for operations. The checker finds no failure with
RUN-45 taken out.

RUN-45 stays. Each step in the model happens all at once, and real steps do not: a real
reconciler that acted during a real start or stop would be working on a runner that is
half changed. That is reasoning, not something the model shows.

## What it leaves out

- Jobs. Draining, and what a job does while a runner stops, are not modelled. So the
  model does not show that a busy runner is stopped before its registration is removed
  (RUN-94).
- More than one runner, accounts and storage. A blocked runner is not modelled, and
  neither is a runner removed with `--leave-data` (STO-26), whose directory is left on
  purpose.
- Time. Nothing here says how long anything takes.
- The steps inside GitHub's own runner.
- Labels. The mark is modelled only as the difference between "this runner's
  registration" and "another runner under the same name". Somebody stripping the mark
  from a registration on GitHub's website is not modelled.
- A local registration that disappears by itself, as when a job deletes it. The model's
  reconciler starts a runner only when the machine holds its local registration. The
  code cannot look (RUN-47), so it starts the runner anyway, GitHub's runner ends at
  once, and the runner is marked as having lost its registration (RUN-42).

## Running it

The model is checked in CI whenever it changes. To run it by hand, with Java installed
and `tla2tools.jar` from the TLA+ project's releases beside the files:

```
java -cp tla2tools.jar tlc2.TLC -config lifecycle.cfg lifecycle.tla
```

It finishes in under a minute and ends with "No error has been found".

## Keeping it true

The model is a spec. When the lifecycle rules in [spec.md](spec.md) change, the model
changes in the same pull request, and the checker must still pass. Code that implements
the lifecycle names its states and steps as the model does, so the two can be compared by
reading them side by side.

A test holds the code to that: every step the code names must be a step in the model. So
a model that takes steps away cannot replace the old one before the code has stopped
using them. When that happens, the new model is added beside the old one, in a directory
named `next`, and both are checked. The code follows. Then the new model takes the old
one's place. P-6, F-022 and P-7 did this for removal through the API.
