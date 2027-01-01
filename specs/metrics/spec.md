# Metrics

**Status:** draft for review · **Capability:** `metrics` · **API:** `fartlek.metrics.v1`

Fartlek can say how its runners are doing in the form that Prometheus reads, so that they
appear in Grafana beside everything else, and somebody can be told when a runner fails or jobs
get slower. The daemon serves one page, and Prometheus or Grafana's agent, Alloy, fetches it
(D-023).

## Turning it on

- **MET-1** The daemon serves no metrics until somebody turns them on. `fartlek metrics on`
  does, `fartlek metrics off` stops it, and `fartlek metrics status` says whether they are
  served, at which address, and if not, why. The setting is kept in the store and holds after
  a restart. None of the three restarts the daemon or touches a runner.
- **MET-2** Without `--listen` the address is `127.0.0.1:10062`, which only programs on the
  same machine can reach. `--listen` takes an IP address and a port. A name is refused,
  because what it stands for can change. Port 0 and ports below 1024 are refused too.
- **MET-3** For an address that other machines can reach, `on` says that the page has no
  password and is not encrypted, and that whoever reaches it can read it. It asks first
  (CLI-20).
- **MET-4** `on` succeeds only once the daemon is listening. If it cannot, because the port is
  taken or the address is not this machine's, the setting stays as it was and the error says
  which it is.
- **MET-5** A daemon that starts and cannot listen at the address it has in the store works as
  usual without metrics. It says so in its log once, and tries again every 30 seconds: a
  network address can come later than the daemon. Meanwhile `doctor` has a finding, which
  names the address and the reason.
- **MET-6** `fartlek.toml` has `[metrics]` with one key, `listen`: an address, or `"off"`.
  `plan` and `apply` treat it as CFG-22 says, after storage and before accounts. `apply` asks
  as MET-3 does. `export` writes it only when metrics are on.

  ```toml
  [metrics]
  listen = "127.0.0.1:10062"
  ```

## The page

- **MET-10** `GET /metrics` answers with every metric below in Prometheus's text format,
  version 0.0.4, and says so in `Content-Type`. Every version of Prometheus reads that one.
  Other paths get 404 and other methods 405. There is no other page.
- **MET-11** The page is written from what the daemon already holds in memory. Fetching it
  starts no program, asks the operating system and GitHub nothing, and waits for no operation.
- **MET-12** Nothing that comes in on this port can change anything or slow the daemon. A
  request's body is not read. A request line and headers together may have 8 KB, a connection
  has 10 seconds to send them and to take the answer, and there are at most 16 connections.
  One more is closed at once.
- **MET-13** At an address that only this machine can reach, a request whose `Host` is not
  such an address or `localhost` gets 403. Otherwise a website could have a person's browser
  read the page for it.
- **MET-14** The page holds no repository or organisation, no job's name, no label or variable
  of a runner, no user's name, no path, and nothing a job printed. Runners' names are on it:
  everybody on the machine can list them anyway (STO-2).

## The metrics

- **MET-20** These are the metrics. Names and labels are part of the interface: they are
  added, never renamed or removed.

| Metric | Kind | Labels | What it says |
|---|---|---|---|
| `fartlek_build_info` | gauge | `version`, `platform`, `simulated` | Always 1 |
| `fartlek_daemon_start_time_seconds` | gauge | | When the daemon started |
| `fartlek_runner_info` | gauge | `runner`, `pool`, `account`, `kind` | Always 1. `kind` is `plain`, `gui` or `linux`. `pool` is empty for a runner in none |
| `fartlek_runner_state` | gauge | `runner`, `state` | 1 for the state the runner is in, 0 for each of the others |
| `fartlek_runner_state_since_seconds` | gauge | `runner` | When it came into that state |
| `fartlek_jobs_started_total` | counter | `runner` | Jobs that started |
| `fartlek_jobs_finished_total` | counter | `runner`, `result` | Jobs that ended, by their result (RUN-80) |
| `fartlek_job_duration_seconds` | histogram | `runner` | How long the jobs took that ended with a known result |
| `fartlek_storage_available` | gauge | | 1 when the storage root is there, otherwise 0 |
| `fartlek_storage_free_bytes` | gauge | | Free space on its volume. Left out while that is not known |

- **MET-21** States and results have the words that `ls --json` and `jobs --json` use. A result
  is on the page from the start, with 0, for every runner: a counter that appears only with
  the first failure hides that failure from Prometheus.
- **MET-22** The counters and the histogram begin at 0 when the daemon starts, and count what
  the daemon learns from then on. A job that ended while no daemon ran is counted when the
  daemon reads about it. Nothing is counted twice. Prometheus expects counters to begin again
  and allows for it; the history in the store is not used, because it gets shorter (RUN-83).
- **MET-23** The histogram's steps are 10 and 30 seconds, 1, 2, 5, 10, 20 and 30 minutes, and
  1, 2 and 6 hours.
- **MET-24** A runner that was removed is no longer on the page. One that is added later with
  the same name begins at 0.
- **MET-25** All times are in seconds since 1970 and all durations in seconds.

## Grafana

- **MET-30** `fartlek metrics dashboard` prints a dashboard as JSON that Grafana imports as it
  is. It asks which Prometheus to use, and needs no plugin. It shows how many runners are in
  each state, each runner's state over time, jobs by result, how long jobs take, and free
  space. It needs no daemon.
- **MET-31** The README shows the lines for Prometheus's configuration and for Alloy's, among
  them the ones that send to Grafana Cloud, and three alerts: a runner that has failed or is
  blocked, storage that is not there, and a daemon that does not answer.

## Simulation

- **MET-40** A simulated daemon does all of this in the same way. It takes an address only on
  its own machine, and may be given port 0. `status` says which port it got.

## Out of scope

- Sending metrics anywhere: Prometheus's remote write, OTLP, StatsD (D-023).
- A password or TLS for the page. Who needs one puts a proxy or Alloy in front.
- The machine's processor, memory and disks. Prometheus's `node_exporter` and Alloy have those.
- How much processor time and memory a job used.
- Jobs by repository or by name. `fartlek jobs` has them, on the machine.
- Logs and traces.

## To be checked

- Whether macOS's firewall asks before another machine can reach the page, and what somebody
  without a screen does then. On the Mac mini, in C-8.
- That Grafana's current version imports the dashboard. By hand, with a simulated daemon.
