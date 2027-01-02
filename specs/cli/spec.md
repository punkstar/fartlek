# CLI

**Status:** accepted · **Capability:** `cli` · **API:** none

The command line is how scripts use Fartlek and how most people will first meet it. It
has to be pleasant for a person and dependable for a script at the same time.

## Rules for every command

### Output

- **CLI-1** Results go to standard output. Progress, prompts, warnings and errors go to
  standard error. Piping a command's output never captures a spinner or a prompt.
- **CLI-2** Every command that prints results accepts `--json` and then prints one JSON
  document and nothing else on standard output. The JSON's shape is part of the
  interface: fields are added, never renamed or removed.
- **CLI-3** Colour, spinners and progress bars appear only when the stream is a
  terminal. `NO_COLOR`, `--no-color` and `TERM=dumb` turn colour off. `--color always`
  turns it on.
- **CLI-4** Nothing depends on colour alone. Every state is also a word or a symbol.
- **CLI-5** Tables fit the terminal's width by shortening the least important columns,
  never by wrapping lines. When output is not a terminal, tables are not truncated.
- **CLI-6** Where the terminal supports links, a runner's target links to its page on
  GitHub.
- **CLI-7** `--quiet` prints only errors, and whatever was asked for as data: `--json`
  output and completion scripts. `--verbose` adds what Fartlek is doing and why.
- **CLI-8** Every command accepts `--socket <path>`, and reads the `FARTLEK_SOCKET`
  environment variable, to say which daemon it talks to. The option wins over the
  variable. With neither, it talks to the system's daemon. This is how a client reaches
  a simulated daemon.
- **CLI-9** `logs --follow --json` prints one JSON document per line, for as long as it
  follows. `follow <operation> --json` keeps to CLI-2: it prints one document when the
  operation has ended, and the steps go to standard error meanwhile.

### Errors

- **CLI-10** An error says what failed, why, and what to do next, in that order, and
  names the command that does it when there is one.
- **CLI-11** A mistyped command, flag or runner name gets a "did you mean" suggestion.
- **CLI-12** Exit codes are part of the interface:

| Code | Meaning |
|---|---|
| 0 | Success |
| 1 | The command failed |
| 2 | The command line was wrong |
| 3 | The daemon could not be reached |
| 4 | GitHub sign-in is missing or lacks a permission |
| 5 | Some of several things failed |
| 6 | The thing named does not exist |
| 7 | Refused: it needs confirmation, or `--now`, or another flag the message names |

- **CLI-15** A command given several names ends with exit code 5 when some of them
  failed, and with 1 when all of them did, whatever code each would have ended with by
  itself. That holds once the command has begun to act. A name that does not exist ends
  it with 6 before anything is done. A command that looks at every runner before it
  acts, as `rm`, `repair` and `label` do, ends with the code of the first that cannot be
  done, and has then done nothing to any of them. `env` is not one of these: it changes
  each runner by itself.

- **CLI-13** When the daemon cannot be reached, the message says whether it is not
  installed, not running, or refusing this user, and gives the command for each case.
- **CLI-14** When the daemon refuses this user, the message depends on the system. On
  macOS the control group is `admin`, so it says that only administrators of this Mac can
  use Fartlek, and suggests no command: joining that group would make the person an
  administrator. On Linux it gives the command that adds the user to the `fartlek` group.

### Asking

- **CLI-20** A command that removes or replaces something shows what it will do and
  asks first. `--yes` answers for it. That includes removing a runner, an account or the
  daemon's service, repairing a runner, taking a name over with `--replace`, installing
  the daemon in place of another program's, and choosing another storage root. Signing
  in and out do not ask.
- **CLI-21** When standard input is not a terminal, a command that would ask does not
  ask. It stops with exit code 7 and says to pass `--yes`.
- **CLI-22** `--dry-run` is accepted by every command that changes something, and shows
  what it would do without doing it. Signing in and out are among them.
  A dry run asks the daemon what it would refuse, so that it finds what the real command
  would find: a name that is taken or does not exist, a directory, an account, the storage
  root, another operation on the same runner. What only GitHub knows, the client finds out
  as it does for the real command. A token given to a dry run is not used.

### Names

- **CLI-30** Where a command takes a runner name, it takes several, and `--all`. A name
  may be a pool's name, which stands for every runner in the pool.
  `--all` together with names is refused, because it would be unclear what was meant. On
  a machine without runners `--all` succeeds and says that there is nothing to do, so that
  the steps of CLI-55 can be run again. With `--all` or a pool's name, a runner that the
  command has nothing to do for is left alone, and that is no failure: `repair` leaves
  alone a runner that nothing is wrong with, and `stop` one that has failed, because
  nothing of it runs. `--verbose` says which were left alone and why. A runner that is
  named itself is refused as before. What cannot be done to a runner that the command was
  meant for is still a failure: `start --all` with a failed runner ends with 5 (CLI-15).
