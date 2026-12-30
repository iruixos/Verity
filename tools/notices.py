#!/usr/bin/env python3
"""Recreate the Rust dependency license inventory from an already fetched, locked tree."""

import json
import subprocess
from collections import defaultdict
from pathlib import Path

root = Path(__file__).resolve().parents[1]
meta = json.loads(
    subprocess.check_output(
        [
            "cargo",
            "metadata",
            "--format-version",
            "1",
            "--locked",
            "--offline",
            "--filter-platform",
            "x86_64-unknown-linux-gnu",
        ],
        cwd=root,
    )
)
licenses = defaultdict(list)
index = []
apache = (root / "resources/licenses/Apache-2.0.txt").read_bytes()

for item in sorted(meta["packages"], key=lambda p: (p["name"], p["version"])):
    if not item["source"]:
        continue
    path = Path(item["manifest_path"]).parent
    name = item["name"] + " " + item["version"]
    index.append(
        " | ".join(
            (
                name,
                item["license"],
                item["repository"] or "https://crates.io/crates/" + item["name"],
            )
        )
    )
    found = sorted(
        f
        for f in path.rglob("*")
        if f.is_file()
        and f.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE", "COPYRIGHT"))
        and f.suffix not in (".rs", ".c", ".h", ".py")
    )
    if not found:
        if "Apache-2.0" not in item["license"]:
            raise ValueError("Missing license for " + name)
        licenses[apache].append(name + " · Apache-2.0")
    for f in found:
        content = f.read_bytes().strip()
        record = name + " · " + str(f.relative_to(path))
        if not content or len(content) > 512 * 1024:
            raise ValueError("Invalid license for " + record)
        licenses[content].append(record)

header = (
    "Rust build and runtime dependencies for Verity on Linux x86-64\n"
    "Includes build-only crates. Identical license texts are grouped.\n"
    "CXX-Qt copyright Klarälvdalens Datakonsult AB, a KDAB Group company, and contributors.\n\n"
)
out = [header, "\n".join(index)]
for body, entries in licenses.items():
    out += ["\n\n" + "=" * 72 + "\n", "\n".join(entries), "\n\n", body.decode("utf-8")]
# Keep each notice intact apart from trailing spaces introduced upstream.
text = "\n".join(line.rstrip(" \t") for line in "".join(out).split("\n"))
(root / "resources/licenses/rust-notices.txt").write_text(text + "\n", "utf-8")
print(len(index), "Rust dependency versions,", len(licenses), "distinct notices")
