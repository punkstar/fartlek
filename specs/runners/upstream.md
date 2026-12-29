# What GitHub's runner does

Facts about `actions/runner` that the runners spec relies on. Each was read from the
runner's source at commit `55f52e5` (version 2.339.0, 2026-12-16) and names the file it
came from. They are observations of that version, not promises: a work item that depends
on one checks it against the version it installs.

## Packages

| Fact | Source |
|---|---|
| Releases are published at `github.com/actions/runner/releases/download/v<version>/<asset>` | `releaseNote.md` |
| Assets are named `actions-runner-osx-arm64-<version>.tar.gz`, `…-osx-x64-…`, `…-linux-x64-…`, `…-linux-arm64-…` | `releaseNote.md` |
| Each release's notes list a SHA-256 for every asset, between `<!-- BEGIN SHA osx-arm64 -->` and `<!-- END SHA osx-arm64 -->` markers | `releaseNote.md` |

Not yet observed: GitHub's releases API is expected to report a `digest` for each asset.
The package work item confirms this before relying on it.

## Configuring

| Fact | Source |
|---|---|
| `config.sh` refuses to run as root unless `RUNNER_ALLOW_RUNASROOT` is set | `src/Misc/layoutroot/config.sh` |
| Any input can be given as an environment variable named `ACTIONS_RUNNER_INPUT_<NAME>` instead of a command-line argument. Secret inputs given this way are masked in the runner's own logs | `src/Runner.Listener/CommandSettings.cs` |
| Configure accepts the inputs `url`, `token`, `name`, `labels`, `work`, `runnergroup` and the flags `--unattended`, `--replace`, `--ephemeral`, `--disableupdate`, `--no-default-labels` | `src/Runner.Listener/CommandSettings.cs` |
| Remove accepts `token` and the flag `--local` | `src/Runner.Listener/CommandSettings.cs` |
| `remove --local` deletes the runner's local credentials and settings and does not contact GitHub | `src/Runner.Listener/Runner.cs`, `Configuration/ConfigurationManager.cs` |
| A configured runner keeps `.runner`, `.credentials` and `.credentials_rsaparams` in its directory | `src/Runner.Common/HostContext.cs` |

## Running

| Fact | Source |
|---|---|
| `run.sh` starts the listener and starts it again when it exits with code 2 (a retryable error, or after a self-update). Any other code ends `run.sh` | `src/Misc/layoutroot/run.sh`, `run-helper.sh.template` |
| The listener's exit codes: 0 stopped, 1 fatal error, 2 retryable, 3 and 4 updating, 5 session conflict, 7 version no longer accepted | `src/Runner.Common/Constants.cs` |
| The runner updates itself in place unless configured with `--disableupdate` | `src/Runner.Listener/CommandSettings.cs` |
| The listener reads a `.env` file in the runner's directory at start and adds its lines to its environment | `src/Runner.Listener/Program.cs` |
| Diagnostic logs go to `_diag/` in the runner's directory | `src/Runner.Common/Constants.cs` |

## What it prints

The listener writes these lines to standard output. `<time>` is UTC in the form
`2026-12-29 17:18:00Z`.

| Line | Meaning | Source |
|---|---|---|
| `√ Connected to GitHub` | The runner has a session with GitHub | `src/Runner.Listener/MessageListener.cs` |
| `<time>: Listening for Jobs` | Idle and ready | `src/Runner.Listener/Runner.cs` |
| `<time>: Running job: <job name>` | A job started | `src/Runner.Listener/JobDispatcher.cs` |
| `<time>: Job <job name> completed with result: <result>` | A job ended | `src/Runner.Listener/JobDispatcher.cs` |

The runner can also report job starts and ends to a TCP "monitor socket". Fartlek does not
use it: the start message includes the job's access token
(`src/Runner.Common/JobNotification.cs`).

## The runner's own macOS service

GitHub's `svc.sh` installs a per-user LaunchAgent in `~/Library/LaunchAgents`, refuses to
run under sudo, and loads it as the signed-in user. Its property list sets `RunAtLoad`,
`ProcessType` `Interactive` and `SessionCreate`, and runs a wrapper that turns SIGTERM
into SIGINT for the runner (`src/Misc/layoutbin/actions.runner.plist.template`,
`darwin.svc.sh.template`, `runsvc.sh`).

Fartlek does not use `svc.sh`. These settings are a starting point for spike S-1.
