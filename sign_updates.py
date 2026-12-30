#!/usr/bin/env python3
"""Offline verifier and release signer for Verity. No download or publication commands."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import resource
import stat
import subprocess
import sys
import tempfile
import time
import tomllib
from pathlib import Path

SOURCE = Path(__file__).resolve().parent
PUBLIC = SOURCE / "packaging/updater/public.pem"
VERSION = tomllib.loads((SOURCE / "Cargo.toml").read_text("utf-8"))["workspace"]["package"][
    "version"
]
CHANNEL = "stable" if "-" not in VERSION else "preview"
REVISION = 1
TAG = "release-" + VERSION
NAME = "updates-v1.json"
SUMS = "SHA256SUMS"
IMAGE = f"Verity-{VERSION}-x86_64.AppImage"
ENV = {"PATH": "/usr/bin:/bin", "LANG": "C"}
OPENSSL = "/usr/bin/openssl"


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def regular(path, limit=2**31):
    info = path.lstat()
    require(
        stat.S_ISREG(info.st_mode) and 0 < info.st_size <= limit, "Missing or unsafe " + path.name
    )
    return info.st_size


def digest(path):
    regular(path)
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def key_pin():
    regular(PUBLIC, 4096)
    result = subprocess.run(
        [OPENSSL, "pkey", "-pubin", "-in", PUBLIC, "-outform", "DER"],
        check=False,
        capture_output=True,
        env=ENV,
        stdin=subprocess.DEVNULL,
        timeout=10,
    )
    require(
        result.returncode == 0
        and len(result.stdout) == 44
        and result.stdout.startswith(bytes.fromhex("302a300506032b6570032100")),
        "A registered Ed25519 public key is required.",
    )
    return hashlib.sha256(result.stdout).hexdigest()


def identity():
    return {
        "app": "Verity",
        "channel": CHANNEL,
        "version": VERSION,
        "edition": "x86_64",
        "revision": REVISION,
        "key_sha256": key_pin(),
    }


def marker(info):
    canonical = json.dumps(info, separators=(",", ":"), sort_keys=True).encode()
    return b"\0Verity-AppImage-v1\0" + hashlib.sha256(canonical).digest()


def targets(images):
    require(
        len(images) == 1 and images[0].name == IMAGE, "Expected the complete Verity edition list."
    )
    path = images[0]
    size = regular(path)
    tail = marker(identity())
    with path.open("rb") as stream:
        elf = stream.read(20)
        require(
            elf[:6] == b"\x7fELF\x02\x01" and elf[8:11] == b"AI\x02" and elf[18:] == b"\x3e\0",
            "Expected an x86-64 type 2 AppImage.",
        )
        stream.seek(-len(tail), os.SEEK_END)
        require(stream.read() == tail, "The edition, key or build identity differs.")
    return [
        {
            "edition": "x86_64",
            "name": path.name,
            "revision": REVISION,
            "sha256": digest(path),
            "size": size,
        }
    ]


def metadata(images, expires):
    require(
        type(expires) is int and int(time.time()) < expires <= int(time.time()) + 365 * 86400,
        "Invalid or expired release metadata.",
    )
    doc = {
        "schema": 1,
        "app": "Verity",
        "channel": CHANNEL,
        "version": VERSION,
        "platform": "linux-appimage",
        "tag": TAG,
        "expires": expires,
        "targets": targets(images),
    }
    return (json.dumps(doc, sort_keys=True, indent=2) + "\n").encode("utf-8")


def verify(message, signature):
    regular(message, 1024 * 1024)
    require(regular(signature, 64) == 64, "Expected a 64-byte Ed25519 signature.")
    result = subprocess.run(
        [
            OPENSSL,
            "pkeyutl",
            "-verify",
            "-rawin",
            "-pubin",
            "-inkey",
            PUBLIC,
            "-in",
            message,
            "-sigfile",
            signature,
        ],
        stdin=subprocess.DEVNULL,
        check=False,
        capture_output=True,
        env=ENV,
        timeout=30,
    )
    require(result.returncode == 0, "Invalid signature.")


def sign(message, signature, key):
    # The release host passes a verified wallet unlock by private pipe.
    require(not sys.stdin.isatty(), "Use the release host's KDE Wallet signer.")
    require(not os.path.lexists(signature), "A signature already exists.")
    regular(key, 4096)
    require(
        key.lstat().st_uid == os.getuid()
        and not key.lstat().st_mode & 0o077
        and key.lstat().st_nlink == 1
        and key.read_bytes().startswith(b"-----BEGIN ENCRYPTED PRIVATE KEY-----"),
        "Expected an owner-only, encrypted signing key.",
    )
    result = subprocess.run(
        [OPENSSL, "pkeyutl", "-sign", "-rawin", "-inkey", key, "-passin", "stdin", "-in", message],
        stdin=sys.stdin.buffer,
        check=False,
        capture_output=True,
        env=ENV,
        timeout=30,
    )
    require(result.returncode == 0 and len(result.stdout) == 64, "Verity signing failed.")
    with tempfile.TemporaryDirectory(dir=signature.parent) as directory:
        tmp = Path(directory) / "signature"
        tmp.write_bytes(result.stdout)
        verify(message, tmp)
        os.link(tmp, signature)


def inventory(folder):
    path = folder / SUMS
    regular(path, 1024 * 1024)
    names = set()
    for line in path.read_text("utf-8").splitlines():
        match = re.fullmatch(r"([a-f0-9]{64}) [ *]([a-zA-Z0-9][a-zA-Z0-9._+-]*)", line)
        require(
            match and match[2] not in names and match[2] not in (SUMS, SUMS + ".sig"),
            "Malformed or duplicate inventory record.",
        )
        require(digest(folder / match[2]) == match[1], "Checksum mismatch for " + match[2])
        names.add(match[2])
    files = {p.name for p in folder.iterdir()} - {SUMS, SUMS + ".sig"}
    require(
        names == files and {NAME, NAME + ".sig", IMAGE} <= names, "Incomplete upload inventory."
    )
    return len(names)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "action", choices=("create", "verify", "sign-inventory", "verify-inventory")
    )
    parser.add_argument("--key", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--days", type=int, default=180)
    parser.add_argument("--tag", default=TAG)
    parser.add_argument("images", nargs="*", type=Path)
    args = parser.parse_intermixed_args()
    folder = args.out.absolute()
    require(not folder.is_symlink(), "Use a real output directory.")
    raw = folder / NAME
    signature = folder / (NAME + ".sig")
    require(args.tag == TAG and 1 <= args.days <= 365, "Unexpected version, tag or lifetime.")
    require(
        bool(args.key) == (args.action in ("create", "sign-inventory")),
        "Invalid signing arguments.",
    )
    images = args.images
    if args.action.endswith("inventory"):
        require(not images, "Use the assembled folder for inventory checks.")
        images = [folder / IMAGE]
    if args.action == "create":
        payload = metadata(images, int(time.time()) + args.days * 86400)
        folder.mkdir(mode=0o700)
        with raw.open("xb") as f:
            f.write(payload)
        sign(raw, signature, args.key)
    verify(raw, signature)
    regular(raw, 65536)
    document = raw.read_bytes()
    require(
        document == metadata(images, json.loads(document)["expires"]),
        "The signed release differs from the tested files or release plan.",
    )
    if args.action.endswith("inventory"):
        count = inventory(folder)
        sums, sig = folder / SUMS, folder / (SUMS + ".sig")
        if args.action == "sign-inventory":
            sign(sums, sig, args.key)
        verify(sums, sig)
        require(inventory(folder) == count, "Inventory changed during verification.")
        print(f"PASS signed SHA-256 inventory for all {count} payloads")
    print(f"PASS Verity {VERSION} {CHANNEL} {TAG} · {IMAGE} · Ed25519 and SHA-256")


if __name__ == "__main__":
    os.umask(0o077)
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    try:
        main()
    except (ValueError, KeyError, TypeError, OSError, subprocess.SubprocessError) as exc:
        sys.exit(f"Verification stopped. {exc}")
