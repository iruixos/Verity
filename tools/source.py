#!/usr/bin/env python3
"""Produce the source tarball and its checksummed Arch recipe from an explicit file set."""

import argparse
import gzip
import hashlib
import os
import tarfile
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
VERSION = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["version"]
EPOCH = int(os.environ.get("SOURCE_DATE_EPOCH", "1798502400"))


def archive(source, files, path, prefix):
    with (
        path.open("xb") as out,
        gzip.GzipFile(filename="", fileobj=out, mode="wb", mtime=EPOCH) as gz,
        tarfile.open(fileobj=gz, mode="w", format=tarfile.PAX_FORMAT) as tar,
    ):
        for file in sorted(files):
            if file.is_symlink() or not file.is_file():
                raise ValueError("Unexpected source type " + str(file))
            item = tar.gettarinfo(str(file), arcname=prefix + "/" + str(file.relative_to(source)))
            item.uid = item.gid = 0
            item.mtime = EPOCH
            item.uname = item.gname = "root"
            item.mode = 0o755 if file.stat().st_mode & 0o100 else 0o644
            with file.open("rb") as stream:
                tar.addfile(item, stream)


def sources():
    files = [
        ROOT / n
        for n in (
            ".gitattributes",
            ".gitignore",
            "Cargo.lock",
            "Cargo.toml",
            "LICENSE",
            "Makefile",
            "README.md",
            "CHANGELOG.md",
            "RELEASE_NOTES.md",
            "THIRD_PARTY.md",
            "sign_updates.py",
        )
    ]
    for directory in ("crates", "docs", "resources", "packaging", "tools", "tests"):
        for p in (ROOT / directory).rglob("*"):
            if "__pycache__" in p.parts or p.is_dir() or p.name.endswith((".pyc", "~")):
                continue
            if (
                p.name == "AGENTS.md"
                or p.name.startswith(".")
                or (p.suffix == ".pem" and p.name != "public.pem")
            ):
                raise ValueError("Unexpected source file " + str(p))
            files.append(p)
    return files


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    for directory in ("crates", "docs", "resources", "packaging", "tools", "tests"):
        if args.out.resolve().is_relative_to(ROOT / directory):
            parser.error("Build outside the source archive inputs")
    name = f"verity-{VERSION}"
    dist = args.out / (name + ".tar.gz")
    archive(ROOT, sources(), dist, name)
    pkgbuild = (ROOT / "packaging/arch/PKGBUILD.in").read_text().replace("@VERSION@", VERSION)
    with dist.open("rb") as f:
        checksum = hashlib.file_digest(f, "sha256").hexdigest()
    with (args.out / "PKGBUILD").open("x") as f:
        f.write(pkgbuild.replace("@SHA256@", checksum))
    print(checksum, dist.name)


if __name__ == "__main__":
    main()
