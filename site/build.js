// Makes dist/, which is what Cloudflare serves: the pages, the scene and the terminal in a file
// each, and the brand they are drawn with.
import { cpSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { buildSync } from "esbuild";
import { Program } from "./terminal/program.js";

const here = (path) => fileURLToPath(new URL(path, import.meta.url));

// Emptied and not deleted, because `wrangler dev` is watching the directory itself.
mkdirSync(here("dist"), { recursive: true });
for (const old of readdirSync(here("dist"))) {
  rmSync(here(`dist/${old}`), { recursive: true, force: true });
}
cpSync(here("pages"), here("dist"), { recursive: true });
for (const part of ["tokens.css", "components.css", "fonts", "logo"]) {
  cpSync(here(`../brand/${part}`), here(`dist/brand/${part}`), { recursive: true });
}
// The picture of the terminal, for browsers without JavaScript and until it is there
const front = here("dist/index.html");
const page = readFileSync(front, "utf8").replace(/(<pre id="living"[^>]*>)/, (pre) => pre + new Program().draw(100, 18).html());
writeFileSync(front, page);
buildSync({
  entryPoints: { scene: here("scene/main.js"), terminal: here("terminal/main.js") },
  outdir: here("dist"),
  bundle: true,
  minify: true,
  format: "esm",
  target: "es2022",
  legalComments: "eof",
  logLevel: "warning",
});
