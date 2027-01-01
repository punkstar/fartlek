# Architecture

How Fartlek is put together. The capability specs say what each part must do; this
document says where each part lives and how the parts meet.

## The pieces

```
  person ── fartlek (CLI) ──┐                         ┌── launchd / systemd
  person ── fartlek (TUI) ──┼── gRPC, local socket ── fartlek daemon (root)
                            │                         ├── SQLite store
          GitHub REST API ──┘                         └── storage root (runner data)
          (clients only)
                                 service per runner:  fartlek shim ── GitHub's runner
                                                      (runs as the runner's account)
```

- **Daemon.** Runs as root. Owns the store, the storage root and the runner services.
  Never talks to GitHub with a credential (D-007). It fetches only public release data.
- **CLI and TUI.** Run as the person using them. They talk to the daemon over the
  socket and to GitHub with that person's token.
- **Shim.** The command a runner's service executes. It runs as the runner's account,
  starts GitHub's runner and stays alive as its parent.
- **GitHub's runner.** The unmodified `actions/runner` release, one copy per runner.

## One name per capability

A capability has the same name in its spec folder, its Protobuf package, its Rust module
and its CLI noun, so one search finds all of it.

| Capability | Spec | Protobuf package | What it covers |
|---|---|---|---|
| `daemon` | [daemon/](daemon/spec.md) | `fartlek.daemon.v1` | The daemon process, the socket, the API's rules, the store |
| `runners` | [runners/](runners/spec.md) | `fartlek.runners.v1` | Installing, registering, running and removing runners; logs and jobs |
| `accounts` | [accounts/](accounts/spec.md) | `fartlek.accounts.v1` | The user accounts runners run as |
| `storage` | [storage/](storage/spec.md) | `fartlek.storage.v1` | Where runner data lives, including external volumes |
| `github` | [github/](github/spec.md) | none (client side) | Signing in, targets, tokens, the GitHub calls Fartlek makes |
| `config` | [config/](config/spec.md) | none (client side) | `fartlek.toml`, `plan`, `apply`, `export` |
| `cli` | [cli/](cli/spec.md) | none | Commands, output, exit codes |
| `tui` | [tui/](tui/spec.md) | none | The terminal interface |
| `gui` | [gui/](gui/spec.md) | part of `runners` | Jobs that need a desktop session (M6) |
| `linux` | [linux/](linux/spec.md) | part of `runners` | Linux jobs in virtual machines on the Mac (M10) |
| `metrics` | [metrics/](metrics/spec.md) | `fartlek.metrics.v1` | The page that Prometheus reads, and the dashboard for Grafana |
| `release` | [release/](release/spec.md) | none | Building, signing, installing, upgrading |
| `site` | [site/](site/spec.md) | none | The website. No part of the program |

## Repository layout

The repository holds the program, the website, the brand (D-018) and an action for workflows
(D-022).

| Path | What it holds |
|---|---|
| `app/` | The program, a Rust workspace. `cargo` commands are run here |
| `site/` | The website ([site/](site/spec.md)). A Cloudflare Worker |
| `brand/` | The logo, the colours and type, and the guide to using them |
| `actions/runner-fallback/` | An action that uses a self-hosted runner when one is free. Other people's work, kept here with its licence and credit |
| `specs/` | Decisions, the plan, and one folder per capability, written before its code |
| `app/proto/fartlek/<capability>/v1/` | The API definitions |
| `app/crates/fartlek/` | The executable: argument parsing, the CLI commands, wiring |
| `app/crates/fartlek-core/` | The rules: types, validation, state machines, planning. No I/O, no async, no clock |
| `app/crates/fartlek-api/` | Rust generated from `proto/`, and the client that connects to the socket |
| `app/crates/fartlek-daemon/` | The API server, the reconciler, the runner installer, the shim |
| `app/crates/fartlek-store/` | The only code that touches SQLite, and its migrations |
| `app/crates/fartlek-platform/` | The platform seam: traits, and the `macos`, `linux` and `fake` implementations |
| `app/crates/fartlek-github/` | The GitHub client and the fake GitHub server used in tests |
| `app/crates/fartlek-gateway/` | The network of a Linux machine (LNX-22 to LNX-25): takes the guest's packets and opens the connections that it may. Knows nothing of the rest of Fartlek |
| `app/crates/fartlek-tui/` | The terminal interface |
| `app/crates/xtask/` | Repository commands: `check`, `gen`, `demo`, `release` |
| `CLAUDE.md` | How agents work in this repository |

Rules that go with the layout:

1. `fartlek-core` depends on no other Fartlek crate and does no I/O. Every rule that can
   be stated without touching the outside world lives there and is tested there.
2. Only `fartlek-store` opens the database. Only `fartlek-platform` calls operating-system
   facilities for accounts, services, mounts and sessions. Only `fartlek-github` talks to
   GitHub.
