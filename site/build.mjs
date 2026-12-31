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
  "repo.js": "site/repo.js",
  "OpenSans-Regular.ttf": "crates/app/assets/fonts/OpenSans-Regular.ttf",
  "OpenSans-Semibold.ttf": "crates/app/assets/fonts/OpenSans-Semibold.ttf",
  "OpenSans-LICENSE.txt": "crates/app/assets/fonts/OpenSans-LICENSE.txt",
  "sea.svg": "site/sea.svg",
  "whale.png": "logo/icons/256x256.png",
  "robots.txt": "site/robots.txt",
  "sitemap.xml": "site/sitemap.xml",
  "_headers": "site/_headers",
};
for (const name of ["graph-sea", "graph-dark", "graph-light", "graph-classic", "diff-sea", "diff-dark", "diff-light"]) {
  files[name + ".png"] = "docs/screenshots/" + name + ".png";
}
mkdirSync(out, { recursive: true });
if (lstatSync(out).isSymbolicLink()) throw Error("Unexpected asset directory link");
for (const entry of readdirSync(out, { withFileTypes: true })) {
  if (!entry.isFile() || !Object.hasOwn(files, entry.name)) throw Error("Unexpected public asset: " + entry.name);
}
// Live Server reads the original images and fonts from the repo. Cloudflare serves a flat directory.
for (const [name, source] of Object.entries(files)) {
  if (name !== "index.html" && name !== "main.css") { copyFileSync(join(root, source), join(out, name)); continue; }
  let text = readFileSync(join(root, source), "utf8");
  for (const [asset, from] of Object.entries(files)) text = text.replaceAll("../" + from, "./" + asset);
  if (text.includes('"../') || text.includes("(../")) throw Error("A path in " + source + " is not in the asset list");
  writeFileSync(join(out, name), text);
}
