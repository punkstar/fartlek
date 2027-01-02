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
const names = ["track", "xcode", "rooms", "machines", "walls", "token", "setup", "hills", "end"];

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
await page.evaluate(() => document.fonts.ready);
await page.evaluate(() => {
  document.querySelector(".bar").style.display = "none";
  for (const box of document.querySelectorAll(".scene")) box.style.height = "600px";
});
mkdirSync(here("pages/scene"), { recursive: true });
for (const name of names) {
  const box = page.locator(`[data-scene="${name}"] .scene`);
  await box.scrollIntoViewIfNeeded();
  await page.waitForTimeout(200);
  await page.evaluate((name) => document.documentElement.scene.at(name), name);
  await box.screenshot({ path: here(`pages/scene/${name}.jpg`), type: "jpeg", quality: 80 });
}
await browser.close();
server.close();
