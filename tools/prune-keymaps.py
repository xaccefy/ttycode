#!/usr/bin/env python3
"""Drops shortcuts for commands this program does not have from assets/keymaps.

The keymaps are those of VS Code, which binds hundreds of commands of features that are left out
here (chat, notebooks, ...). Run it after commands were added, on freshly exported keymaps.
"""
import glob
import re

names = set()
for path in glob.glob("src/**/*.rs", recursive=True):
    names.update(re.findall(r'"([A-Za-z][\w.\-]*)"', open(path, encoding="utf-8").read()))


def known(command: str) -> bool:
    # Movements that select are those that do not, with a word more.
    if command in names or command.endswith("Select") and command[:-6] in names:
        return True
    # The terminal knows its commands by the last part of their names.
    prefix = "workbench.action.terminal."
    return command.startswith(prefix) and command[len(prefix):] in names


for path in ["assets/keymaps/linux.tsv", "assets/keymaps/mac.tsv"]:
    lines = open(path, encoding="utf-8").read().splitlines()
    kept = [line for line in lines if known(line.split("\t")[1])]
    open(path, "w", encoding="utf-8").write("\n".join(kept) + "\n")
    print(f"{path}: {len(kept)} of {len(lines)} kept")
