#!/usr/bin/env python3
"""Stage one Verity installation. Only writes into a supplied build tree."""

import argparse
import os
import shutil
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
ID = "org.iruixos.verity"


def copy(src, dest, mode=0o644):
    if not src.is_file() or src.is_symlink():
        raise ValueError("Unexpected input " + str(src))
    dest.parent.mkdir(parents=True, exist_ok=True)
    with dest.open("xb") as target, src.open("rb") as source:
        shutil.copyfileobj(source, target)
    dest.chmod(mode)


def portable_entry(text, version):
    """Retain a single Exec for desktop integrators that rewrite the AppImage path."""
    lines = text.splitlines()
    # A portable image cannot rely on a system-wide verity command.
    entry = []
    for line in lines:
        if line.startswith("[Desktop Action "):
            break
        if not line.startswith("Actions="):
            entry.append(line)
    return "\n".join(entry).rstrip() + f"\nX-AppImage-Version={version}\n"


def stage(dest, binary, prefix="/usr"):
    if dest.resolve() == Path("/") or not prefix.startswith("/") or ".." in Path(prefix).parts:
        raise ValueError("Provide a staging directory and an absolute prefix")
    target = dest / prefix.lstrip("/")
    libs = subprocess.check_output(["readelf", "-d", binary], text=True)
    if "libQt6Widgets.so." not in libs or "libQt6Test.so." in libs:
        raise ValueError("Only a production Verity binary may be packaged")
    copy(binary, target / "bin/verity", 0o755)
    share = target / "share"
    for group, suffix in (("applications", ".desktop"), ("metainfo", ".metainfo.xml")):
        name = ID + suffix
        copy(ROOT / "packaging/linux" / name, share / group / name)
    icons = share / "icons/hicolor"
    copy(ROOT / "resources/branding/verity-mark.svg", icons / "scalable/apps" / (ID + ".svg"))
    for size in (16, 24, 32, 48, 64, 128, 256, 512):
        copy(
            ROOT / f"resources/icons/verity-{size}.png",
            icons / f"{size}x{size}/apps" / (ID + ".png"),
        )
    for name in (
        "LICENSE",
        "resources/licenses/rust-notices.txt",
        "resources/licenses/wayland-protocols.txt",
    ):
        copy(ROOT / name, share / "licenses/verity" / Path(name).name)
    for path in [
        *(ROOT / "docs").glob("*.md"),
        *(ROOT / "docs").glob("*.png"),
        *(ROOT / "docs/images").glob("*.png"),
        ROOT / "README.md",
        ROOT / "THIRD_PARTY.md",
        ROOT / "RELEASE_NOTES.md",
        ROOT / "CHANGELOG.md",
    ]:
        if path.is_file():
            copy(path, share / "doc/verity" / path.relative_to(ROOT))
    copy(ROOT / "packaging/updater/public.pem", share / "verity/release-public.pem")
    return target


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--destdir", type=Path, required=True)
    parser.add_argument("--prefix", default="/usr")
    args = parser.parse_args()
    os.umask(0o022)
    stage(args.destdir, args.binary, args.prefix)
