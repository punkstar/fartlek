// Each test names the rules in specs/site/spec.md that it proves. They read what the build
// made, so run `npm run build` first. `npm run check` does both.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { createServer } from "node:net";
import { after, before, test } from "node:test";
import { fileURLToPath } from "node:url";
import { Program, tour } from "../terminal/program.js";
import { length, passed, progress, settle } from "../scene/play.js";
import { HtmlValidate, FileSystemConfigLoader } from "html-validate";

const path = (relative) => fileURLToPath(new URL(relative, import.meta.url));
const read = (relative) => readFileSync(path(relative), "utf8");
const plain = (html) =>
  html.replace(/<[^>]+>/g, "").replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&amp;/g, "&");

const front = read("../dist/index.html");
const lost = read("../dist/404.html");
const css = read("../dist/site.css") + read("../dist/story.css");
// The comments in it are allowed, and JSON has none.
const config = JSON.parse(read("../wrangler.jsonc").replace(/^\s*\/\/.*$/gm, ""));
const commands = [...front.matchAll(/<div class="ft-command">\s*<code>(.*?)<\/code>\s*(<button.*?<\/button>)/gs)];

test("site_1 the first screen says what it is and how to install it, with a button that copies", () => {
  const first = front.slice(front.indexOf("<main"), front.indexOf("</section>"));
  assert.match(first, /<h1/);
  assert.match(first, /turns a Mac you own into your GitHub Actions CI/);
  assert.match(first, /<code>brew install punkstar\/tap\/fartlek<\/code>\s*<button type="button" hidden>Copy</);
});

test("site_2 the front page shows the terminal, goes to a first job and links to the README", () => {
  assert.match(front, /<pre id="living" class="ft-terminal"/);
  const start = front.indexOf('<ol class="steps">');
  const steps = front.slice(start, front.indexOf("</ol>", start));
  assert.deepEqual(
    [...steps.matchAll(/<code>(.*?)<\/code>\s*<button/g)].map((step) => plain(step[1]).split(" ").slice(0, 3).join(" ")),
    ["brew install punkstar/tap/fartlek", "sudo fartlek daemon", "fartlek account create", "fartlek add <owner>/<repository>", "runs-on: [self-hosted, macOS]"],
  );
  assert.match(front, /href="https:\/\/github\.com\/punkstar\/fartlek#readme"/);
  assert.match(front.slice(front.indexOf("<footer")), /Made by <a [^>]*href="https:\/\/nickjones\.tech\/"/);
});

test("site_3 it says what it needs and that releases are alphas", () => {
  assert.match(front, /Macs with Apple silicon/);
  assert.match(front, /alphas for now/);
});

test("site_4 every command is in the README, word for word", () => {
  const readme = read("../../README.md");
  assert.ok(commands.length > 4);
  for (const [, command] of commands) assert.ok(readme.includes(plain(command)), plain(command));
});

test("site_5 there is one address, and the pages name it, also in a preview", () => {
  assert.deepEqual(config.routes, [{ pattern: "fartlek.nickjones.app", custom_domain: true }]);
  assert.equal(config.workers_dev, false);
  assert.equal(config.preview_urls, true);
  assert.deepEqual(config.previews, {});
  assert.match(front, /<link rel="canonical" href="https:\/\/fartlek\.nickjones\.app\/">/);
});

test("site_6 no code runs for a visit", () => {
  assert.equal(config.main, undefined);
});

test("site_7 nothing in the repository publishes the site", () => {
  const scripts = Object.values(JSON.parse(read("../package.json")).scripts);
  const workflows = readdirSync(path("../../.github/workflows")).map((name) => read(`../../.github/workflows/${name}`));
  for (const text of [...scripts, ...workflows]) {
    assert.doesNotMatch(text, /wrangler (deploy(?! --dry-run)|publish|versions)/);
  }
});