- **CLI-31** Shell completion completes commands, flags, runner names, account names and
  targets. Names come from the daemon at the moment of completion. Completion never
  prints an error and never takes more than half a second.
  A pool's name is completed wherever a runner's is. Targets are the ones that runners on
  this machine have: GitHub is not asked. The daemon gets 300 ms to answer, and without
  an answer there are no names. An operation's id is not completed. The script asks
  `fartlek` itself for the words each time, and the library that makes it does not
  promise that one version's script works with another's. So `fartlek completions --help`
  says to have the shell read the script at each start, and a package that installs the
  script as a file makes it from the version it installs (REL-12).

### Waiting

- **CLI-40** A command that starts an operation follows it to the end by default, showing
  each step as it happens, and exits with the operation's result. `--no-wait` returns as
  soon as the operation has started and prints its id.
- **CLI-41** Ctrl-C while following an operation stops following. It does not cancel the
  operation, and the message says so and how to see it again. The command then exits
  with code 130, as a command interrupted from the keyboard does.
- **CLI-43** `fartlek follow <operation>` follows an operation that is already running,
  by its id, or shows how a finished one ended. It exits with the operation's result.
- **CLI-42** Listing commands accept `--watch`, which redraws as things change.
  They are `ls`, `account ls` and `jobs`. `--watch` does not go with `--json`, which is
  one document (CLI-2), and with `--quiet` there is nothing to watch. On a terminal a list
  longer than the window is cut at the end and says how many lines are missing. Away from
  a terminal each new list is printed below the last.

## Commands

With no arguments, on a terminal, `fartlek` opens the TUI. With no arguments and no
terminal, it prints help.

| Command | What it does |
|---|---|
| `fartlek setup` | First-run guide: installs the daemon, chooses storage, makes an account, checks sign-in, offers to add a runner. `--yes`, `--runner <target>`, `--no-runner` |
| `fartlek add <target>` | Adds runners for a repository or organisation. `--name`, `--account`, `--labels`, `--count`, `--group`, `--env`, `--replace`, `--stopped`, `--gui` |
| `fartlek ls` | Lists runners: state, name, target, account, current job, time in state |
| `fartlek status [name…]` | One runner in detail, or a summary of the machine |
| `fartlek start <name…>` | Starts runners |
| `fartlek stop <name…>` | Stops runners after their current jobs. `--now`, `--timeout` |
| `fartlek restart <name…>` | Stops, then starts |
| `fartlek rm <name…>` | Removes runners from this machine and from GitHub. `--now`, `--local`, and `--leave-data` when the storage root is lost (STO-26) |
| `fartlek repair <name…>` | Registers a runner again when its registration was lost. `--replace`, `--now` |
| `fartlek label <name…>` | Sets runners' labels. `--labels` replaces all of them and `--clear` takes all away; one of the two is required |
| `fartlek env <name…>` | Shows a runner's extra environment variables, or changes them. `KEY=VALUE…`, `--unset KEY`, `--clear`. Says that a change applies at the next start, and names the command that restarts |
| `fartlek logs <name…>` | Prints runners' logs. `--follow`, `--since`, `--lines`. With several runners each line begins with its runner's name |
| `fartlek follow <operation>` | Follows an operation that is running, or shows how it ended |
| `fartlek jobs [name…]` | Job history. `--since`, `--result` |
| `fartlek open <name>` | Opens the runner's page on GitHub in the browser |
| `fartlek plan` | Shows what `apply` would change. `--file`, `--prune` |
| `fartlek apply` | Makes the machine match `fartlek.toml`. `--file`, `--prune`, `--yes` |
| `fartlek export` | Prints the machine's runners as `fartlek.toml` |
| `fartlek account ls`, `create`, `adopt`, `rm`, `path` | Manages accounts. `create` and `adopt` take `--path`. `account path <name>` shows the `PATH` an account's runners start with, `account path <name> <path>` sets it, and `--default` goes back to the default. `rm` takes `--leave-data` when the storage root is lost (STO-26) |
| `fartlek storage status`, `init` | Shows or chooses the storage root |
| `fartlek metrics status`, `on`, `off`, `dashboard` | Manages the page that Prometheus reads (MET-1). `on` takes `--listen <address:port>`. `dashboard` prints the dashboard for Grafana |
| `fartlek auth status`, `login`, `logout` | Manages GitHub sign-in |
| `fartlek fallback token <owner/name…>` | Saves the token that the fallback action needs as a secret of repositories (GH-50). `--org`, `--with-token`, `--no-browser`, `--yes` |
| `fartlek doctor` | Checks the daemon, storage, accounts, sign-in and every runner, and says how to fix what it finds. `--simulate`, `--dir` |
| `fartlek doctor accept <rule> <account>` | Accepts a warning about an account, so that it needs nobody any more (ACC-48). `--undo` takes that back |
| `fartlek daemon install`, `uninstall`, `status`, `restart`, `run` | Manages the daemon itself. `run` takes `--simulate`, `--dir` and `--empty` (DMN-8, DMN-9) |
| `fartlek completions <shell>` | Prints a completion script |
| `fartlek version` | Versions of the client and the daemon |
| `fartlek shim <name>` | Internal. Run by a runner's service; hidden from help |

