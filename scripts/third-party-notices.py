#!/usr/bin/env python3
"""The Rust dependencies' licences, from `cargo metadata`.

  scripts/third-party-notices.py table <file.md>   rewrite the list between the file's markers
  scripts/third-party-notices.py texts <file.txt>  write every licence text the crates ship
"""
import json
import os
import subprocess
import sys

BEGIN, END = "<!-- crates: begin -->", "<!-- crates: end -->"
TARGETS = ["aarch64-apple-darwin", "x86_64-apple-darwin", "aarch64-unknown-linux-gnu", "x86_64-unknown-linux-gnu"]
NAMES = ("LICEN", "COPYING", "NOTICE", "UNLICENSE")


def crates():
    command = ["cargo", "metadata", "--format-version", "1", "--locked"]
    for target in TARGETS:
        command += ["--filter-platform", target]
    data = json.loads(subprocess.check_output(command))
    nodes = {node["id"]: node for node in data["resolve"]["nodes"]}
    ours, seen, todo = set(data["workspace_members"]), set(), list(data["workspace_members"])
    while todo:
        current = todo.pop()
        if current in seen:
            continue
        seen.add(current)
        for dependency in nodes[current]["deps"]:
            if any(kind["kind"] != "dev" for kind in dependency["dep_kinds"]):
                todo.append(dependency["pkg"])
    found = [package for package in data["packages"] if package["id"] in seen - ours]
    return sorted(found, key=lambda package: (package["name"], package["version"]))


def table(path):
    rows = ["| Crate | Version | Licence |", "| --- | --- | --- |"]
    for package in crates():
        link = package["repository"] or f"https://crates.io/crates/{package['name']}"
        rows.append(f"| [{package['name']}]({link}) | {package['version']} | {package['license'] or 'see crate'} |")
    with open(path) as handle:
        text = handle.read()
    before, rest = text.split(BEGIN)
    after = rest.split(END)[1]
    with open(path, "w") as handle:
        handle.write(f"{before}{BEGIN}\n" + "\n".join(rows) + f"\n{END}{after}")


def texts(path):
    """Each distinct text once, under the crates that ship it."""
    users, bare = {}, []
    for package in crates():
        name = f"{package['name']} {package['version']}"
        folder = os.path.dirname(package["manifest_path"])
        files = [f for f in sorted(os.listdir(folder)) if f.upper().startswith(NAMES) and os.path.isfile(os.path.join(folder, f))]
        for file in files:
            with open(os.path.join(folder, file), errors="replace") as handle:
                users.setdefault(handle.read().strip(), []).append(name)
        if not files:
            authors = ", ".join(package["authors"]) or "its authors"
            bare.append(f"{name}: {package['license']}, by {authors} ({package['repository']})")
    line = "=" * 80
    with open(path, "w") as handle:
        for text, names in users.items():
            handle.write(f"{line}\n{', '.join(dict.fromkeys(names))}\n{line}\n\n{text}\n\n")
        handle.write(f"{line}\nCrates that ship no licence file, and the licence each declares\n{line}\n\n" + "\n".join(bare) + "\n")


if __name__ == "__main__":
    if len(sys.argv) != 3 or sys.argv[1] not in ("table", "texts"):
        sys.exit(__doc__)
    {"table": table, "texts": texts}[sys.argv[1]](sys.argv[2])
