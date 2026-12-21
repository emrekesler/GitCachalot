// Only the public files listed here may go into the Worker's asset directory.
import { copyFileSync, mkdirSync, readdirSync, lstatSync, readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { join } from "node:path";

const root = fileURLToPath(new URL("../", import.meta.url));
const out = join(root, "target/site-preview");
const files = {
  "index.html": "site/index.html",
  "main.css": "site/main.css",
  "main.js": "site/main.js",
  "sea.svg": "site/sea.svg",
  "whale.png": "logo/icons/256x256.png",
  "_headers": "site/_headers",
};
for (const name of ["graph-dark", "graph-light", "graph-classic", "diff-dark", "diff-light"]) {
  files[name + ".png"] = "docs/screenshots/" + name + ".png";
}
mkdirSync(out, { recursive: true });
if (lstatSync(out).isSymbolicLink()) throw Error("Unexpected asset directory link");
for (const entry of readdirSync(out, { withFileTypes: true })) {
  if (!entry.isFile() || !Object.hasOwn(files, entry.name)) throw Error("Unexpected public asset: " + entry.name);
}
// Live Server reads the original images from the repo. Cloudflare serves a flat directory.
let html = readFileSync(join(root, files["index.html"]), "utf8");
for (const [name, source] of Object.entries(files)) {
  if (name === "index.html") continue;
  copyFileSync(join(root, source), join(out, name));
  if (name.endsWith(".png")) html = html.replaceAll("../" + source, "./" + name);
}
writeFileSync(join(out, "index.html"), html);