- **CLI-50** `add` with no `--name` names the runner after the repository or the
  organisation, adding a number when that name is taken.
- **CLI-51** `add` for a target that already has runners here adds more; it never
  replaces them.
- **CLI-52** `daemon install`, `daemon uninstall` and `daemon restart` need root and say
  so, with the exact `sudo` command, when run without it. No other command needs `sudo`.
  With `--dry-run` they need no root. `uninstall` asks first (CLI-20). `install` and
  `restart` wait up to 30 seconds for the daemon to answer, and end with exit code 3 if
  it does not.
- **CLI-57** `daemon install`, `uninstall`, `status` and `restart` take
  `--simulate --dir <directory>` and then act on a pretend machine in that directory,
  without root. The two options go together. When `--socket` or `FARTLEK_SOCKET` names
  a daemon and `--simulate` is not given, the three that change the service refuse:
  that is somebody trying things out who forgot the options.
- **CLI-53** `fartlek doctor` exits 0 when everything is healthy, 5 when something needs
  attention, and prints each finding with the rule it comes from.
  What could not be checked needs attention too: it is not known to be healthy. A runner
  that has failed or is blocked is a finding. One that only waits for the storage root is
  not one of its own, because the storage's finding says it (STO-30). Where Fartlek does
  not know the system's layout, `doctor` stops with exit code 1 and says so. It takes
  `--simulate --dir` as `daemon status` does (CLI-57), because it has to work without a
  daemon. `fartlek status` without names says in one line how many findings there are and
  names `doctor`; it does not list them. A runner that is blocked or has failed keeps its
  own sentences in `status` and is not counted a second time.
- **CLI-58** `fartlek doctor accept <rule> <account>`, such as `accept ACC-44 ci`, prints what
  was accepted. The finding itself names the command. It does not ask, because `--undo` takes
  it back. To accept what is accepted already, or to take back what is not, succeeds and
  says that nothing was changed. If there is no such finding, it ends with 6. If the rule is
  not one that can be accepted, it ends with 1, and says which can.
- **CLI-54** `fartlek setup` can be run again at any time. It skips what is already done
  and never undoes anything.
  `--yes` takes what is proposed: the storage root as it is, and the account `ci`. What a
  runner is for cannot be proposed, so with `--yes`, or without a terminal, it takes
  `--runner <target>` or `--no-runner`, and without either it stops with exit code 7
  before it begins. Storage is asked about only while it can still be chosen (STO-14).
  The daemon counts as installed when it answers. One that is installed and does not run
  is started, and one of another version is left alone, with DMN-61's warning. A runner
  that failed and can be repaired is repaired, if there is no other: that is what an
  interrupted `add` leaves. With `--json` it prints one document at the end, and none if
  a step fails.
- **CLI-56** With no daemon to ask, `fartlek version` still prints the client's version,
  then exits 3.
- **CLI-55** `fartlek uninstall` does not exist in the MVP. Removing Fartlek is
  `fartlek rm --all`, `fartlek account rm` for each managed account, then
  `fartlek daemon uninstall`, and `doctor` confirms nothing is left.
  `daemon uninstall` deletes the state directory when nothing is left in it (DMN-15). On a
  machine without Fartlek, `doctor`'s first finding is that the daemon is not installed,
  so it ends with 5, and it then says that nothing is left: no service, no program, no
  user that Fartlek made and no directory. A machine that never had Fartlek looks the
  same.

## Delights

Small things that make the difference between a tool that works and one people like.
Each is a work item of its own after the commands exist.

In the MVP:

- Steps of a long operation shown as a live checklist, with the time each took.
- A summary line after anything that changed several runners: 3 added, 1 failed. It is
  part of the result, on standard output, for people and not with `--json`. When all
  failed there is none, and the error says so.
- `fartlek ls` grouping runners by pool, with a one-line health summary above the table.
- Durations and times written for people: "3 minutes ago", "for 2 hours". In a table's
  `FOR` and `TOOK` columns they stay short, as `2h`, so that a narrow terminal does not
  cut a job's name for them.
- `fartlek status` with nothing wrong printing one calm line, not a wall of green. It says
  "All is well." only when it said nothing else: no runner needs somebody, there is no
  finding, nothing was left unchecked and no warning was given.

After the MVP:

- A desktop notification, or a terminal notification, when a job finishes.
- A prompt segment and a status-bar snippet showing how many runners are busy.
- `fartlek jobs --stats`: how long jobs take, how often they fail, by runner and by day.
- Man pages.
