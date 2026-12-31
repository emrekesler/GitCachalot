// Run with node site/preview.mjs so screenshots and the logo are included.
import "./build.mjs";
import { createServer } from "node:http";
import { readFileSync, readdirSync } from "node:fs";
import { extname } from "node:path";

const root = new URL("../target/site-preview/", import.meta.url);
const types = { ".html": "text/html; charset=utf-8", ".css": "text/css", ".js": "text/javascript", ".png": "image/png", ".svg": "image/svg+xml", ".xml": "application/xml", ".txt": "text/plain; charset=utf-8", ".ttf": "font/ttf" };
const assets = new Map();
for (const name of readdirSync(root)) {
  const type = types[extname(name)];
  if (type) assets.set("/" + name, { type, body: readFileSync(new URL(name, root)) });
}
createServer((req, res) => {
  const path = req.url.split("?")[0];
  const asset = assets.get(path === "/" ? "/index.html" : path);
  if (!asset) return res.writeHead(404).end();
  res.writeHead(200, { "Content-Type": asset.type, "Cache-Control": "no-store" });
  res.end(asset.body);
}).listen(64208, "127.0.0.1", () => console.log("http://127.0.0.1:64208/"));