3. The CLI and the TUI reach the daemon only through `fartlek-api`. They never open the
   store or the storage root.
4. Generated code is committed. `cargo xtask gen` regenerates it and `cargo xtask check`
   fails when it is stale.
5. A change to `proto/` must stay compatible with `main`. A check blocks one that is not.
6. `app/` and `site/` take nothing from each other. The site takes its look from `brand/`.
   `actions/` takes nothing from any of them, and none of them takes anything from it.

In these rules and in the other specs, a path that begins with `crates/` or `proto/` is
inside `app/`.

## The platform seam

Everything that differs between operating systems sits behind traits in `fartlek-platform`.
The daemon is written against the traits and never against an operating system.

| Trait | Answers |
|---|---|
| `Accounts` | Does this user exist, what are its ids and groups, create or delete a managed account |
| `Supervisor` | Create, start, stop, remove and inspect a runner's service |
| `Volumes` | What filesystem holds this path, is ownership honoured, how much space is free, tell me when mounts change |
| `Sessions` | Is this user signed in to a desktop session, tell me when that changes |
| `Exec` | Run this program as this account, or under a bare user id (RUN-98), with this environment, and give me its output |
| `Directories` | Make a directory or a file that belongs to an account, inside a directory only root can change, and remove the directory when it is empty |
| `Hardware` | Which operating system and processor this is, and how many cores it has |
| `Layout` | Where the state directory, the socket, the logs and the installed copy of the program go on this system |
| `DaemonService` | Install, remove, inspect and restart the daemon's own system service. It never sees a runner's service, as `Supervisor` never sees the daemon's |

The client has one seam of its own, `Keychain`, which keeps the saved GitHub token
(GH-3). It is in `fartlek-platform` with the others and is no part of the daemon.

There are three implementations:

- `macos` — the first real one.
- `linux` — the second, after the MVP.
- `fake` — keeps everything in memory and under one temporary directory. It can be told
  to fail in chosen ways. It is what simulation mode (D-011) and most tests use.

A trait method is added only when a spec needs it. Every method is implemented by `fake`
in the same pull request that adds it.

## How one command flows

`fartlek add acme/ios-app` shows every part working together.

1. The CLI resolves a GitHub token ([github/spec.md](github/spec.md)) and checks that the
   person can administer the repository.
2. It asks GitHub for a registration token, which lasts one hour.
3. It calls the daemon's `CreateRunner` with the runner's description and that token.
4. The daemon validates the request with `fartlek-core`, records the runner in the store
   and starts an operation. From here the CLI only watches the operation's progress.
5. The daemon makes sure the runner package is downloaded and verified, then, acting as
   the runner's account, unpacks it into the runner's directory under the storage root.
6. Still as that account, it runs the runner's own configuration script with the token.
   The token is passed in the environment, is never written down and is dropped as soon
   as the script exits.
7. It asks the supervisor to create and start the runner's service. The service runs the
   shim, and the shim runs GitHub's runner.
8. The shim's output is captured. The daemon reads it to learn when the runner is
   listening and when jobs start and finish.

## Libraries

These are the choices to start from. An implementer checks each library's current
documentation before using it and never relies on memory for an API; these ecosystems
move quickly.

| Need | Choice |
|---|---|
| Async runtime | tokio |
| API | tonic and prost; `buf` for linting and compatibility checks |
| Command line | clap, with its completion and man-page generators |
| Terminal interface | Ratatui with crossterm |
| Store | rusqlite with bundled SQLite |
| HTTP | reqwest with rustls |
| Configuration | `toml` to read, `toml_edit` to write |
| Errors people see | miette, so a configuration error points at its line |
| Tests | insta for snapshots; a mock HTTP server for GitHub |
| Demos | VHS tapes, recorded against simulation mode |
| Releases | A workflow of our own (D-017) |
| Concurrency models | TLA+, checked with TLC |

Adding a dependency that is not in this table is fine when a work item needs it. The pull
request says why. Swapping one of these choices is a spec change.

## Testing layers

| Layer | What runs | Where |
|---|---|---|
| Rules | Unit and property tests of `fartlek-core` | Anywhere |
| Daemon | The real daemon against the fake platform and fake GitHub, over a real socket | Anywhere |
| CLI | Snapshot tests of commands against a simulated daemon | Anywhere |
| TUI | Snapshot tests of rendered frames | Anywhere |
| Platform | The `macos` implementation against real launchd, real accounts and real volumes | macOS only, on a machine it is safe to change |
| Model | The TLA+ model of the runner lifecycle | Anywhere with Java |

Every numbered rule in a spec is proven by at least one test, and the test names the rule
it proves. Platform tests create accounts and services, so they run only when
`FARTLEK_TEST_DESTRUCTIVE=1` is set, and never on someone's working machine by accident.