test("site_9 it loads nothing from elsewhere but the script that counts visits", () => {
  const counting = "https://t.nickjones.app/p.js";
  assert.equal(front.split(counting).length, 2);
  for (const page of [front, lost]) {
    const loaded = [...page.matchAll(/<(?:script|img|link rel="(?:stylesheet|icon|apple-touch-icon)")[^>]*?(?:src|href)="([^"]+)"/g)];
    assert.ok(loaded.length > 3);
    for (const [, address] of loaded) {
      if (address === counting) continue;
      assert.match(address, /^\/[^/]/);
      assert.ok(existsSync(path(`../dist${address}`)), address);
    }
  }
  for (const [, address] of (css + read("../dist/brand/tokens.css")).matchAll(/url\("?([^")]+)/g)) {
    assert.ok(existsSync(path(`../dist/brand/${address}`)), address);
  }
});

test("site_10 what needs JavaScript is not there without it", () => {
  for (const [, , button] of commands) assert.match(button, /^<button type="button" hidden>/);
  assert.equal([...front.matchAll(/<button/g)].length, commands.length);
  // The pictures give way to the scenes only when the script says that it can draw them.
  for (const [rule] of css.replace(/\/\*.*?\*\//gs, "").matchAll(/[^{}]*\.poster \{[^}]*\}/g)) {
    if (/clip-path/.test(rule)) assert.match(rule, /\.alive/);
  }
});

test("site_11 the pages are valid, and a screen reader finds its way", async () => {
  const validator = new HtmlValidate(new FileSystemConfigLoader());
  for (const page of ["index.html", "404.html"]) {
    const report = await validator.validateFile(path(`../dist/${page}`));
    assert.deepEqual(report.results.flatMap((result) => result.messages.map((message) => message.message)), []);
  }
});

// What the brand calls a theme, as the values of its tokens.
function theme(name) {
  const tokens = read("../dist/brand/tokens.css");
  const start = tokens.indexOf(`[data-theme="${name}"] {`);
  assert.notEqual(start, -1, name);
  const block = tokens.slice(start, tokens.indexOf("}", start));
  return Object.fromEntries([...block.matchAll(/--([\w-]+): (#[0-9a-f]{6});/g)].map((token) => token.slice(1)));
}

function contrast(one, other) {
  const [light, dark] = [one, other]
    .map((colour) => {
      const [r, g, b] = [1, 3, 5]
        .map((at) => parseInt(colour.slice(at, at + 2), 16) / 255)
        .map((part) => (part <= 0.04045 ? part / 12.92 : ((part + 0.055) / 1.055) ** 2.4));
      return 0.2126 * r + 0.7152 * g + 0.0722 * b;
    })
    .sort((a, b) => b - a);
  return (light + 0.05) / (dark + 0.05);
}

test("site_11 text can be read in light, in dark, on pink and in the terminal", () => {
  for (const name of ["light", "dark", "pink", "window"]) {
    const colours = theme(name);
    const states = Object.keys(colours).filter((colour) => colour.startsWith("state-"));
    for (const text of ["ink", "quiet", ...states]) {
      for (const ground of ["ground", "raised"]) {
        const found = contrast(colours[text], colours[ground]);
        assert.ok(found >= 4.5, `${text} on ${ground} in ${name} is ${found.toFixed(2)}`);
      }
    }
    assert.ok(contrast(colours["on-action"], colours.action) >= 4.5, name);
  }
});

test("site_11 a phone does not make some of the text larger and leave the rest", () => {
  assert.match(css, /^html \{[^}]*-webkit-text-size-adjust: 100%;[^}]*\btext-size-adjust: 100%;/m);
  for (const page of [front, lost]) assert.match(page, /<link rel="stylesheet" href="\/site\.css">/);
});

test("site_12 the site has no colours or fonts of its own", () => {
  const ours = css.replace(/\/\*.*?\*\//gs, "");
  assert.doesNotMatch(ours, /#[0-9a-f]{3,8}\b|\b(rgb|hsl|oklch|lab)a?\(|@font-face|gradient/i);
  for (const [, family] of ours.matchAll(/font-family: ([^;]+)/g)) assert.match(family, /^var\(/);
  assert.doesNotMatch(front + lost, /style="/);
});

const chapters = [...front.matchAll(/<section class="chapter(?: right)?" data-scene="(\w+)" data-theme="\w+"[^>]*>(.*?)<\/section>/gs)];

test("site_13 each thing that a glance should explain has its chapter", () => {
  const names = chapters.map(([, name]) => name);
  assert.deepEqual(names, ["track", "xcode", "machines", "walls", "rooms", "token", "setup", "end", "hills"]);
  const shots = read("../scene/main.js").match(/const shots = \{(.*?)\n\};/s)[1];
  for (const name of names) assert.match(shots, new RegExp(`^  ${name}: `, "m"));
});

test("site_18 Mac jobs and Linux jobs are both on the first screen, and Mac jobs come first", () => {
  const first = front.slice(front.indexOf("<main"), front.indexOf("</section>"));
  assert.match(first, /macOS jobs and Linux jobs/);
  assert.match(first, /<dt>macOS<\/dt><dd>[^<]*Xcode[^<]*simulator[^<]*UI tests.*<dt>Linux<\/dt><dd>[^<]*Docker/s);
  const section = (name) => chapters.find(([, scene]) => scene === name)[2];
  assert.match(section("xcode"), /<code>runs-on: \[self-hosted, macOS\]<\/code>/);
  assert.match(section("machines"), /<code>runs-on: \[self-hosted, linux, arm64\]<\/code>/);
  assert.ok(front.indexOf('data-scene="xcode"') < front.indexOf('data-scene="machines"'));
});

test("site_14 each chapter has a picture that says in words what it shows, and its scene is hidden", () => {
  for (const [, name, inside] of chapters) {
    const [, label] = inside.match(new RegExp(`<img class="poster" src="/scene/${name}\\.jpg" alt="([^"]+)"`));
    assert.ok(label.length > 40, `${name}: ${label}`);
  }
  assert.match(read("../scene/main.js"), /box\.setAttribute\("aria-hidden", "true"\)/);
});

test("site_14 what is set down in a scene stops at the floor, and stands", () => {
  for (let x = -0.1; x <= 1.1; x += 0.01) {
    const { height, give } = settle(x);
    assert.ok(height >= 0 && height <= 1, `${height} at ${x}`);
    assert.ok(give >= 0 && give < 0.2, `${give} at ${x}`);
  }
  assert.equal(settle(1).height, 0);
  assert.ok(settle(1).give < 1e-9);
});

test("site_15 what is not promised is said beside the isolation, with the way to the rest", () => {
  const isolation = front.slice(front.indexOf('id="isolation"'), front.indexOf('id="token"'));
  assert.match(isolation, /Not promised:/);
  const [, heading] = isolation.match(/href="https:\/\/github\.com\/punkstar\/fartlek#([\w-]+)">All the limits/);
  const headings = [...read("../../README.md").matchAll(/^#+ (.+)$/gm)].map(([, text]) => text.toLowerCase().replace(/[^\w -]/g, "").replaceAll(" ", "-"));
  for (const [, anchor] of front.matchAll(/github\.com\/punkstar\/fartlek#([\w-]+)"/g)) {
    assert.ok(anchor === "readme" || headings.includes(anchor), anchor);
  }
  assert.ok(headings.includes(heading));
});

test("site_16 a scene plays once, for less than five seconds, and the page scrolls as any page", () => {
  assert.ok(length < 5);
  assert.equal(progress(0), 0);
  assert.ok(Math.abs(progress(length) - 1) < 1e-9);
  // After that it stands still.
  assert.equal(progress(60), progress(length));
  assert.equal(passed(60), passed(length));
  for (let at = 0.1; at <= length; at += 0.1) assert.ok(progress(at) > progress(at - 0.1));
  const scripts = readdirSync(path("../scene")).map((name) => read(`../scene/${name}`)).join("") + ["../pages/copy.js", "../pages/contents.js", "../terminal/main.js"].map(read).join("");
  assert.match(scripts, /prefers-reduced-motion: reduce/);
  assert.match(scripts, /IntersectionObserver/);
  assert.doesNotMatch(scripts, /scrollY|scrollTo|scrollBy|"(scroll|wheel|touch\w+)"|preventDefault/);
  const rules = css.replace(/\/\*.*?\*\//gs, "");
  // Only the list of contents stays where it is.
  assert.equal(rules.match(/sticky/g).length, 1);
  assert.match(rules, /^\.contents \{ position: sticky; top: 0;/m);
  assert.doesNotMatch(rules, /fixed|scroll-snap|scroll-behavior|overscroll|animation|transition/);
});

test("site_19 the list of contents has the parts in the order of the page, and each link goes to one", () => {
  const list = front.slice(front.indexOf('<nav class="contents"'), front.indexOf("</nav>", front.indexOf('<nav class="contents"')));
  const links = [...list.matchAll(/<a href="#([\w-]+)">(.*?)<\/a>/g)];
  assert.deepEqual(links.map((link) => link[2]), ["Mac jobs", "Linux jobs", "Terminal", "Isolation", "Setup", "Self-healing", "Monitoring"]);
  const places = links.map(([, id]) => front.indexOf(`<h2 id="${id}"`));
  assert.ok(places.every((place, i) => place > (places[i - 1] ?? front.indexOf(list))), String(places));
  const script = read("../pages/contents.js");
  assert.match(script, /aria-current/);
  // All it scrolls is the list itself, to the side.
  assert.doesNotMatch(script, /scrollIntoView|scrollTop|\.focus\(/);
});

const text = (program, columns = 100, rows = 18) => program.draw(columns, rows).cells.map((row) => row.map(([letter]) => letter).join("").trimEnd()).join("\n");
const until = (program, done) => {
  for (let i = 0; i < 20000 && !done(); i++) program.step(0.1);
  assert.ok(done());
};

test("site_20 the terminal lives: runners take jobs and finish them, and times count", () => {
  const program = new Program();
  const web = program.runners.find(({ name }) => name === "web-2");
  const jobs = web.history.length;
  assert.match(text(program), /8 runners · 3 busy · 1 needs you/);
  until(program, () => web.state === "busy");
  const before = text(program);
  program.step(1);
  assert.notEqual(text(program), before);
  until(program, () => web.history.length > jobs);
  until(program, () => !/needs you/.test(text(program)));
  // For an hour every width has a whole header, and the text stays in its window.
  for (let i = 0; i < 3600; i++) program.step(1);
  for (const columns of [60, 79, 99, 100, 140]) {
    for (const key of ["g", "Enter", "2", "3", "Escape"]) {
      program.press(key);
      const lines = text(program, columns, 20).split("\n");
      assert.equal(lines.length, 20);
      assert.ok(lines[0].startsWith(" fartlek · studio.local"));
      assert.match(lines[19], /q quit$/);
      assert.ok(!/undefined|NaN|-\d+[smhd]/.test(lines.join("\n")), lines.join("\n"));
    }
  }
});

test("site_20 somebody can use the terminal, with its keys or by touch, and q stops it", () => {
  const program = new Program();
  program.press("j");
  assert.equal(program.current, "api");
  text(program);
  // The third line under the headings is docs; a second tap opens it.
  program.click(10, 5);
  assert.equal(program.current, "docs");
  program.click(10, 5);
  assert.match(text(program), /docs {2}● idle[\s\S]*Should be/);
  // Each key at the bottom can be tapped.
  const { spots } = program;
  const jobs = spots.find(({ key, y }) => key === "2" && y === 17);
  program.click(jobs.x, jobs.y);
  assert.match(text(program), /RESULT {6}JOB/);
  program.press("Escape");
  program.press("s");
  program.step(1.5);
  assert.equal(program.runners.find(({ name }) => name === "docs").state, "stopped");
  // A busy one asks first, and waits for its job.
  program.current = "web-1";
  program.press("s");
  assert.match(text(program), /Stop web-1\?[\s\S]*fartlek stop web-1 --now/);
  program.press("a");
  until(program, () => program.runners.find(({ name }) => name === "web-1").state === "stopped");
  program.press("q");
  const still = text(program);
  program.step(60);
  assert.equal(text(program), still);
  program.press("Enter");
  assert.match(text(program), /STATE/);
  assert.equal(program.press("z"), false);
});

test("site_20 by itself it uses only keys that do something, ends where it began, and can be left", () => {
  const program = new Program();
  for (const [wait, key] of tour) {
    program.step(wait);
    assert.ok(program.press(key), key);
  }
  assert.equal(program.page, "list");
  const script = read("../terminal/main.js");
  assert.match(script, /if \(!seen \|\| calm\.matches \|\| document\.hidden\) return;/);
  assert.doesNotMatch(script, /preventDefault|\.focus\(/);
  // Without JavaScript the picture is there, and nothing says that it can be used.
  assert.match(front, /<pre id="living"[^>]*>[\s\S]*?mac-app[\s\S]*?<\/pre>/);
  assert.match(front, /<p id="living-note" class="note" hidden>/);
});

test("site_17 the words are there before the scenes, and no scene covers them", () => {
  // A module runs after the page was read.
  assert.match(front, /<script src="\/scene\.js" type="module"><\/script>/);
  // On a wide screen the scene fills the section, and the words come after it and are positioned,
  // so they are in front. On a phone the scene takes its own room above them.
  assert.match(css, /^\.words \{ position: relative;/m);
  assert.match(read("../scene/main.js"), /element\.prepend\(box\)/);
  const [narrow, wide] = css.split("@media (min-width: 70rem)");
  assert.match(narrow, /^\.scene \{ position: relative; overflow: hidden; pointer-events: none; \}/m);
  assert.match(wide, /\.scene \{ position: absolute; inset: 0;/);
});

// The rest is asked of Cloudflare's own server, running here.
let server;
let origin;

before(async () => {
  const port = await new Promise((resolve) => {
    const free = createServer().listen(0, "127.0.0.1", () => {
      const { port } = free.address();
      free.close(() => resolve(port));
    });
  });
  origin = `http://127.0.0.1:${port}`;
  const wrangler = path("../node_modules/wrangler/bin/wrangler.js");
  const options = ["dev", "--ip", "127.0.0.1", "--port", String(port), "--show-interactive-dev-session=false"];
  server = spawn(process.execPath, [wrangler, ...options], {
    cwd: path(".."),
    detached: true,
    env: { ...process.env, WRANGLER_SEND_METRICS: "false" },
  });
  let printed = "";
  await new Promise((resolve, reject) => {
    const listen = (data) => {
      printed += data;
      if (printed.includes("Ready on")) resolve();
    };
    server.stdout.on("data", listen);
    server.stderr.on("data", listen);
    server.on("exit", () => reject(new Error(`wrangler dev ended by itself:\n${printed}`)));
  });
});

// It starts programs of its own, so the whole group ends.
after(() => server && process.kill(-server.pid));

test("site_8 an address that does not exist gets a 404 and a way back", async () => {
  const answer = await fetch(`${origin}/no/such/page`);
  assert.equal(answer.status, 404);
  const text = await answer.text();
  assert.match(text, /There is no page at this address/);
  assert.match(text, /href="\/"/);
});

test("site_9 the browser is told to refuse everything else, and gets no cookie", async () => {
  for (const address of ["/", "/site.css", "/no/such/page"]) {
    const answer = await fetch(origin + address);
    const policy = answer.headers.get("content-security-policy");
    assert.match(policy, /^default-src 'none';/, address);
    assert.match(policy, /; script-src 'self' https:\/\/t\.nickjones\.app;/, address);
    assert.match(policy, /; connect-src https:\/\/t\.nickjones\.app;/, address);
    assert.doesNotMatch(policy.replaceAll("https://t.nickjones.app", ""), /https?:|\*|unsafe/, address);
    assert.equal(answer.headers.get("set-cookie"), null);
  }
});
