#!/usr/bin/env python3
"""The licences of every crate in the program, for the packages: the texts
that come with the crates, each written once with the crates that use it.

  packaging/licenses.py [TARGET] > THIRD-PARTY-LICENSES
"""
import json
import subprocess
import sys
from pathlib import Path

target = sys.argv[1] if len(sys.argv) > 1 else "x86_64-unknown-linux-gnu"
meta = json.loads(subprocess.check_output(
    ["cargo", "metadata", "--locked", "--format-version=1", "--filter-platform", target]))
used, todo = set(), [meta["resolve"]["root"]]
nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
while todo:
    if (crate := todo.pop()) not in used:
        used.add(crate)
        # Not what is only for the tests or the build scripts.
        todo += [d["pkg"] for d in nodes[crate]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
used.discard(meta["resolve"]["root"])

texts, bare = {}, []
for p in sorted((p for p in meta["packages"] if p["id"] in used), key=lambda p: p["name"]):
    name = f'{p["name"]} {p["version"]} ({p["license"] or "see its text"})'
    files = [f for f in sorted(Path(p["manifest_path"]).parent.iterdir())
             if f.is_file() and f.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE", "COPYRIGHT"))]
    if not files:
        bare.append(f'{name}  {p["repository"] or ""}')
    for f in files:
        texts.setdefault(f.read_text(errors="replace").strip(), []).append(name)

print("ai-terminal contains these crates.")
if bare:
    print("\nWithout a licence text of their own in the crate:\n")
    print("\n".join("  " + b for b in bare))
for text, names in texts.items():
    print("\n" + "=" * 78 + "\n" + "\n".join(names) + "\n" + "-" * 78 + "\n" + text)
