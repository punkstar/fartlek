# TUI

**Status:** accepted · **Capability:** `tui` · **API:** none

Running `fartlek` with no arguments opens the terminal interface: a live view of every
runner on the machine, with everything the CLI can do one or two keys away. It is the
part of Fartlek people will show each other, so it gets the care of a product, not of an
admin screen.

## Principles

- **TUI-1** It is live. Everything on screen changes as the machine changes, without a
  refresh key and without polling the daemon.
  GitHub cannot tell Fartlek anything, so it is asked: who is signed in is asked when a
  daemon answers, every 10 minutes after that, and every 30 seconds while nobody is. What
  the daemon said is dropped when the daemon goes away, because nobody knows whether it
  still holds.
- **TUI-2** It starts instantly. The first frame is drawn before the daemon has answered,
  and fills in when it does.
- **TUI-3** Everything can be done from the keyboard, and the keys for the current screen
  are always shown at the bottom. `?` shows all of them.
  The keys shown are the ones that work. In a narrow window the least important go first
  and `? help` stays. Below 100 columns the bottom has two lines, one for the counts and
  one for the keys.
- **TUI-4** The mouse works too: click to select, scroll to scroll, click a tab to open
  it.
- **TUI-5** It never traps anyone. `q` or Ctrl-C leaves from any screen, `Esc` goes back
  one step, and leaving never cancels work the daemon is doing.
  While text is typed `q` is a letter, and Ctrl-C leaves from there too. Leaving ends
  with exit code 0, also when a signal ended it.
- **TUI-6** It can do nothing the CLI cannot. Every action in the TUI is an API call the
  CLI also makes, and where it helps the TUI shows the equivalent command.
- **TUI-7** It respects the terminal: the terminal's own colours by default, light and
  dark backgrounds, `NO_COLOR`, any width from 60 columns up, and resizing at any moment.
  Below 60 columns or 15 rows it says the window is too small, and recovers when it
  grows.
  It opens only when standard input and standard output are both a terminal and `TERM`
  is not `dumb`; otherwise `fartlek` prints help. `--color always` wins over `NO_COLOR`,
  as in the CLI (CLI-3). A key that is pressed in the same moment as the window changes
  its size is acted on like any other.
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
  runner, an expired sign-in, a missing volume, a storage root that is nearly full
  (STO-34) and a daemon of another version than the program (DMN-61) are amber. Nothing
  else is. What nobody can do anything about is not amber: a GitHub that does not answer
  is shown as unknown.
- **TUI-12** Motion is used only for work in progress. Nothing idle moves.

## Screens in the first version

### Dashboard

The home screen. A header with the machine's health, a table of runners, and a footer of
keys.

```
 fartlek 1.0.0 · mini.local                daemon ● · storage ● 412 GB free · github ● octocat
 ────────────────────────────────────────────────────────────────────────────────────────────────
   STATE      NAME        TARGET              ACCOUNT   JOB                          FOR
 ▲ blocked    mac-app     acme/mac-app        desktop   needs a desktop session      6m
 ◆ busy       ios-app-1   acme/ios-app        ci        build-and-test / ios         3m 12s
 ● idle       ios-app-2   acme/ios-app        ci        —                            41m
 ○ stopped    shared      example-org (org)   ci        —                            1d
 ● idle       web         acme/web            ci        —                            2h
 ────────────────────────────────────────────────────────────────────────────────────────────────
 5 runners · 1 busy · 1 needs you            enter open · a add · s start/stop · l logs · ? help
```

- **TUI-20** The header shows the daemon, the storage root and the GitHub sign-in, each
  with its state. When one needs a person, the header says what to do in a few words.
  What to do has a line of its own below the first, for each thing that needs a person.
  The storage root's free space is shown as in the picture. It is at most a minute old,
  and amber below STO-34's threshold. When the first line does not fit, words go before
  symbols: first the words of what is well, then the words of storage and GitHub. The
  three symbols, and the daemon's word when it is not well, are there at every width from
  60 columns. Which words are there depends on the window's width alone; the machine's
  name gets what is left and is cut short. A simulated daemon's machine is called a
  pretend machine.
- **TUI-26** The header shows the version of the program, beside its name, as in
  `fartlek 1.0.0`. It is the version that `fartlek --version` prints. A daemon of another
  version is said as in TUI-11. In a narrow window the version takes room from the
  machine's name, of which 8 columns stay, and from nothing else: it goes before any word
  about the daemon, storage or GitHub does, and before the words that say the machine is a
  pretend one are cut. `?` shows the version at every width.
