#!/usr/bin/env python3
"""Build disposable offline AppImages for restart tests, never for distribution.

Run in an offline, temporary build environment. Only a private source copy is
modified. No override of the production transport, trust root or startup
behavior exists in packaged Verity.
"""
import hashlib
import json
import os
import secrets
import shutil
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BASE = "https://github.com/iruixos/Verity"
OLD = "0.0.71"
NEW = "0.0.72"
API = "https://api.github.com/repos/iruixos/Verity/releases"
# The source under test still does the normal checks on every URL, asset,
# signature and byte. Only the HTTPS response is substituted.
REQUEST = r"""
        if let Some(root) = std::env::var_os("VERITY_FIXTURE") {
            let name = trust::sha256(url.as_bytes());
            let data = std::fs::read(std::path::Path::new(&root).join(name))
                .context("Offline test endpoint unavailable")?;
            return Ok(Response {
                status: 200,
                headers: Default::default(),
                body: Box::new(std::io::Cursor::new(data)),
            });
        }
        bail!("Offline fixture has no network transport");
"""


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def replace(path, old, new, count=1):
    text = path.read_text()
    if text.count(old) != count:
        raise ValueError(f"Review fixture patch in {path.name}")
    path.write_text(text.replace(old, new))


def generate(directory):
    if directory.resolve().is_relative_to(ROOT):
        raise ValueError("Choose an output folder outside the checkout.")
    directory.mkdir(mode=0o700)
    with tempfile.TemporaryDirectory(dir=directory) as name:
        tmp = Path(name)
        src = tmp / "source"
        shutil.copytree(
            ROOT, src, ignore=shutil.ignore_patterns(".git", "dist", "target", "build", "__pycache__")
        )
        private = tmp / "fixture.key"
        public = src / "packaging/updater/public.pem"
        password = secrets.token_hex(32).encode() + b"\n"

        def run(*args):
            subprocess.run(args, cwd=src, check=True, input=password, timeout=1200)

        run("openssl", "genpkey", "-algorithm", "ED25519", "-aes-256-cbc",
            "-pass", "stdin", "-out", private)
        private.chmod(0o600)
        run("openssl", "pkey", "-in", private, "-passin", "stdin", "-pubout", "-out", public)
        run("openssl", "pkey", "-in", public, "-pubin", "-outform", "DER",
            "-out", "resources/trust/Verity.der")
        (src / "resources/manifests/Verity.json").write_text("[]\n")
        github = src / "crates/core/src/github.rs"
        text = github.read_text()
        start = text.index("        let mut req = self.0.get(url);")
        stop = text.index("\n    }\n}", start)
        github.write_text(text[:start] + REQUEST + text[stop:])
        previous = tomllib.loads((src / "Cargo.toml").read_text())["workspace"]["package"]["version"]
        for version in (OLD, NEW):
            replace(src / "Cargo.toml", f'version = "{previous}"', f'version = "{version}"')
            for package in ("verity", "verity-core"):
                replace(src / "Cargo.lock", f'name = "{package}"\nversion = "{previous}"',
                        f'name = "{package}"\nversion = "{version}"')
            previous = version
            run("make", "build")
            app_run = src / "packaging/appimage/AppRun"
            original = app_run.read_text()
            for scenario in (("old",) if version == OLD else ("good", "crash", "probe")):
                if scenario == "crash":
                    # Version probe succeeds. Real application startup fails.
                    app_run.write_text(original.replace("set -eu", 'set -eu\n[ "${1:-}" = "--version" ] || exit 32'))
                if scenario == "probe":
                    app_run.write_text(original.replace("set -eu", 'set -eu\nexit 33'))
                work = tmp / scenario
                work.mkdir()
                run("make", "appimage", "OUT=" + str(work))
                payload = next(work.glob("*.AppImage"))
                folder = directory / scenario
                signer = [sys.executable, "-IB", "sign_updates.py"]
                options = ["--out", folder, "--key", private]
                run(*signer, "create", *options, payload)
                image = folder / payload.name
                shutil.copy2(payload, image)
                (folder / (image.name + ".sha256")).write_text(f"{digest(image)}  {image.name}\n")
                (folder / "SHA256SUMS").write_text(
                    "".join(f"{digest(f)}  {f.name}\n" for f in sorted(folder.iterdir()))
                )
                run(*signer, "sign-inventory", *options)
                tag = "release-" + version
                assets = []
                for n, file in enumerate(sorted(folder.iterdir()), 1):
                    assets.append(dict(id=n, name=file.name, size=file.stat().st_size,
                                       digest="sha256:" + digest(file), state="uploaded",
                                       browser_download_url=f"{BASE}/releases/download/{tag}/{file.name}"))
                release = dict(id=71 if scenario == "old" else 72, tag_name=tag,
                               name="Disposable Verity test build", prerelease=False, draft=False,
                               assets=assets, published_at="2026-12-29T00:00:00Z",
                               html_url=f"{BASE}/releases/tag/{tag}", body="Local test only.")
                (directory / (scenario + ".json")).write_text(json.dumps(release))
    print("Prepared isolated fixtures with disposable public identity", flush=True)


def route(folder, scenario, out):
    out.mkdir(mode=0o700)
    def write(url, blob):
        (out / hashlib.sha256(url.encode()).hexdigest()).write_bytes(blob)
    for key in ("old", scenario):
        raw = (folder / (key + ".json")).read_bytes()
        release = json.loads(raw)
        write(API + "/tags/" + release["tag_name"], raw)
        if key != "old":
            write(API + "/latest", raw)
        for asset in release["assets"]:
            write(asset["browser_download_url"], (folder / key / asset["name"]).read_bytes())


if __name__ == "__main__":
    if len(sys.argv) != 2 or not os.environ.get("CARGO_NET_OFFLINE") == "true":
        raise SystemExit("Use an isolated offline build root and a fresh output folder.")
    generate(Path(sys.argv[1]).resolve())
