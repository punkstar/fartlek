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

Observed on 2026-12-30 with release v2.339.1, by the hand-started "Real release"
workflow on `main`: GitHub's releases API reports a `digest` of the form `sha256:<hex>`
for each asset, it agrees with the checksum in the release's notes, and all four packages
download and verify.

## Configuring

| Fact | Source |
|---|---|
| `config.sh` refuses to run as root unless `RUNNER_ALLOW_RUNASROOT` is set | `src/Misc/layoutroot/config.sh` |
| Any input can be given as an environment variable named `ACTIONS_RUNNER_INPUT_<NAME>` instead of a command-line argument. Secret inputs given this way are masked in the runner's own logs | `src/Runner.Listener/CommandSettings.cs` |
| Configure accepts the inputs `url`, `token`, `name`, `labels`, `work`, `runnergroup` and the flags `--unattended`, `--replace`, `--ephemeral`, `--disableupdate`, `--no-default-labels` | `src/Runner.Listener/CommandSettings.cs` |
| Remove accepts `token` and the flag `--local` | `src/Runner.Listener/CommandSettings.cs` |
| `remove --local` deletes the runner's local credentials and settings and does not contact GitHub | `src/Runner.Listener/Runner.cs`, `Configuration/ConfigurationManager.cs` |
| `remove` with a token, in a directory that no longer holds the local registration, prints `Cannot connect to server, because config files are missing. Skipping removing runner from the server.`, removes nothing on GitHub and succeeds | `src/Runner.Listener/Configuration/ConfigurationManager.cs` |
| A configured runner keeps `.runner`, `.credentials` and `.credentials_rsaparams` in its directory | `src/Runner.Common/HostContext.cs` |

## Running

| Fact | Source |
|---|---|
| `run.sh` starts the listener and starts it again when it exits with code 2 (a retryable error, or after a self-update). Any other code ends `run.sh` | `src/Misc/layoutroot/run.sh`, `run-helper.sh.template` |
| The listener's exit codes: 0 stopped, 1 fatal error, 2 retryable, 3 and 4 updating, 5 session conflict, 7 version no longer accepted | `src/Runner.Common/Constants.cs` |
| Before anything else, the listener lists its own directory and each one above it, up to `/`, and ends with an error if it may not. That holds for registering, for running and for `--version` | `src/Runner.Listener/Program.cs`, `src/Runner.Sdk/Util/IOUtil.cs` |
| The runner updates itself in place unless configured with `--disableupdate` | `src/Runner.Listener/CommandSettings.cs` |
| The listener reads a `.env` file in the runner's directory at start. Each line `NAME=value` sets that variable in its environment, in place of one that is there. A line `NAME=` with no value removes the variable | `src/Runner.Listener/Program.cs`, `LoadAndSetEnv` |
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

## When GitHub no longer has the registration

A registration disappears when someone removes it on GitHub, when Fartlek removes it
through the API, or when GitHub drops a runner that has not connected for a long time.
The listener writes these lines to standard error.

| Line | When | Source |
|---|---|---|
| `Failed to create a session. The runner registration has been deleted from the server, please re-configure. Runner registrations are automatically deleted for runners that have not connected to the service recently.` | At start. The listener cannot open a session and ends | `src/Runner.Listener/MessageListener.cs`, `BrokerMessageListener.cs` |
| `The runner no longer exists on the server. Cleaning up local configuration.` | While it is listening. The listener then deletes its own local registration, the same files `remove --local` deletes, and ends | `src/Runner.Listener/Runner.cs` |
| `An error occurred: Not configured. Run config.(sh/cmd) to configure the runner.` | At start, when the directory holds no local registration | `src/Runner.Listener/Configuration/ConfigurationManager.cs` |

So a runner that was listening when its registration went away is left with no local
registration, and the next start of its service prints the third line.

Fartlek does not use the runner's `remove` command (RUN-95).

## The runner's own macOS service

GitHub's `svc.sh` installs a per-user LaunchAgent in `~/Library/LaunchAgents`, refuses to
run under sudo, and loads it as the signed-in user. Its property list sets `RunAtLoad`,
`ProcessType` `Interactive` and `SessionCreate`, and runs a wrapper that turns SIGTERM
into SIGINT for the runner (`src/Misc/layoutbin/actions.runner.plist.template`,
`darwin.svc.sh.template`, `runsvc.sh`).

Fartlek does not use `svc.sh`. These settings are a starting point for spike S-1.