- **TUI-21** Runners that need a person are at the top, also when that parts a pool: what
  needs somebody is what the dashboard is for. Below them runners are in the order of
  their names, counted as people count, `web-2` before `web-10`, which keeps a pool
  together. `o` goes round name, state, target and time, and an arrow in the headings
  shows which it is. `/` filters: every word typed has to be somewhere in the row, in
  capital or small letters. The time does not count, or rows would come and go by
  themselves. An organisation is marked `(org)`, as in `fartlek ls`. In a narrow window
  the account's column goes first.
- **TUI-22** A row's "FOR" column counts up live.
- **TUI-23** Several rows can be selected with `space`, and actions then apply to all of
  them. `space` also goes on to the next runner. `Esc` drops the filter, and then the
  selection. Nothing is done to a selected runner that the filter hides.
- **TUI-24** With no runners, the dashboard is not an empty table. It says what Fartlek
  is in a sentence and offers `a` to add the first runner. For a machine that has not been
  set up it names `fartlek setup`.
- **TUI-25** With no daemon, the dashboard says so and shows the command that installs or
  starts it, and connects by itself once the daemon is there. It looks again every second,
  and the words for each case are the CLI's (CLI-13, CLI-14).

### Runner

Opened with `enter`. Three tabs: Overview, Jobs, Logs.

- **TUI-30** Overview shows everything `fartlek status <name>` shows, and for a blocked
  or failed runner, the reason and the one thing to do next.
  For a runner that needs a person, why and what to do stand at the top; for the others
  the way out stands below the rest. The target's page on GitHub is a line of its own.
  Extra environment variables are listed by name only, as in `status`. A runner of whose
  output a part was missed has `status`'s line about it, and is `busy` with no job named
  (RUN-99); a question about such a runner speaks of what it is doing, not of a job by
  name.
- **TUI-31** Jobs lists the runner's history, newest first, with result and duration,
  and a small chart of durations over time.
  The chart has a bar for each job that ended, the newest at the right, as many as fit.
  A job whose end was never announced is in the list and not in the chart. The chart
  needs two jobs and a page of 12 lines; below that the list has all the room. A result
  has a symbol as well as a word (TUI-10). The jobs are asked for when the tab is opened
  and again when the runner's state changes, not on a timer.
- **TUI-32** Logs follows the runner's log. `f` toggles following, `/` searches, `n` and
  `N` step through matches, `w` toggles wrapping, `g` and `G` jump to the ends. Scrolling
  up pauses following and a marker shows that newer lines are waiting.
  Only `f` and `G` begin to follow again; scrolling down to the end does not. The marker
  is at the bottom, as `paused · ↓ 12 newer lines`, so that it covers no line of the log.
  Long lines are cut short until `w` is pressed. A search is text, not a pattern, and
  capital and small letters are the same. While it is typed the window goes to the
  nearest match. `n` and `N` go from line to line, and round at the ends. A match stops
  following. `Esc` while typing goes back to where the search began; `Esc` later ends
  the search, and only then goes back to the dashboard. The log is read from when the
  tab is first opened until the runner is left, so a look at another tab keeps the
  place. After the daemon was away it begins again at the end. Colours that a job prints
  are spelled out, not shown (RUN-76).
- **TUI-33** The log view keeps up with a runner printing thousands of lines a second
  without falling behind or using unbounded memory.
  It keeps the last 50,000 lines, or 16 MB if that is less, and searches in those. At
  the oldest of them the bottom says that `fartlek logs <name>` has older ones.

### Adding a runner

Opened with `a`. A short guided flow.

- **TUI-40** Step one picks a target: a list of the person's repositories and
  organisations, filtered as they type, most recently pushed first. A target not in the
  list can be typed in full. Organisations stand before the repositories, as in
  `fartlek setup`, because GitHub does not say when one was last pushed to. A repository
  that the person cannot manage is not in the list. An organisation that is somebody
  else's is refused when it is chosen.
- **TUI-41** Step two sets name, account, desktop, labels and count, each with a sensible
  default already filled in. `enter` on the last field adds the runner. With several accounts the
  one that this target's runners have is filled in, or else one without runners, or else
  the first. `fartlek add` asks there (ACC-4); here the person sees it before anything
  happens. More than 4 runners are added one after the other from the client (RUN-92),
  so the form says to keep Fartlek open until the last has begun.
- **TUI-44** The desktop is what `fartlek add --gui` gives (GUI-1). It is `no` until the
  person says `yes`. Once they have, the form says that the runner works only while its
  account's user is signed in, and that this cannot be changed later. It gives the warning
  of GUI-6, and with a managed account it says why that cannot have one (GUI-3), before
  anything is added. What GUI-8 asks of the Mac is among the doctor's findings, which the
  dashboard counts once the runner is there (TUI-60). If the window is too small for all
  that the form has to say, it says that there is more.
