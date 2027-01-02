// Makes dist/, which is what Cloudflare serves: the pages, the scene in one file, and the brand they
// are drawn with.
import { cpSync, mkdirSync, readdirSync, rmSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { buildSync } from "esbuild";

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
buildSync({
  entryPoints: [here("scene/main.js")],
  outfile: here("dist/scene.js"),
  bundle: true,
  minify: true,
  format: "esm",
  target: "es2022",
  legalComments: "eof",
  logLevel: "warning",
});
