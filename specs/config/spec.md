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
  a message saying which Fartlek can read it.
- **CFG-2** A runner has exactly one of `repo` and `org`.
- **CFG-3** `count`, when greater than 1, stands for that many runners named `<name>-1`
  to `<name>-<count>`, alike in every other way. Without `count` there is one runner,
  named `<name>`.
- **CFG-4** `account` may be left out when the file defines exactly one account.
- **CFG-5** Every key Fartlek does not know is an error, not a warning. A typo must not
  silently do nothing.
- **CFG-6** An error in the file is reported with the file name, the line and column,
  the offending text and what was expected. All errors in a file are reported together.
- **CFG-7** The file holds no secrets. There is no key for a token.

## Finding the file

- **CFG-10** `plan` and `apply` read the file named by `--file`. Without it they read
  `./fartlek.toml`, and failing that `/etc/fartlek/fartlek.toml`. They say which file
  they read.

## Plan

- **CFG-20** `fartlek plan` compares the file with the machine and prints the changes it
  would make, one per line, grouped as create, change, replace and remove. It changes
  nothing and needs no GitHub token unless it must check a target.
- **CFG-21** Runners and accounts are matched by name.
- **CFG-22** What a difference leads to:

| Difference | Change |
|---|---|
| A runner in the file that the machine lacks | Create it |
| `labels`, `env` or `run` differ | Change it in place |
| `repo` or `org`, `account` or `group` differ | Replace it: remove, then create |
| A runner on the machine that the file lacks | Remove it, but only with `--prune` |
| An account in the file that the machine lacks | Create or adopt it |
| An account in both whose `path` differs | Change it in place |
| An account in both whose `kind` or `user` differs | Refuse it, and every runner in the file that uses it, and say what differs and what to do. The rest of the plan goes on |
| An account on the machine that the file lacks | Remove it, but only with `--prune` and only if no runner uses it |
| `storage.root` differs | Refuse, and explain STO-14 |

- **CFG-23** Without `--prune`, runners and accounts missing from the file are listed as
  "not in the file, left alone" and nothing is removed.
- **CFG-24** A plan that changes nothing says so in one line and exits with success.
- **CFG-25** `plan --json` prints the same plan as data.

## Apply

- **CFG-30** `fartlek apply` prints the plan, then carries it out. If the plan removes or
  replaces anything, it asks first. `--yes` answers for it.
- **CFG-31** Changes are made in an order that always works: storage, then accounts, then
  runners; removals of runners before removals of accounts.
- **CFG-32** A change that fails does not stop the others that do not depend on it. At the
  end, apply lists what succeeded and what failed and exits with code 5 if anything
  failed.
- **CFG-33** Applying the same file twice changes nothing the second time.
- **CFG-34** Apply can be interrupted and run again. It continues from the state the
  machine is in.
- **CFG-35** Apply gets each registration token just before the step that needs it, so a
  long apply never fails on an expired token.

## Export

- **CFG-40** `fartlek export` prints a `fartlek.toml` that describes the machine as it
  is. Applying that file to the same machine changes nothing.
- **CFG-41** Runners that came from a `count` are exported as one entry with that
  `count`, as long as they are still alike.

## Out of scope for the MVP

- Including one file from another, and variables in the file.
- Watching the file and applying it automatically.
- Per-runner storage, schedules and limits.
