// Makes the pictures that stand in for the scene where there is no WebGL or no JavaScript, one for
// each chapter, into pages/scene/. Run it after a change to scene/, with Playwright installed:
//   npm run build && node pictures.js
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { mkdirSync, readFileSync } from "node:fs";
import { extname } from "node:path";
import { fileURLToPath } from "node:url";

const { chromium } = createRequire(import.meta.url)("playwright");
const here = (path) => fileURLToPath(new URL(path, import.meta.url));
const kinds = { ".css": "text/css", ".js": "text/javascript", ".svg": "image/svg+xml", ".html": "text/html" };
const moments = { track: 0.3, machines: 0.36, walls: 0.5, rooms: 0.5, token: 0.62, setup: 0.9, hills: 0.75, end: 0.4 };

const server = createServer(({ url }, answer) => {
  const file = here(`dist${url === "/" ? "/index.html" : url}`);
  let body;
  try {
    body = readFileSync(file);
  } catch {
    return answer.writeHead(404).end();
  }
  answer.writeHead(200, { "content-type": kinds[extname(file)] ?? "application/octet-stream" }).end(body);
}).listen(0, "127.0.0.1");
await new Promise((ready) => server.once("listening", ready));

const browser = await chromium.launch({ args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader"] });
const page = await browser.newPage({ viewport: { width: 800, height: 1500 }, deviceScaleFactor: 1.5 });
await page.goto(`http://127.0.0.1:${server.address().port}/`);
await page.evaluate(async () => {
  document.querySelector(".stage").style.height = "600px";
  document.querySelector(".bar").hidden = true;
  document.querySelector(".bar").style.display = "none";
  await document.fonts.ready;
});
await page.waitForTimeout(500);
mkdirSync(here("pages/scene"), { recursive: true });
for (const [name, moment] of Object.entries(moments)) {
  await page.evaluate(([name, moment]) => {
    const box = document.querySelector(`[data-scene="${name}"]`).getBoundingClientRect();
    scrollTo(0, scrollY + box.top + box.height * moment * 0.97 - 600);
  }, [name, moment]);
  await page.waitForTimeout(150);
  await page.evaluate(() => document.documentElement.scene.at(7));
  await page.locator(".stage").screenshot({ path: here(`pages/scene/${name}.jpg`), type: "jpeg", quality: 80 });
}
await browser.close();
server.close();
