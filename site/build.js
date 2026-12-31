// Makes dist/, which is what Cloudflare serves: the pages, and the brand they are drawn with.
import { cpSync, mkdirSync, rmSync } from "node:fs";
import { fileURLToPath } from "node:url";

const here = (path) => fileURLToPath(new URL(path, import.meta.url));

// Emptied and not deleted, because `wrangler dev` is watching the directory itself.
mkdirSync(here("dist"), { recursive: true });
for (const old of ["brand", "index.html", "404.html"]) {
  rmSync(here(`dist/${old}`), { recursive: true, force: true });
}
cpSync(here("pages"), here("dist"), { recursive: true });
for (const part of ["tokens.css", "components.css", "fonts", "logo"]) {
  cpSync(here(`../brand/${part}`), here(`dist/brand/${part}`), { recursive: true });
}