- **TUI-45** The first line of step two is what the jobs run on: this Mac, or a new Linux machine for each
  job, which is what `fartlek add --linux` gives (LNX-1). For a Linux runner the form has no account and no
  desktop, and asks for cores, memory, disk and time limit instead (LNX-3). Each shows what the runner gets if
  nothing is typed. If this Mac cannot have Linux runners for the target, because no GitHub App is connected
  for its owner, the form says so and names the command, as soon as Linux is chosen. Linux runners need no
  account, so on a machine without one that can have them Linux is chosen already. Choosing the Mac there says what is
  missing.
- **TUI-42** Progress is shown as the same live checklist the CLI shows, and the flow
  returns to the dashboard with the new runner selected. It returns as soon as all is
  well, and stays after a failure until that is dismissed. Selected means the current row.
  A filter on the dashboard is dropped, so that the row is not hidden.
- **TUI-43** Anything that would stop the add (no sign-in, no permission on the target,
  storage unavailable, and no account for a runner that needs one) is said before the person fills in the form, not
  after. It is looked at all the time: the page goes on by itself once it is put right, and
  what was typed is still there.

### Actions

- **TUI-50** `s` starts or stops, `r` restarts, `d` removes, `L` edits labels. Stopping
  and removing a busy runner offer "after this job" and "now". So does restarting
  (RUN-54). "Now" is a capital `N`, because a small `n` answers no. `s` on several runners
  stops the ones that run, and starts them all only if none does; a runner that has
  failed counts as not running. Removing "after this job" stops the runner after its job
  and then removes it. The second half needs Fartlek to stay open, because only a client
  can ask GitHub (RUN-95), and the question says so. For several runners whose labels
  differ the line begins empty, and what is typed takes the place of what each has.
- **TUI-51** Removing asks for confirmation and names what will be removed, including the
  registration on GitHub. The runner is looked at once more after the yes, as `fartlek rm`
  does: if a job has begun since, a removal without "now" is refused.
- **TUI-52** An action's result appears where the action was taken. A failure stays on
  screen until dismissed and says what to do next. The dashboard shows the results for all
  runners, and a runner's view those for its own. What worked is said for 5 seconds. `Esc`
  dismisses a failure before it goes back. An action goes on when its view closes. If the
  daemon goes away, an operation that has begun is picked up again when the daemon is
  back. The same key twice does nothing the second time, and says so. Labels that were
  recorded but that GitHub did not get are a failure here, where `fartlek label` warns,
  because a warning would go away by itself.

### Doctor

- **TUI-60** `D` opens the same checks `fartlek doctor` runs, shown as a list with each
  finding's state and fix. The dashboard's count of what needs a person includes the
  machine's findings and says that `D` shows them, so that a dashboard that looks well
  never hides one.
- **TUI-61** `a` in the doctor does what `fartlek doctor accept` does (ACC-48). It opens a list
  of the warnings that can be accepted and of those that are. `enter` accepts the current one,
  or takes that back, and the doctor then looks again. What was accepted stands at the end of
  the doctor's page, without amber (ACC-49). `a` is there only while the list has something in it.

### Help and the palette

- **TUI-70** `?` shows every key for the current screen and the global ones.
- **TUI-71** `:` or Ctrl-P opens a command palette: type a few letters of any action or
  runner name and run it. Its actions are the ones that have keys, and two that have
  none because they are rarely needed: `repair` and `fallback token` (TUI-72).
- **TUI-72** `fallback token` does what `fartlek fallback token` does (GH-50 to GH-56), for the
  repositories of the runners that it is run on. If the runners belong to an organisation it
  does what `--org` does, and first asks for which of the organisation's repositories. It is
  for one owner at a time, and for repositories or for an organisation, and says so if the
  selected runners are for more.
- **TUI-73** It looks at GitHub first, and then shows one page: what to do on GitHub's page, which
  repositories have the secret already, so that saving replaces it there, and the command that
  does the same. While nothing is typed, `Enter` opens GitHub's page in the browser. If no
  browser can be opened here, the address is shown from edge to edge, so that it can be
  copied. Once a token is pasted, `Enter` tries it and saves it. What is pasted is shown as
  `…`, and is forgotten as soon as it was used.
- **TUI-74** What becomes of it is shown on the same page, as of any other action (TUI-52). After a
  failure the page waits for another token, and trying again takes the failure's place. When the
  token is saved, the page stays until `Esc` and says how a workflow uses it (GH-56).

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
  The snapshots are driven by the daemon's own API messages, made by the test so that
  times are fixed. Other tests run the real program in a real terminal against a
  simulated daemon. No test waits for text that depends on the machine's name.
- **TUI-81** Every key in this spec has a test that presses it and checks what changed. No
  test that drives a terminal waits longer than a minute for anything: it fails, and says
  what it was waiting for.
- **TUI-82** The demos in the README are recorded by script against simulation mode, so
  they are regenerated, not re-performed, when the interface changes.
