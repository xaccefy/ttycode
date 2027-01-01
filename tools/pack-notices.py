#!/usr/bin/env python3
"""Writes THIRD-PARTY-LICENSES: the full license texts of the works named in NOTICE.

Run it after the assets or Cargo.lock change:

    python3 -I tools/pack-notices.py VSCODE_SOURCES CODE_SERVER JETBRAINS_OFL CC_BY_4

VSCODE_SOURCES is a git checkout of microsoft/vscode at the version the assets come from, CODE_SERVER
the unpacked code-server they were packed from, the other two are the license texts as files.
The crates of Cargo.lock have to be downloaded (`cargo fetch`).
"""
import glob
import json
import os
import re
import struct
import subprocess
import sys
import tomllib
import zlib

vscode, code_server, ofl, cc_by = sys.argv[1:5]
root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def read(path):
    with open(path, encoding="utf-8", errors="replace") as file:
        return file.read()


def shown(path):
    done = subprocess.run(["git", "-C", vscode, "show", "HEAD:" + path], capture_output=True, text=True)
    return done.stdout if done.returncode == 0 else None


parts = []


def part(title, text):
    parts.append(f"{'=' * 100}\n{title}\n{'=' * 100}\n\n{text.strip()}\n")


def mit(holder):
    return f"""MIT License

{holder}

Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated
documentation files (the "Software"), to deal in the Software without restriction, including without limitation
the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and
to permit persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of
the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO
THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF
CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER
DEALINGS IN THE SOFTWARE."""


license = read(os.path.join(root, "LICENSE"))
part("terminal-code (`tode`), Zenbu Labs", license[license.index("Copyright 2026 Zenbu"):])
part("Visual Studio Code, Microsoft", shown("LICENSE.txt"))
part("code-server, Coder", read(os.path.join(code_server, "LICENSE")))

# The grammars and themes in the pack, as VS Code's own notices have them.
pack = open(os.path.join(root, "assets", "builtin.pack"), "rb").read()
length = struct.unpack("<I", pack[:4])[0]
index = json.loads(zlib.decompress(pack[4 : 4 + length]))
notices = [s.strip() for s in re.split(r"^-{20,}\s*$", shown("ThirdPartyNotices.txt"), flags=re.M) if s.strip()]
wanted = {"https://github.com/microsoft/vscode-codicons"}
for folder in sorted({name.split("/")[0] for name in index}):
    manifest = shown(f"extensions/{folder}/cgmanifest.json")
    for entry in json.loads(manifest)["registrations"] if manifest else []:
        component = entry["component"]
        source = component.get("git") or component.get("other") or component.get("npm")
        # What the HTML extension's server is made of is not carried: only its package.json is.
        if folder != "html-language-features":
            wanted.add(source.get("repositoryUrl") or source.get("downloadUrl"))


def plain(url):
    return url.lower().rstrip("/").removesuffix(".git").split("github.com/")[-1]


chosen, missing = [], []
for url in sorted(wanted):
    found = [n for n in notices if plain(url) in "\n".join(n.splitlines()[:3]).lower()]
    if not found:
        missing.append(url)
    chosen += [n for n in found if n not in chosen]
if missing:
    sys.exit(f"no notice found for {missing}")
for notice in chosen:
    part(notice.splitlines()[0], notice)

part("Emmet, https://github.com/emmetio/emmet", mit("Copyright (c) 2020 Sergey Chikuyonok <serge.che@gmail.com>"))
part("JetBrains Mono", read(ofl))
part("Codicons: the icons, Creative Commons Attribution 4.0", read(cc_by))

# Every crate of Cargo.lock; a text that several share is written once.
texts, bare = {}, []
registry = glob.glob(os.path.expanduser(os.environ.get("CARGO_HOME", "~/.cargo")) + "/registry/src/*")
lock = tomllib.loads(read(os.path.join(root, "Cargo.lock")))
for package in lock["package"]:
    if "source" not in package:
        continue
    name = f"{package['name']} {package['version']}"
    folder = next(f for r in registry if os.path.isdir(f := f"{r}/{package['name']}-{package['version']}"))
    meta = tomllib.loads(read(f"{folder}/Cargo.toml"))["package"]
    said = f"{name} ({meta.get('license', 'see its text')})"
    files = sorted(
        f
        for pattern in ("*", "oniguruma/*")
        for f in glob.glob(f"{folder}/{pattern}")
        if os.path.isfile(f) and os.path.basename(f).upper().startswith(("LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "NOTICE", "UNLICENSE"))
    )
    if not files:
        bare.append(said + (" by " + ", ".join(meta["authors"]) if meta.get("authors") else ""))
    for file in files:
        users = texts.setdefault(read(file).strip(), [])
        if said not in users:
            users.append(said)
for text, users in texts.items():
    part("Rust crates: " + ",\n  ".join(users), text)
part("Rust crates that ship no license file. Those offered under MIT are used under it:\n  " + ",\n  ".join(bare), mit("Copyright (c) the authors named above"))

head = "The full license texts of the works named in NOTICE. Written by tools/pack-notices.py.\n\n"
with open(os.path.join(root, "THIRD-PARTY-LICENSES"), "w", encoding="utf-8") as out:
    out.write(head + "\n".join(parts))
print(f"{len(chosen)} notices of VS Code, {len(texts)} texts of crates, {len(bare)} crates without one")
