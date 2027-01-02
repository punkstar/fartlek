// The terminal interface, in small: what it shows and what its keys do, with made-up runners. It is
// laid out as the program does it, in app/crates/fartlek-tui. There is no browser in here, so the
// build can draw the picture that stands in for it, and the tests can use it.

const look = {
  idle: ["●", "ft-idle"],
  busy: ["◆", "ft-busy"],
  blocked: ["▲", "ft-blocked"],
  stopped: ["○", "ft-quiet"],
  starting: ["", "ft-busy"],
  draining: ["", "ft-busy"],
};
const spinner = "⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏";
const minute = 60;
const hour = 60 * minute;

// name, target, account, state, for how long, and its jobs: a name, and between how many seconds they take
const pool = [
  ["api", "acme/api", "linux-api", "idle", 41 * minute, ["test / api", 9, 24]],
  ["docs", "example-org (org)", "ci", "idle", 2 * hour, ["links / docs", 8, 15]],
  ["ios-app-1", "acme/ios-app", "ci", "busy", 4 * minute + 46, ["build-and-test / ios", 270, 420]],
  ["ios-app-2", "acme/ios-app", "ci", "idle", 7 * minute, ["build-and-test / ios", 270, 420]],
  ["mac-app", "acme/mac-app", "desktop (gui)", "blocked", 6 * minute, ["ui-tests / mac", 60, 110]],
  ["scan", "acme/api", "linux-scan", "busy", 2 * hour + 700, ["deep-scan / nightly", 9000, 14000]],
  ["web-1", "acme/web", "linux-web-1", "busy", 28, ["e2e / chromium", 24, 48]],
  ["web-2", "acme/web", "linux-web-2", "idle", 3 * minute, ["lint / web", 7, 16]],
];

export function short(seconds) {
  const [s, m, h] = [Math.floor(seconds), Math.floor(seconds / 60), Math.floor(seconds / 3600)];
  if (m < 1) return `${s}s`;
  if (m < 5) return `${m}m ${s % 60}s`;
  if (h < 1) return `${m}m`;
  return h < 24 ? `${h}h` : `${Math.floor(h / 24)}d`;
}
const cut = (text, width) => (text.length <= width ? text : `${text.slice(0, width - 1)}…`);

// Letters in rows and columns, each with its look
class Screen {
  constructor(columns, rows) {
    Object.assign(this, { columns, rows });
    this.cells = Array.from({ length: rows }, () => Array.from({ length: columns }, () => [" ", ""]));
  }
  put(x, y, text, kind = "") {
    for (const letter of text) {
      if (this.cells[y]?.[x]) this.cells[y][x] = [letter, kind];
      x += 1;
    }
    return x;
  }
  // Parts are a text, or a text and its look.
  line(x, y, parts) {
    for (const part of parts) x = typeof part === "string" ? this.put(x, y, part) : this.put(x, y, ...part);
  }
  rule(y) {
    this.put(0, y, "─".repeat(this.columns), "ft-quiet");
  }
  current(y) {
    for (const cell of this.cells[y]) cell[1] += " ft-current";
  }
  html() {
    return this.cells.map((row) => {
      let line = "";
      let now = "";
      for (const [letter, kind] of row) {
        if (kind !== now) line += `${now && "</span>"}${kind && `<span class="${kind.trim()}">`}`;
        now = kind;
        line += letter.replace("&", "&amp;").replace("<", "&lt;");
      }
      return (line + (now && "</span>")).trimEnd();
    }).join("\n");
  }
}
const size = (parts) => parts.reduce((sum, part) => sum + (typeof part === "string" ? part : part[0]).length, 0);
const between = [" · ", "ft-quiet"];
const join = (parts) => parts.flatMap((part, i) => (i ? [between, ...part] : part));

export class Program {
  time = 0;
  // The time of day in UTC, for the log
  clock = 9 * hour + 41 * minute;
  #seed = 7;
  #acts = [];
  runs = true;
  tab = 0;
  page = "list";
  current = "mac-app";

