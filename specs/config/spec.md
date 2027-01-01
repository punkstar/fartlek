# Config

**Status:** draft for review · **Capability:** `config` · **API:** none (client side)

`fartlek.toml` describes the runners a machine should have. `fartlek plan` shows what
would change to make the machine match the file, and `fartlek apply` makes the changes.
The file is an input to Fartlek, not its store (D-010).

## The file

```toml
version = 1

[storage]
root = "/Volumes/Data/fartlek"

[metrics]
listen = "127.0.0.1:10062"

[accounts.ci]
kind = "managed"

[accounts.desktop]
kind = "existing"
user = "runner"
path = "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"

[[runners]]
name = "ios-app"
repo = "acme/ios-app"
account = "ci"
labels = ["xcode"]
count = 2

[[runners]]
name = "shared"
org = "example-org"
account = "ci"
group = "Default"
run = "stopped"

[runners.env]
FASTLANE_SKIP_UPDATE_CHECK = "1"
```

- **CFG-1** `version` is required and is `1`. A file with a newer version is refused with
  a message saying which Fartlek can read it. It gets only that error: whatever else is
  in it may be right there.
- **CFG-2** A runner has exactly one of `repo` and `org`.
- **CFG-3** `count`, when greater than 1, stands for that many runners named `<name>-1`
  to `<name>-<count>`, alike in every other way. Without `count` there is one runner,
  named `<name>`.
- **CFG-4** `account` may be left out when the file defines exactly one account. A runner
  may name an account that only the machine has, which is how the file leaves an account
  to the machine. An account that is in neither is a mistake in the file.
- **CFG-5** Every key Fartlek does not know is an error, not a warning. A typo must not
  silently do nothing.
- **CFG-6** An error in the file is reported with the file name, the line and column,
  the offending text and what was expected. All errors in a file are reported together.
  What a variable holds is never shown, not even as the offending text: its name stands
  for it. Only the offending part of a line is quoted.
- **CFG-7** Fartlek puts no secret in the file, and there is no key for a token: a key
  called `token`, `secret` or `password` is answered with how to sign in. A runner's
  variables are the person's own. `export` prints them with what they hold, because
  applying the file would otherwise take them away, and warns of each one that looks
  like a secret: by what it holds, such as a GitHub token, or by its name, such as one
  with `TOKEN`, `SECRET`, `PASSWORD` or `KEY` in it.

## Finding the file

- **CFG-10** `plan` and `apply` read the file named by `--file`. Without it they read
  `./fartlek.toml`, and failing that `/etc/fartlek/fartlek.toml`. They say which file
  they read.

## Plan

- **CFG-20** `fartlek plan` compares the file with the machine and prints the changes it
  would make, one per line, grouped as create, change, replace and remove. It changes
  nothing and needs no GitHub token unless it must check a target.
  It takes `--prune`, to show what `apply --prune` would do. GitHub is asked about a
  target only when a runner would be created or replaced. A target that cannot be used,
  or a GitHub that does not answer, is listed as not possible, and the rest is still
  planned. `plan` ends with 0 also when something is not possible, with 1 for a mistake
  in the file or a storage root that cannot be chosen, with 4 when it needs a token and
  has none, and with 6 when the file is not there.
- **CFG-21** Runners and accounts are matched by name. Targets are compared without regard
  to case, and as GitHub names them now, so a renamed repository does not replace its
  runners. A group called `Default` and no group are different.
- **CFG-22** What a difference leads to:

| Difference | Change |
|---|---|
| A runner in the file that the machine lacks | Create it |
| `labels`, `env` or `run` differ | Change it in place |
| `repo` or `org`, `account` or `group` differ | Replace it: remove, then create |
| A runner on the machine that the file lacks | Remove it, but only with `--prune` |
| An account in the file that the machine lacks | Create or adopt it |
| An account in both whose `path` differs | Change it in place |
| An account in both whose `kind` or `user` differs | Refuse it, and every change to a runner in the file that uses it, and say what differs and what to do. The rest of the plan goes on |
| An account on the machine that the file lacks | Remove it, but only with `--prune` and only if no runner uses it |
| `storage.root` differs, and the machine has no runner and no managed account | Choose it, before anything else, and ask first (CLI-20) |
| `storage.root` differs, and the machine has a runner or a managed account | Refuse the whole plan, and explain STO-14 |
| `metrics.listen` differs, or the machine serves no metrics | Change it in place. `listen = "off"` turns them off (MET-6) |
| The file has no `[metrics]` | Leave the machine's setting alone, also with `--prune` |
| A runner whose way out is `fartlek repair` | Repair it, and ask first (CLI-20) |
| A runner that keeps dying, whose settings match | Leave it alone: its way out is `fartlek start` |
| A runner that is being removed, and is in the file | Replace it |

- **CFG-23** Without `--prune`, runners and accounts missing from the file are listed as
  "not in the file, left alone" and nothing is removed. Whether runners were made with a
  `count` or one by one is no difference. A name that would stand for a runner and for a
  pool is listed as not possible, with what stands in the way; with `--prune` what is in
  the way goes first.
- **CFG-24** A plan that changes nothing says so in one line and exits with success.
- **CFG-25** `plan --json` prints the same plan as data.

## Apply

- **CFG-30** `fartlek apply` prints the plan, then carries it out. If the plan removes or
  replaces anything, it asks first. `--yes` answers for it. A repair asks too, because it
  deletes the runner's directory. No job is ever cancelled: a runner that runs a job is
  not replaced or removed, and the message names `fartlek stop`. `run = "stopped"` waits
  for the job, as `stop` does. A changed `PATH` or variable is not followed by a restart;
  `apply` names the command.
- **CFG-31** Changes are made in an order that always works: storage, then accounts, then
  runners; removals of runners before removals of accounts. Every removal of a runner, also
  that of a replacement, comes before any new runner, because a name may be in the way.
  Stopping a runner that the file wants stopped comes after everything but the removal
  of accounts, because it may wait for a job. Everything depends on the storage root. If
  the daemon would not take the root that the file names, `plan` and `apply` say why,
  print no plan, ask nothing and end with 1. If choosing it fails after the person
  agreed, `apply` lists it and every other change as failed, says once that nothing else
  was begun, and ends with 5.
- **CFG-32** A change that fails does not stop the others that do not depend on it. At the
  end, apply lists what succeeded and what failed and exits with code 5 if anything
  failed. That is 5 also when everything failed, and what the plan called not possible counts
  as failed. Labels and variables are set for one runner at a time, so a busy runner
  stops no other. If a runner was removed to be replaced and cannot be created again, the
  message says that the old one is gone; the next `apply` creates it.
- **CFG-33** Applying the same file twice changes nothing the second time.
- **CFG-34** Apply can be interrupted and run again. It continues from the state the
  machine is in.
- **CFG-35** Apply gets each registration token just before the step that needs it, so a
  long apply never fails on an expired token.

## Export

- **CFG-40** `fartlek export` prints a `fartlek.toml` that describes the machine as it
  is. Applying that file to the same machine changes nothing. That cannot hold for what is
  not whole: a failed runner is in the file, and applying it repairs the runner; a
  half-created account is finished; what is being removed is left out. `export` warns of
  each. It has no `--json`, because what it prints is itself a file.
- **CFG-41** Runners that came from a `count` are exported as one entry with that
  `count`, as long as they are still alike. A pool with a number missing is exported as
  entries of their own.

## Out of scope for the MVP

- Including one file from another, and variables in the file.
- Watching the file and applying it automatically.
- Per-runner storage, schedules and limits.
