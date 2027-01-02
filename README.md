# Fartlek

![Stop renting Macs. GitHub Actions on a Mac you own, for macOS and Linux jobs.](brand/logo/social.png)

**Turn a Mac into a set of GitHub Actions runners with three commands, and watch them work
from your terminal.**

```sh
sudo fartlek daemon install
fartlek account create ci
fartlek add <owner>/<repository> --account ci
```

Fartlek downloads GitHub's own runner, checks it, registers it and keeps it running. You
get a live dashboard, a command line that scripts can use too, and one file that can
describe the whole machine.

Fartlek is Swedish for "speed play": easy, then fast, then easy again, the way CI runners work.

```
 fartlek · a pretend machine     daemon ● running · storage ● 412 GB free · github ● pretend-person
────────────────────────────────────────────────────────────────────────────────────────────────────
    STATE        NAME ↓     TARGET              ACCOUNT        JOB                           FOR
  ✗ failed       api        acme/api            ci             lost its registration         3h
  ▲ blocked      mac-app    acme/mac-app        desktop (gui)  needs a desktop session       6m
  ● idle         demo-1     pretend-person/app  ci             —                             5s
  ● idle         demo-2     pretend-person/app  ci             —                             5s
  ◆ busy         ios-app-1  acme/ios-app        ci             build-and-test / ios          12m
  ● idle         ios-app-2  acme/ios-app        ci             —                             41m
  ○ stopped      shared     example-org (org)   ci             —                             1d
  ● idle         web        acme/web            ci             —                             2h
```

## Why Fartlek

- **As many runners as you want.** `--count 4` adds four at once. They can work for
  different repositories and organisations, side by side on one Mac.
- **Jobs don't run as you.** They run as a user of their own, which Fartlek creates: hidden,
  unable to sign in, and with no administrator's rights.
- **They come back by themselves.** Runners start with the Mac, before anybody signs in,
  and start again when they crash.
- **UI tests work.** iOS simulator tests run in any runner. Tests that click through a Mac
  app get a real desktop with `--gui`, even when their user is not the one on screen.
- **Builds can live on an external disk.** Runners wait when it is unplugged, and carry on
  when it is back.
- **It tells you what is wrong.** `fartlek doctor` checks the whole machine, and says what
  to do about each thing it finds.
- **Your GitHub token stays with you.** The daemon never stores it. Your Mac's keychain can.
- **It cleans up after itself.** Removing a runner takes it off the Mac and off GitHub, and
  uninstalling takes the rest.