  constructor() {
    this.runners = pool.map(([name, target, account, state, since, job]) => {
      const runner = { name, target, account, state, since: -since, kind: job, job: "", history: [], next: Infinity };
      let ago = state === "busy" ? since + 40 : since;
      for (let i = 0; i < 34; i++) {
        const took = this.#pick(job[1], job[2]);
        runner.history.push({ result: this.#pick(0, 1) < 0.07 ? "failed" : "succeeded", took, began: -ago - took });
        ago += took + this.#pick(20, 40 * minute);
      }
      if (state === "busy") runner.job = job[0];
      return runner;
    });
    const ends = { "ios-app-1": 17, "web-1": 8, scan: 5000 };
    for (const [name, at] of Object.entries(ends)) this.#of(name).next = at;
    const begins = { "web-2": 3, api: 6, docs: 13, "ios-app-2": 21 };
    for (const [name, at] of Object.entries(begins)) this.#of(name).next = at;
    // The user of the desktop signs in after a while, and its runner starts by itself.
    this.#of("mac-app").next = 11;
  }

  // The same "random" numbers on every visit
  #pick(from, to) {
    this.#seed = (this.#seed * 48271) % 2147483647;
    return from + (this.#seed / 2147483647) * (to - from);
  }
  #of(name) {
    return this.runners.find((runner) => runner.name === name);
  }
  get chosen() {
    return this.#of(this.current);
  }
  #become(runner, state, next = Infinity) {
    Object.assign(runner, { state, since: this.time, next: this.time + next });
  }
  #end(runner, result) {
    runner.history.unshift({ result, took: this.time - runner.since, began: runner.since });
    runner.job = "";
  }

  // What happens on the machine
  step(seconds) {
    if (!this.runs) return;
    this.time += seconds;
    for (const runner of this.runners) {
      if (this.time < runner.next) continue;
      if (runner.state === "idle") {
        // Now and then a runner crashes while it has no job, and starts again.
        if (this.#pick(0, 1) < 0.12) this.#become(runner, "starting", 2.5);
        else {
          this.#become(runner, "busy", this.#pick(runner.kind[1], runner.kind[2]));
          runner.job = runner.kind[0];
        }
      } else if (runner.state === "busy") {
        this.#end(runner, this.#pick(0, 1) < 0.07 ? "failed" : "succeeded");
        this.#become(runner, "idle", this.#pick(3, 20));
      } else if (runner.state === "draining") {
        this.#end(runner, "succeeded");
        this.#become(runner, "stopped");
      } else if (runner.state === "starting") this.#become(runner, "idle", this.#pick(3, 12));
      else if (runner.state === "blocked") this.#become(runner, "starting", 2);
    }
    this.#acts = this.#acts.filter((act) => {
      if (this.time >= act.at) act.then();
      return this.time < act.at;
    });
  }

  #rows() {
    const needs = (runner) => (runner.state === "blocked" ? 0 : 1);
    return [...this.runners].sort((a, b) => needs(a) - needs(b) || a.name.localeCompare(b.name, "en", { numeric: true }));
  }

  // What a key does. It says whether the key did anything.
  press(key) {
    if (!this.runs) {
      if (key !== "Enter") return false;
      Object.assign(this, { runs: true, page: "list" });
      return true;
    }
    if (key === "q") {
      this.runs = false;
      return true;
    }
    const runner = this.chosen;
    if (this.page === "stop") {
      if (key === "a" && runner.state === "busy") {
        const { next, since } = runner;
        Object.assign(runner, { state: "draining", next, since });
      } else if (key === "N") this.#stop(runner);
      else if (key !== "Escape") return false;
      this.page = this.back;
      return true;
    }
    if (key === "s") {
      if (runner.state === "stopped") this.#become(runner, "starting", 2);
      else if (runner.state === "busy") Object.assign(this, { back: this.page, page: "stop" });
      else this.#stop(runner);
      return true;
    }
    if (this.page === "runner") {
      if (key === "Escape") this.page = "list";
      else if (key === "Tab") this.tab = (this.tab + 1) % 3;
      else if ("123".includes(key)) this.tab = key - 1;
      else return false;
      return true;
    }
    const rows = this.#rows();
    const at = rows.indexOf(runner);
    const go = { j: at + 1, ArrowDown: at + 1, k: at - 1, ArrowUp: at - 1, g: 0, G: rows.length - 1 }[key];
    if (go !== undefined) this.current = rows[Math.min(rows.length - 1, Math.max(0, go))].name;
    else if (key === "Enter") Object.assign(this, { page: "runner", tab: 0 });
    else if (key === "l") Object.assign(this, { page: "runner", tab: 2 });
    else return false;
    return true;
  }
  #stop(runner) {
    if (this.#acts.some((act) => act.name === runner.name)) return;
    const then = () => {
      if (runner.job) this.#end(runner, "canceled");
      this.#become(runner, "stopped");
    };
    this.#acts.push({ name: runner.name, at: this.time + 1.2, then });
  }

  // What a click or a tap there does
  click(x, y) {
    if (!this.runs) return this.press("Enter");
    const spot = this.spots?.find((spot) => spot.y === y && x >= spot.x && x < spot.x + spot.width);
    if (spot) return this.press(spot.key);
    const runner = this.page === "list" && this.#rows()[y - 3];
    if (!runner) return false;
    // A second tap on the same runner opens it.
    if (this.current === runner.name) return this.press("Enter");
    this.current = runner.name;
    return true;
  }

  #state(runner) {
    const [symbol, kind] = look[runner.state];
    return [symbol || spinner[Math.floor(this.time * 10) % 10], kind];
  }

  draw(columns, rows) {
    const screen = new Screen(columns, rows);
    this.spots = [];
    if (!this.runs) {
      screen.line(1, 0, [["~", "ft-busy"], " $ fartlek"]);
      screen.line(1, 1, [["~", "ft-busy"], " $ ", [" ", "ft-current"]]);
      screen.put(1, 3, "Enter opens it again.", "ft-quiet");
      this.spots.push({ x: 0, y: 3, width: columns, key: "Enter" });
      return screen;
    }
    this.#header(screen);
    const wide = columns >= 100;
    const foot = rows - (wide ? 1 : 2);
    screen.rule(foot - 1);
    const act = this.#acts[0];
    if (act) {
      screen.rule(foot - 3);
      screen.line(1, foot - 2, [[spinner[Math.floor(this.time * 10) % 10], "ft-busy"], ` Stopping ${act.name}: Stop its service`]);
    }
    let status;
    let keys;
    if (this.page === "list") [status, keys] = this.#list(screen);
    else if (this.page === "stop") [status, keys] = this.#question(screen);
    else [status, keys] = this.#runner(screen, foot - 1);
    screen.line(1, foot, status);
    this.#keys(screen, rows - 1, wide ? size(status) + 3 : 0, keys);
    return screen;
  }

  #header(screen) {
    const all = [["daemon", "running"], ["storage", "1.9 TB free"], ["github", "octocat"]];
    const parts = (words) => join(all.map(([name, word]) => [`${name} `, ["●", "ft-idle"], words ? ` ${word}` : ""]));
    const health = parts(screen.columns >= 80);
    screen.line(1, 0, [["fartlek", "ft-strong"], between, ["studio.local", "ft-quiet"]]);
    screen.line(screen.columns - 1 - size(health), 0, health);
    screen.rule(1);
  }

  #keys(screen, y, taken, keys) {
    const all = [...keys];
    const width = () => all.reduce((sum, [name, does]) => sum + name.length + does.length + 4, -3);
    // The least important go first, and the last one stays.
    while (width() > screen.columns - 2 - taken) all.splice(-2, 1);
    let x = taken ? screen.columns - 1 - width() : 1;
    all.forEach(([name, does, key = name], i) => {
      if (i) x = screen.put(x, y, ...between);
      const end = screen.put(screen.put(x, y, name, "ft-strong"), y, ` ${does}`);
      this.spots.push({ x, y, width: end - x, key });
      x = end;
    });
  }

  #list(screen) {
    const rows = this.#rows();
    const shown = (runner) => runner.job || (runner.state === "blocked" ? "needs a desktop session" : "");
    const cells = rows.map((runner) => [runner.state, runner.name, runner.target, runner.account, shown(runner), short(this.time - runner.since)]);
    const heads = ["STATE", "NAME ↓", "TARGET", "ACCOUNT", "JOB", "FOR"];
    const widths = heads.map((head, i) => Math.max(head.length + 2, ...(i && i < 5 ? pool.map((_, r) => cells[r][i].length) : [])));
    [widths[0], widths[4], widths[5]] = [11, 23, 6];
    const room = screen.columns - 5;
    const total = () => widths.reduce((sum, width) => sum + (width && width + 2), -2);
    // What gives way first in a narrow window, and down to which width
    for (const [column, least] of [[2, 16], [3, 0], [2, 8], [4, 8]]) {
      const excess = total() - room;
      if (excess <= 0) break;
      widths[column] = least && Math.max(widths[column] - excess, Math.min(least, widths[column]));
    }
    widths[4] += Math.max(0, room - total());
    const put = (y, texts, kinds) => {
      let x = 4;
      texts.forEach((text, i) => {
        if (!widths[i]) return;
        screen.put(x, y, cut(text || "—", widths[i]), text ? kinds[i] : "ft-quiet");
        x += widths[i] + 2;
      });
    };
    put(2, heads, heads.map(() => "ft-strong"));
    rows.forEach((runner, i) => {
      const [symbol, kind] = this.#state(runner);
      screen.put(2, 3 + i, symbol, kind);
      put(3 + i, cells[i], [kind, "ft-strong"]);
      if (runner.name === this.current) screen.current(3 + i);
    });
    const busy = rows.filter((runner) => runner.job).length;
    const needs = rows.filter((runner) => runner.state === "blocked").length;
    const status = [[`${rows.length} runners`]];
    if (busy) status.push([`${busy} busy`]);
    if (needs) status.push([[`${needs} needs you`, "ft-blocked"]]);
    return [join(status), [["Enter", "open"], ["l", "logs"], ["s", "start/stop"], ["j", "down"], ["k", "up"], ["q", "quit"]]];
  }

  #question(screen) {
    const { name, job } = this.chosen;
    screen.put(2, 3, `Stop ${name}?`, "ft-strong");
    screen.put(2, 5, `${name} runs the job ${job}.`);
    [["a", "After this job", "It waits for the job to end, for 6 hours at most.", ""], ["N", "Now", "The job is cancelled.", " --now"]].forEach(([key, title, does, flag], i) => {
      const y = 7 + i * 4;
      screen.line(2, y, [[key, "ft-strong"], `  ${title}`]);
      screen.put(5, y + 1, does);
      screen.put(5, y + 2, `\`fartlek stop ${name}${flag}\``, "ft-strong");
      for (const line of [0, 1, 2]) this.spots.push({ x: 0, y: y + line, width: screen.columns, key });
    });
    return [[], [["a", "after this job"], ["N", "now"], ["Esc", "leave it", "Escape"], ["q", "quit"]]];
  }

  #runner(screen, end) {
    const runner = this.chosen;
    const [symbol, kind] = this.#state(runner);
    screen.line(1, 2, [[runner.name, "ft-strong"], [`  ${symbol} ${runner.state}`, kind]]);
    let x = screen.columns - 32;
    [" 1 Overview ", " 2 Jobs ", " 3 Logs "].forEach((tab, i) => {
      screen.put(x, 2, tab, i === this.tab ? "ft-strong ft-current" : "");
      this.spots.push({ x, y: 2, width: tab.length, key: String(i + 1) });
      x += tab.length + 1;
    });
    const status = [this.#overview, this.#jobs, this.#log][this.tab].call(this, screen, end, runner, [symbol, kind]);
    return [status, [["Esc", "back", "Escape"], ["s", "start/stop"], ["1", "overview"], ["2", "jobs"], ["3", "logs"], ["q", "quit"]]];
  }

  #overview(screen, end, runner, [symbol, kind]) {
    let y = 4;
    if (runner.state === "blocked") {
      screen.line(1, y++, [["▲", "ft-blocked"], ` ${runner.name} needs the desktop of its user.`]);
      screen.put(3, y++, "It starts by itself when that user signs in.");
      y++;
    }
    const linux = runner.account.startsWith("linux-");
    const labels = linux ? "self-hosted, linux, arm64" : "self-hosted, macOS, arm64";
    const org = runner.target.endsWith(" (org)");
    const facts = [
      ["State", [`${symbol} ${runner.state}`, kind], ` for ${short(this.time - runner.since)}`],
      runner.job && ["Job", runner.job],
      ["Target", runner.target],
      ["On GitHub", `https://github.com/${org ? runner.target.slice(0, -6) : runner.target}`],
      ["Account", runner.account],
      ["Labels", labels],
      ["Should be", runner.state === "stopped" ? "stopped" : "running"],
    ];
    for (const [name, ...rest] of facts.filter(Boolean)) {
      screen.put(1, y, name);
      screen.line(13, y++, rest);
    }
    return [];
  }

  #jobs(screen, end, runner) {
    const bars = runner.history.slice(0, Math.floor((screen.columns - 1) / 3)).reverse();
    const longest = Math.max(...bars.map(({ took }) => took));
    screen.put(1, 4, `${screen.columns < 80 ? "The" : "How long the"} last ${bars.length} jobs${screen.columns < 80 ? "" : " took"}, oldest first. The longest took ${short(longest)}.`, "ft-quiet");
    const high = 3;
    bars.forEach(({ took }, i) => {
      let left = Math.max(1, Math.round((took / longest) * high * 8));
      for (let y = 5 + high; y > 5 && left > 0; y--, left -= 8) screen.put(1 + i * 3, y, " ▁▂▃▄▅▆▇█"[Math.min(8, left)].repeat(2), "ft-busy");
    });
    const width = screen.columns;
    const row = (y, [symbol, result, kind], job, began, took) => {
      screen.put(1, y, symbol, kind);
      screen.put(3, y, result, kind);
      screen.put(15, y, cut(job, width - 38), began === "STARTED" ? "ft-strong" : "");
      screen.put(width - 20, y, began, began === "STARTED" ? "ft-strong" : "");
      screen.put(width - 8, y, took, began === "STARTED" ? "ft-strong" : "");
    };
    row(10, [" ", "RESULT", "ft-strong"], "JOB", "STARTED", "TOOK");
    const kinds = { succeeded: ["✓", "succeeded", "ft-idle"], failed: ["✗", "failed", "ft-failed"], canceled: ["○", "canceled", "ft-quiet"] };
    const list = runner.history.map(({ result, took, began }) => [kinds[result], runner.kind[0], `${short(this.time - began)} ago`, short(took)]);
    if (runner.job) list.unshift([["◆", "running", "ft-busy"], runner.job, `${short(this.time - runner.since)} ago`, short(this.time - runner.since)]);
    list.slice(0, end - 11).forEach((job, i) => row(11 + i, ...job));
    const failed = runner.history.filter(({ result }) => result === "failed").length;
    return [`${list.length} jobs`, ...(failed ? [between, `${failed} failed`] : [])];
  }

  #log(screen, end, runner) {
    const at = (time) => new Date(Date.UTC(2027, 0, 2) + (this.clock + time) * 1000).toISOString().slice(0, 19).replace("T", " ");
    const lines = [];
    for (const { result, took, began } of runner.history.slice(0, 20).reverse()) {
      lines.push(`${at(began)}Z: Running job: ${runner.kind[0]}`);
      lines.push(`${at(began + took)}Z: Job ${runner.kind[0]} completed with result: ${result[0].toUpperCase()}${result.slice(1)}`);
    }
    if (runner.job) lines.push(`${at(runner.since)}Z: Running job: ${runner.job}`);
    lines.slice(4 - end).forEach((line, i) => screen.put(1, 4 + i, cut(line, screen.columns - 2)));
    return ["following"];
  }
}

// What it does when nobody uses it: a key, and how many seconds to wait before it
export const tour = [
  [2.5, "j"], [0.4, "j"], [0.4, "j"], [1.1, "Enter"], [3, "2"], [4.5, "3"], [3.5, "Escape"],
  [5, "j"], [0.4, "j"], [2.5, "j"], [3, "Enter"], [2.5, "2"], [4, "Escape"], [4, "g"],
];
