# TUI

**Status:** draft for review · **Capability:** `tui` · **API:** none

Running `fartlek` with no arguments opens the terminal interface: a live view of every
runner on the machine, with everything the CLI can do one or two keys away. It is the
part of Fartlek people will show each other, so it gets the care of a product, not of an
admin screen.

## Principles

- **TUI-1** It is live. Everything on screen changes as the machine changes, without a
  refresh key and without polling the daemon.
- **TUI-2** It starts instantly. The first frame is drawn before the daemon has answered,
  and fills in when it does.
- **TUI-3** Everything can be done from the keyboard, and the keys for the current screen
  are always shown at the bottom. `?` shows all of them.
- **TUI-4** The mouse works too: click to select, scroll to scroll, click a tab to open
  it.
- **TUI-5** It never traps anyone. `q` or Ctrl-C leaves from any screen, `Esc` goes back
  one step, and leaving never cancels work the daemon is doing.
- **TUI-6** It can do nothing the CLI cannot. Every action in the TUI is an API call the
  CLI also makes, and where it helps the TUI shows the equivalent command.
- **TUI-7** It respects the terminal: the terminal's own colours by default, light and
  dark backgrounds, `NO_COLOR`, any width from 60 columns up, and resizing at any moment.
  Below 60 columns or 15 rows it says the window is too small, and recovers when it
  grows.
- **TUI-8** It restores the terminal exactly as it found it when it exits, including when
  it crashes.

## Colour and state

- **TUI-10** Colour carries state, and every state is also a word and a symbol (CLI-4).

| State | Symbol | Colour |
|---|---|---|
| `idle` | `●` | green |
| `busy` | `◆` | blue |
| `starting`, `installing`, `registering`, `draining`, `removing` | spinner | blue |
| `stopped` | `○` | dim |
| `blocked` | `▲` | amber |
| `failed` | `✗` | red |

- **TUI-11** Amber means one thing everywhere in Fartlek: a person is needed. A blocked
  runner, an expired sign-in and a missing volume are amber. Nothing else is.
- **TUI-12** Motion is used only for work in progress. Nothing idle moves.

## Screens in the first version

### Dashboard

The home screen. A header with the machine's health, a table of runners, and a footer of
keys.

```
 fartlek · mini.local                      daemon ● · storage ● 412 GB free · github ● octocat
 ────────────────────────────────────────────────────────────────────────────────────────────────
   STATE      NAME        TARGET              ACCOUNT   JOB                          FOR
 ◆ busy       ios-app-1   acme/ios-app        ci        build-and-test / ios         3m 12s
 ● idle       ios-app-2   acme/ios-app        ci        —                            41m
 ● idle       web         acme/web            ci        —                            2h
 ▲ blocked    mac-app     acme/mac-app        desktop   needs a desktop session      6m
 ○ stopped    shared      example-org         ci        —                            1d
 ────────────────────────────────────────────────────────────────────────────────────────────────
 5 runners · 1 busy · 1 needs you            enter open · a add · s start/stop · l logs · ? help
```

- **TUI-20** The header shows the daemon, the storage root and the GitHub sign-in, each
  with its state. When one needs a person, the header says what to do in a few words.
- **TUI-21** Runners are grouped by pool and sorted so that anything needing a person is
  at the top. `/` filters by any text in the row. `o` changes the order.
- **TUI-22** A row's "FOR" column counts up live.
- **TUI-23** Several rows can be selected with `space`, and actions then apply to all of
  them.
- **TUI-24** With no runners, the dashboard is not an empty table. It says what Fartlek
  is in a sentence and offers `a` to add the first runner.
- **TUI-25** With no daemon, the dashboard says so and shows the command that installs or
  starts it, and connects by itself once the daemon is there.

### Runner

Opened with `enter`. Three tabs: Overview, Jobs, Logs.

- **TUI-30** Overview shows everything `fartlek status <name>` shows, and for a blocked
  or failed runner, the reason and the one thing to do next.
- **TUI-31** Jobs lists the runner's history, newest first, with result and duration,
  and a small chart of durations over time.
- **TUI-32** Logs follows the runner's log. `f` toggles following, `/` searches, `n` and
  `N` step through matches, `w` toggles wrapping, `g` and `G` jump to the ends. Scrolling
  up pauses following and a marker shows that newer lines are waiting.
- **TUI-33** The log view keeps up with a runner printing thousands of lines a second
  without falling behind or using unbounded memory.

### Adding a runner

Opened with `a`. A short guided flow.

- **TUI-40** Step one picks a target: a list of the person's repositories and
  organisations, filtered as they type, most recently pushed first. A target not in the
  list can be typed in full.
- **TUI-41** Step two sets name, account, labels and count, each with a sensible default
  already filled in. `enter` on the last field adds the runner.
- **TUI-42** Progress is shown as the same live checklist the CLI shows, and the flow
  returns to the dashboard with the new runner selected.
- **TUI-43** Anything that would stop the add (no sign-in, no permission on the target,
  no account, storage unavailable) is said before the person fills in the form, not
  after.

### Actions

- **TUI-50** `s` starts or stops, `r` restarts, `d` removes, `L` edits labels. Stopping
  and removing a busy runner offer "after this job" and "now".
- **TUI-51** Removing asks for confirmation and names what will be removed, including the
  registration on GitHub.
- **TUI-52** An action's result appears where the action was taken. A failure stays on
  screen until dismissed and says what to do next.

### Doctor

- **TUI-60** `D` opens the same checks `fartlek doctor` runs, shown as a list with each
  finding's state and fix.

### Help and the palette

- **TUI-70** `?` shows every key for the current screen and the global ones.
- **TUI-71** `:` or Ctrl-P opens a command palette: type a few letters of any action or
  runner name and run it.

## Keys everywhere

`j`/`k` and the arrow keys move. `g`/`G` jump to the ends. `tab` and `shift-tab` move
between tabs and fields. `Esc` goes back. `q` quits. Numbers `1` to `9` jump to that tab.

## After the first version

- Themes that can be chosen and shared.
- A machine view: processor, memory and disk used by each runner, as sparklines.
- A timeline of all runners' jobs across the day.
- Editing `fartlek.toml` and previewing the plan inside the TUI.
- A compact one-line mode for a corner of a tmux window.

## How it is tested

- **TUI-80** Every screen has snapshot tests of its rendered frame at 80×24 and 120×40,
  in each state it can show, driven by a simulated daemon.
- **TUI-81** Every key in this spec has a test that presses it and checks what changed.
- **TUI-82** The demos in the README are recorded by script against simulation mode, so
  they are regenerated, not re-performed, when the interface changes.