Curious, but not ready to install a daemon? [Try all of it in
simulation](#try-it-in-simulation), on a pretend machine that changes nothing on yours.

## Install

You need a Mac with Apple silicon and [Homebrew](https://brew.sh).

```sh
brew install punkstar/tap/fartlek
```

The program is signed, and notarised by Apple. Linux is next. Until then, Fartlek runs
there in simulation only.

## Run your first job

You need an administrator's password for the first command, and a GitHub token. If you are
signed in to `gh`, Fartlek uses that one. Otherwise set `FARTLEK_GITHUB_TOKEN`, or keep a
token in your keychain with `fartlek auth login --with-token < file`.

```sh
sudo fartlek daemon install
fartlek account create ci
fartlek add <owner>/<repository> --account ci --name first
```

A job that says `runs-on: [self-hosted, macOS]` now runs on this Mac. Watch it with
`fartlek logs first --follow`, or run `fartlek` and see everything at once.

- **For an organisation**, give its name alone: `fartlek add <organisation>`.
- **For files on an external disk**, [set that up](#keep-runners-files-on-an-external-disk)
  before you create the account.
- **To use a user that you already have**, run `fartlek account adopt ci --user <user>`
  instead of `account create`. It must not be an administrator.

With FileVault on, a Mac that restarts waits for somebody to unlock it before macOS starts.
`sudo fdesetup authrestart` restarts it without that, once.

Only add repositories whose contributors you trust. A job can do whatever its user can.

## The terminal interface

Run `fartlek` with no arguments. Everything on screen changes as the machine does, and
everything can be done from the keyboard. The most useful keys are always shown at the
bottom, and `?` lists all of them.

| Key | What it does |
|---|---|
| `Enter` | Open a runner: its overview, jobs and logs |
| `a` | Add a runner |
| `s` | Stop a runner, or start it if it is stopped |
| `r` | Restart |
| `d` | Remove, here and from GitHub. It asks first |
| `L` | Edit labels |
| `l` | Show the log |
| `Space` | Select several runners, to act on all of them |
| `/` | Filter |
| `D` | Show what is wrong with the machine, and what to do about it |
| `:` | Find any action or runner by a few letters, and run it |
| `q` | Quit. Work the daemon is doing goes on |

## The command line

`fartlek help` lists every command, and `fartlek <command> --help` explains one. These
are the ones you will use most:

| Command | What it does |
|---|---|
| `fartlek setup` | Set a machine up, step by step |
| `fartlek add <target>` | Add runners for a repository (`owner/name`) or an organisation |
| `fartlek ls`, `fartlek status [name]` | List runners, or show one in detail |
| `fartlek start`, `stop`, `restart <name>` | Stopping waits for the current job, unless you say `--now` |
| `fartlek logs <name> --follow` | Follow a runner's log |
| `fartlek jobs` | Show the jobs that runners have run |
| `fartlek repair <name>` | Register a runner again when GitHub has lost it |
| `fartlek set <name>` | Change what the machines of a Linux runner get |
| `fartlek rm <name>` | Remove a runner from the machine and from GitHub |
| `fartlek doctor` | Check everything, and say how to fix what is wrong |
| `fartlek doctor accept` | Say that a warning about an account is fine, so that it needs nobody any more |

Commands that remove or replace something ask first. `--dry-run` shows what a command
would change, and `--json` prints results for a script. Homebrew installs completion for
bash, zsh and fish, which knows the names of your runners.

## Describe a machine in a file

Set up a Mac once, and get the same runners again with one command. `fartlek.toml` says
which ones a machine should have:

```toml
version = 1

[accounts.ci]
kind = "managed"

[[runners]]
name = "app"
repo = "pretend-person/app"
account = "ci"
labels = ["xcode"]
count = 2
```

`fartlek plan` shows what would change, `fartlek apply` changes it, and `fartlek export`
prints the file for the machine as it is. Runners and accounts that are missing from the
file are left alone unless you say `--prune`.

To try this one, start a pretend machine in a new directory with `--empty` added to
`daemon run`. The usual one already has an account called `ci`, of another kind.

## Run UI tests of Mac apps

UI tests in the iOS simulator run in any runner. A test that clicks through a Mac app
needs a desktop, and only a user who is signed in has one. Its account has to be a user
that you already have, because one that Fartlek creates cannot sign in. Sign in as that
user, switch back to your own, and add a runner with `--gui`:

```sh
fartlek account adopt desktop --user <user>
fartlek add <owner>/<repository> --account desktop --name ui --gui
```

What it needs from you:

- **Take a user that is nobody's own login.** Jobs reach everything that is open in that
  user's session, the unlocked login keychain included. Keep nothing there that a job may
  not see.
- **Keep that user signed in.** You can switch to another user or to the login window when
  you need the screen. When nobody is signed in as that user, the runner is `blocked`, and it
  starts by itself after the next sign-in. Switch away, but do not lock the user's screen:
  Apple does not support UI tests on a locked one.
- **Tell macOS once not to ask for a password before UI tests**, because nobody is there
  to type it:

  ```sh
  sudo automationmodetool enable-automationmode-without-authentication
  ```

  This holds for the whole Mac. Any program there can then start UI automation without an
  administrator agreeing. `automationmodetool disable-automationmode-without-authentication`,
  also with `sudo`, undoes it.
- **Sign in again after every restart.** macOS can do that by itself only if automatic
  login is on, which FileVault rules out.

Signing out ends the job that is running, and it is lost. Runners with a desktop under
one account share one mouse, so give each an account of its own if their tests must run
side by side. `fartlek doctor` says what is missing.

## Run Linux jobs on a Mac

`fartlek add --linux` makes a runner whose jobs run in Linux. Each job gets a small virtual
machine of its own, made by macOS. When the job ends, the machine and its disk are deleted,
and the next job starts from a clean one. Docker works in it, also for `container:` and
`services:`. It is Ubuntu for Arm, like the Mac. For Intel, see [x64 jobs](#run-x64-jobs).

### Connect GitHub

Each machine has to register with GitHub, so Fartlek needs something that can do that while
you are away. It uses a GitHub App that only you have. One command makes it:

```sh
fartlek linux connect
```

Your browser opens on GitHub. Press "Create GitHub App", and then choose the repositories that
get Linux runners. Fartlek fetches the App's key itself and asks for your password once, to
install it. If you skip this step, `fartlek add --linux` offers it.

One App serves all the repositories of your account that you choose, and you can change them
[on GitHub](https://github.com/settings/installations) later. An organisation needs an App of its
own: run `fartlek linux connect <organisation>` too.

The key stays on the Mac, where only a small service of Fartlek's can read it. Somebody who becomes
root on the Mac can read it too. What they could do with it depends on whom the App is for:

- **Your own account:** GitHub has no permission for runners alone there. The App gets
  "Administration", which can change the settings of the chosen repositories, give people access to
  them, and delete them. So choose only the repositories that need Linux runners.
- **An organisation:** the App can only manage runners, so an organisation is the safer place.

`sudo fartlek linux disconnect` deletes the key. To use an App that you already have, run
`sudo fartlek linux connect --app <client id> < <key file>`.

### Add a runner

```sh
fartlek add <owner>/<repository> --linux --name scan
```

The repository has to be private. In the workflow, use the labels:

```yaml
runs-on: [self-hosted, linux, arm64]
```

A machine gets half of the Mac's processor cores, a quarter of its memory, 60 GB of disk, and
24 hours for a job. `--cpus`, `--memory`, `--disk` and `--time-limit` choose something else,
and `fartlek set scan --memory 6GB` changes it later, from the next machine on. Add as
many Linux runners as you like: those that run a job get at most half of the Mac's memory
together, and the jobs of the others wait on GitHub until there is room.

### Run x64 jobs

Some jobs need an Intel processor. `--arch x64` makes a runner for them:

```sh
fartlek add <owner>/<repository> --linux --arch x64 --name intel
```

In the workflow, use its label:

```yaml
runs-on: [self-hosted, linux, x64]
```

Everything in such a job is for Intel: GitHub's runner, what `apt-get` installs, and the images that
Docker gets. macOS translates it, so a job takes longer than on Arm. In a first test, Node took twice as
long and Perl six times. Starting many small programs is by far the slowest part, so a large
`configure` script or a shell script with thousands of commands can take a hundred times as long. Use
`arm64` for every job that can.

It needs macOS 27 or later, or Rosetta, which `softwareupdate --install-rosetta` installs. The first
runner for x64 waits until Fartlek has downloaded its image. A runner is for `arm64` or `x64`, and
that never changes. A job that only says `[self-hosted, linux]` can land on either.

### Limits of a job

Two of GitHub's own limits matter for a long job. It ends after 6 hours unless the workflow sets
`timeout-minutes`, and its `GITHUB_TOKEN` works for 24 hours at most.

### What a job can and cannot do

A job can be root in its machine. It has no directory of the Mac, except that a job for x64 can read
the one that holds Apple's translator. It can connect to public internet addresses only: not to the
Mac, and not to your local network.

Some things are not promised:

- A job can send what it was given, its source code and secrets included, to any public
  address.
- If your router forwards ports and answers on its public address from inside, a job can reach
  what is behind them.
- A flaw in Apple's virtualization could let a job out of its machine. It would then be a
  hidden user of the Mac that can read nobody's files. It could still use the network as any
  program on the Mac can, and interfere with later jobs of the same runner.
- Attacks through the processor, which the machines share with the Mac, are not ruled out.

## Keep runners' files on an external disk

What runners download, build and cache can go on an external disk with the filesystem
APFS. Do this before you add runners. Where the files go can be changed only while there are
no runners and no accounts that Fartlek created.

1. **Give the runners a volume of their own on that disk.** It formats nothing, and shares
   the free space with the volume that is there. The first command shows the name of the
   APFS container, such as `disk7`, which the second one needs:

   ```sh
   diskutil info /Volumes/<name> | grep "APFS Container"
   sudo diskutil apfs addVolume <container> APFS Runners
   sudo diskutil enableOwnership /Volumes/Runners
   sudo mkdir /Volumes/Runners/fartlek
   ```

   Without ownership, macOS lets every user read everybody's files on that volume.
   Do not encrypt the volume, or a person may have to unlock it after each restart.

2. **Allow Fartlek to use it.** macOS keeps background programs away from external disks,
   even those that run as root. Open System Settings, and there Privacy & Security, then Full
   Disk Access. Press +, then Command-Shift-G, paste this path and add it:

   ```
   /Library/Application Support/Fartlek/fartlek
   ```

   Make sure that its switch is on, and run `sudo fartlek daemon restart`. This covers every
   runner and its jobs, so a shell needs no such permission. It also lets jobs read what
   else macOS protects, as far as their user may read it.

3. **Have macOS mount external disks before anybody signs in.** Otherwise the runners wait
   for that after each restart. This holds for every external disk of the Mac:

   ```sh
   sudo defaults write /Library/Preferences/SystemConfiguration/autodiskmount AutomountDisksWithoutUserLogin -bool true
   ```

4. **Choose the directory, and look whether all is well:**

   ```sh
   fartlek storage init /Volumes/Runners/fartlek
   fartlek storage status
   ```

When the disk is unplugged, its runners stop and show `blocked`, and the jobs they were
running are lost. They start by themselves once it is back.

## Watch runners in Grafana

Fartlek can serve metrics on a page that [Prometheus](https://prometheus.io) reads: what each
runner is doing, how its jobs end and how long they take, and how much space is left. It is off
until you turn it on:

```sh
fartlek metrics on
```

The page is then at `http://127.0.0.1:10062/metrics`, where only programs on this machine can
read it. Where it goes from there depends on your Grafana.

**With Grafana Cloud,** let Grafana's own agent, [Alloy](https://grafana.com/docs/alloy/latest/),
read the page on this Mac and send it on:

```sh
brew install grafana/grafana/alloy
```

Add this to `$(brew --prefix)/etc/alloy/config.alloy`. The address and the user's number are in
the Grafana Cloud portal, under Details on the card of your stack's Prometheus:

```alloy
prometheus.scrape "fartlek" {
  targets    = [{"__address__" = "127.0.0.1:10062", "instance" = constants.hostname}]
  job_name   = "fartlek"
  forward_to = [prometheus.remote_write.grafana_cloud.receiver]
}

prometheus.remote_write "grafana_cloud" {
  endpoint {
    url = "https://prometheus-prod-00-example.grafana.net/api/prom/push"

    basic_auth {
      username = "123456"
      password = sys.env("GRAFANA_CLOUD_TOKEN")
    }
  }
}
```

Write `GRAFANA_CLOUD_TOKEN=` and an access policy token that may write metrics into
`$(brew --prefix)/etc/alloy/config.env`, and start Alloy:

```sh
brew services restart grafana/grafana/alloy
```

**With a Prometheus of your own,** add this to its `prometheus.yml`:

```yaml
scrape_configs:
  - job_name: fartlek
    static_configs:
      - targets: ["127.0.0.1:10062"]
```

If it runs on another machine, name an address of this one, here and in the configuration:
`fartlek metrics on --listen 192.168.1.20:10062`. The page has no password and is not
encrypted, so whoever reaches that address can read the names of your runners and what they do.

**The dashboard.** Save it to a file, and in Grafana choose Dashboards, then New, then Import:

```sh
fartlek metrics dashboard > fartlek.json
```

**Alerts.** These are rules for Prometheus, for when a runner needs somebody, when the directory
for runners' files is not there, and when the daemon does not answer. Save them to a file and
name it under `rule_files` in `prometheus.yml`. Grafana Cloud can import the same file:

```yaml
groups:
  - name: fartlek
    rules:
      - alert: FartlekRunnerNeedsSomebody
        expr: fartlek_runner_state{state=~"failed|blocked"} == 1
        for: 5m
        annotations:
          summary: "The runner {{ $labels.runner }} is {{ $labels.state }}. `fartlek doctor` says why."
      - alert: FartlekStorageMissing
        expr: fartlek_storage_available == 0
        for: 5m
        annotations:
          summary: "The directory for runners' files is not there. `fartlek storage status` says why."
      - alert: FartlekDoesNotAnswer
        expr: up{job="fartlek"} == 0 or absent(up{job="fartlek"})
        for: 5m
        annotations:
          summary: "Fartlek's daemon does not answer. `fartlek doctor` on that machine says why."
```

In `fartlek.toml`, the same setting is `listen = "127.0.0.1:10062"` under `[metrics]`, or
`listen = "off"`. `fartlek metrics off` stops serving the page.

## Try it in simulation

See the dashboard, add and remove runners, and break nothing. Simulation is a pretend
machine and a pretend GitHub, with the real daemon, commands and terminal interface on top.
It needs no root and no GitHub account, and leaves the rest of your machine alone.

On Linux, [build Fartlek from source](#build-it-from-source) first. Start a pretend
machine, and leave it running:

```sh
mkdir -p ~/fartlek-demo
fartlek daemon run --simulate --dir ~/fartlek-demo
```

In a second terminal, add two runners and open the terminal interface:

```sh
export FARTLEK_SOCKET=~/fartlek-demo/daemon.sock
fartlek add pretend-person/app --account ci --name demo --count 2
fartlek
```

`add` warns that the account `ci` is shared with other runners. That is expected here.

The six runners that were there already are for looking at, and some are broken on
purpose. Starting, repairing or removing them can fail, because they have no files and
the pretend GitHub does not know their repositories. Use the ones you added to try
things out.

To finish, stop the daemon with Ctrl-C, delete `~/fartlek-demo` and close the second
terminal. Runners you added go on running until that directory is gone.

## Upgrade and uninstall

To upgrade, replace the program and then the daemon. Runners go on working meanwhile:

```sh
brew upgrade punkstar/tap/fartlek
sudo fartlek daemon install
```

Releases are alphas for now: a new one may change commands, their output and
`fartlek.toml`, and its [notes](https://github.com/punkstar/fartlek/releases) say so. What
you have set up goes on working after an upgrade. Going back to an older version is not
supported.

To take everything away again, in this order:

```sh
fartlek rm --all
fartlek account rm ci
sudo fartlek daemon uninstall
brew uninstall fartlek
```

Removing an account deletes a user that Fartlek created, with its home. A user that you
already had stays as it is.

## How it works

- **A daemon runs as root and does the work.** The command line and the terminal
  interface run as you, and talk to it over a local socket.
- **Your GitHub token stays with you.** The daemon never stores one. It is handed a
  short-lived registration token when you add a runner. Linux runners use a GitHub App instead,
  whose key only a small service of its own can read.
- **The operating system keeps runners running**, so they go on working while the daemon
  restarts.
- **Each runner is GitHub's own**, the unmodified
  [`actions/runner`](https://github.com/actions/runner).

[The architecture](specs/architecture.md) has the details, and
[the decisions](specs/decisions.md) have the reasons.

## Build it from source

You need a Mac or a Linux machine and Rust 1.100.1. On Linux only simulation works.

```sh
git clone https://github.com/punkstar/fartlek.git
cd fartlek/app
cargo build
```

The program is then `./target/debug/fartlek`. Use that in place of `fartlek` in the
commands above. If you keep a GitHub token in your keychain, macOS asks for your permission
again after each build.

## Working on Fartlek

What Fartlek must do is written in [`specs/`](specs/README.md) before it is built, and
[the plan](specs/plan.md) says what comes next. [CLAUDE.md](CLAUDE.md) has the rules for
making a change. The program is in `app/`, and `cargo xtask check` there runs the checks that
a change has to pass.

## License

MIT. See [LICENSE](LICENSE).

The action in [`actions/runner-fallback/`](actions/runner-fallback/README.md), which runs a
job on GitHub's machines when no runner of yours is free, is the work of Jimmy Chen, Mike
Hardy and others. It is MIT too, with a [licence of its own](actions/runner-fallback/LICENSE).
