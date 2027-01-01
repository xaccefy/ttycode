#!/usr/bin/env node
// Collects what VS Code ships as data (languages, grammars, snippets, themes, icon fonts) from an
// unpacked code-server or VS Code into the files under assets/ that are built into ttycode.
//
//   node tools/pack-assets.mjs /path/to/code-server/lib/vscode
//
// The pack is an index followed by the files, each deflated on its own so that only what a file
// being edited needs is ever inflated:
//   u32 length of the index | deflated JSON { path: [offset, packed length, length] } | files
import fs from "node:fs";
import path from "node:path";
import zlib from "node:zlib";

const vscode = process.argv[2];
if (!vscode) throw new Error("usage: pack-assets.mjs <code-server>/lib/vscode");
const assets = path.join(import.meta.dirname, "..", "assets");
const extensions = path.join(vscode, "extensions");
// Parts of Microsoft's services, with nothing for an editor without them.
const SKIP = new Set(["copilot", "prompt-basics", "extension-editing", "ms-vscode.js-debug", "ms-vscode.vscode-js-profile-table"]);

/** JSON with comments and trailing commas, as VS Code reads its own files. */
function parse(text) {
  let out = "";
  // Where a comma was written that turns out to trail; strings are never touched.
  let comma = -1;
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (c === '"') {
      const from = i;
      for (i++; text[i] !== '"'; i++) if (text[i] === "\\") i++;
      out += text.slice(from, i + 1);
      comma = -1;
    } else if (c === "/" && text[i + 1] === "/") {
      while (i < text.length && text[i] !== "\n") i++;
    } else if (c === "/" && text[i + 1] === "*") {
      i = text.indexOf("*/", i) + 1;
    } else if (/\s|\uFEFF/.test(c)) {
      out += " ";
    } else {
      if ((c === "}" || c === "]") && comma >= 0) out = out.slice(0, comma) + out.slice(comma + 1);
      comma = c === "," ? out.length : -1;
      out += c;
    }
  }
  return JSON.parse(out);
}

const files = new Map();
const add = (name, value) => files.set(name, Buffer.isBuffer(value) ? value : Buffer.from(JSON.stringify(value)));

for (const dir of fs.readdirSync(extensions).sort()) {
  if (SKIP.has(dir)) continue;
  const root = path.join(extensions, dir);
  let manifest;
  try {
    manifest = parse(fs.readFileSync(path.join(root, "package.json"), "utf8"));
  } catch {
    continue;
  }
  let words = {};
  try {
    words = parse(fs.readFileSync(path.join(root, "package.nls.json"), "utf8"));
  } catch {}
  const said = (value) =>
    typeof value === "string" ? value.replace(/^%(.*)%$/, (all, key) => (typeof words[key] === "string" ? words[key] : words[key]?.message ?? all)) : value;
  const from = manifest.contributes ?? {};
  const contributes = {};
  for (const kind of ["languages", "grammars", "snippets", "themes", "iconThemes"]) {
    if (from[kind]?.length) contributes[kind] = from[kind];
  }
  // Settings a language starts with, such as tabs in Makefiles.
  const defaults = Object.fromEntries(Object.entries(from.configurationDefaults ?? {}).filter(([key]) => key.startsWith("[")));
  if (Object.keys(defaults).length) contributes.configurationDefaults = defaults;
  if (Object.keys(contributes).length === 0) continue;
  const include = (relative) => {
    if (!relative) return;
    const name = path.posix.normalize(relative);
    const key = `${dir}/${name}`;
    if (files.has(key)) return;
    const file = path.join(root, name);
    if (!fs.existsSync(file)) return;
    const raw = fs.readFileSync(file);
    if (!name.endsWith(".json")) return add(key, raw);
    const value = parse(raw.toString("utf8"));
    delete value.information_for_contributors;
    delete value.version;
    add(key, value);
    if (typeof value.include === "string") include(path.posix.join(path.posix.dirname(name), value.include));
    // The pictures an icon theme is made of.
    for (const icon of Object.values(value.iconDefinitions ?? {})) if (icon.iconPath) include(path.posix.join(path.posix.dirname(name), icon.iconPath));
  };
  for (const language of contributes.languages ?? []) include(language.configuration);
  for (const kind of ["grammars", "snippets", "themes", "iconThemes"]) {
    for (const item of contributes[kind] ?? []) {
      if (item.label) item.label = said(item.label);
      include(item.path);
    }
  }
  add(`${dir}/package.json`, { name: manifest.name, publisher: manifest.publisher ?? "vscode", displayName: said(manifest.displayName), version: manifest.version, description: said(manifest.description), categories: manifest.categories, contributes });
}

const index = {};
const blobs = [];
let offset = 0;
let whole = 0;
for (const [name, data] of files) {
  const packed = zlib.deflateSync(data, { level: 9 });
  index[name] = [offset, packed.length, data.length];
  blobs.push(packed);
  offset += packed.length;
  whole += data.length;
}
const head = zlib.deflateSync(Buffer.from(JSON.stringify(index)), { level: 9 });
const size = Buffer.alloc(4);
size.writeUInt32LE(head.length);
fs.writeFileSync(path.join(assets, "builtin.pack"), Buffer.concat([size, head, ...blobs]));
console.log(`${files.size} files, ${(whole / 1e6).toFixed(1)} MB packed into ${((offset + head.length) / 1e6).toFixed(2)} MB`);

/** The font inside a WOFF file: its tables are deflated, nothing else is different. */
function unwoff(woff) {
  const tables = woff.readUInt16BE(12);
  const entries = [];
  for (let i = 0; i < tables; i++) {
    const at = 44 + i * 20;
    const [from, packed, length] = [4, 8, 12].map((o) => woff.readUInt32BE(at + o));
    const raw = woff.subarray(from, from + packed);
    entries.push({ tag: woff.subarray(at, at + 4), sum: woff.readUInt32BE(at + 16), data: packed < length ? zlib.inflateSync(raw) : raw });
  }
  const power = 2 ** Math.floor(Math.log2(tables));
  const header = Buffer.alloc(12 + 16 * tables);
  header.writeUInt32BE(woff.readUInt32BE(4), 0);
  header.writeUInt16BE(tables, 4);
  header.writeUInt16BE(power * 16, 6);
  header.writeUInt16BE(Math.log2(power), 8);
  header.writeUInt16BE((tables - power) * 16, 10);
  const parts = [header];
  let at = header.length;
  entries.forEach(({ tag, sum, data }, i) => {
    tag.copy(header, 12 + i * 16);
    header.writeUInt32BE(sum, 16 + i * 16);
    header.writeUInt32BE(at, 20 + i * 16);
    header.writeUInt32BE(data.length, 24 + i * 16);
    const padded = Buffer.alloc(Math.ceil(data.length / 4) * 4);
    data.copy(padded);
    parts.push(padded);
    at += padded.length;
  });
  return Buffer.concat(parts);
}

fs.mkdirSync(path.join(assets, "fonts"), { recursive: true });
fs.copyFileSync(path.join(vscode, "out", "media", "codicon.ttf"), path.join(assets, "fonts", "codicon.ttf"));
fs.writeFileSync(path.join(assets, "fonts", "seti.ttf"), unwoff(fs.readFileSync(path.join(extensions, "theme-seti", "icons", "seti.woff"))));
