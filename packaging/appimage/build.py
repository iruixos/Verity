#!/usr/bin/env python3
"""Build a Linux x86-64 Verity AppImage from a locked production build."""

# Qt plugin and host library selection adapted from iruixos DiskLens (MIT).
import argparse
import hashlib
import json
import os
import platform
import re
import subprocess
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path[:0] = [str(HERE), str(ROOT), str(ROOT / "tools")]
from image import RUNTIME_SHA256, build_image, write_notices
from stage import ID, copy, portable_entry, stage

from sign_updates import IMAGE, VERSION, identity, marker

del sys.path[:3]

RUNTIME = HERE / "portable-runtime-x86_64"
HOST = re.compile(
    r"linux-vdso.*|ld-linux-.*|lib(c|m|dl|rt|pthread|resolv|util|mvec|anl)\.so\..*"
    r"|lib(fontconfig|expat)\.so\..*"
    r"|lib(GL|EGL|GLX|OpenGL|GLdispatch|GLESv[12]|drm\w*|gbm|vulkan|cuda|nvidia-.*)\.so\..*"
)


def output(*argv):
    return subprocess.check_output(argv, text=True, env={**os.environ, "LC_ALL": "C.UTF-8"}).strip()


def plugins(directory):
    names = [
        "platforms/libqxcb.so",
        "platforms/libqoffscreen.so",
        "wayland-shell-integration/libxdg-shell.so",
        "wayland-decoration-client/libbradient.so",
        "imageformats/libqsvg.so",
        "iconengines/libqsvgicon.so",
        "platforminputcontexts/libcomposeplatforminputcontextplugin.so",
        "platforminputcontexts/libibusplatforminputcontextplugin.so",
        "platformthemes/libqxdgdesktopportal.so",
    ]
    if (directory / "platforms/libqwayland.so").is_file():
        names += ["platforms/libqwayland.so"]
    else:
        names += [
            "platforms/libqwayland-generic.so",
            "platforms/libqwayland-egl.so",
            "wayland-graphics-integration-client/libqt-plugin-wayland-egl.so",
        ]
    return names


def bundle(root, binary):
    prefix = stage(root, binary)
    # This one-shot process must survive the old mount disappearing.
    # It cannot depend on bundled Qt or any other library inside the mount.
    helper = binary.with_name("verity-restart")
    dependencies = output("readelf", "-d", helper)
    needed = set(re.findall(r"\(NEEDED\).*?\[(.*?)\]", dependencies))
    if not needed or needed - {"libc.so.6", "libgcc_s.so.1", "ld-linux-x86-64.so.2", "libm.so.6"}:
        raise ValueError(f"Unexpected restart helper dependencies: {needed}")
    copy(helper, prefix / "libexec/verity-restart", 0o755)
    copy(HERE / "AppRun", root / "AppRun", 0o755)
    # A portable desktop entry has a single launch command that desktop
    # integrators can rewrite to the user's chosen image path.
    entry = prefix / ("share/applications/" + ID + ".desktop")
    entry.write_text(portable_entry(entry.read_text(), VERSION))
    (root / (ID + ".desktop")).symlink_to(entry.relative_to(root))
    (root / (ID + ".svg")).symlink_to("usr/share/icons/hicolor/scalable/apps/" + ID + ".svg")
    (root / ".DirIcon").symlink_to(ID + ".svg")
    (prefix / "bin/qt.conf").write_text("[Paths]\nPrefix=..\nPlugins=lib/qt6/plugins\n")
    directory = Path(output("qmake6", "-query", "QT_INSTALL_PLUGINS"))
    sources = set()
    for path in plugins(directory):
        source = (directory / path).resolve(strict=True)
        copy(source, prefix / "lib/qt6/plugins" / path)
        sources.add(source)
    libraries = {}
    for item in [prefix / "bin/verity", *sorted(sources)]:
        for line in output("ldd", item).splitlines():
            if "not found" in line:
                raise ValueError("Missing runtime dependency " + line)
            m = re.fullmatch(r"\s*(lib[^/\s]+) => (/.+) \(0x[\da-f]+\)", line)
            if m and not HOST.fullmatch(m[1]):
                lib = Path(m[2]).resolve(strict=True)
                if libraries.setdefault(m[1], lib) != lib:
                    raise ValueError("Conflicting library " + m[1])
    for name, lib in sorted(libraries.items()):
        copy(lib, prefix / "lib" / name)
        sources.add(lib)
    return write_notices(root, sources)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    if (
        platform.machine() != "x86_64"
        or hashlib.sha256(RUNTIME.read_bytes()).hexdigest() != RUNTIME_SHA256
    ):
        raise ValueError("Expected the pinned x86-64 runtime.")
    args.out.mkdir(parents=True, exist_ok=True)
    if os.path.lexists(args.out / IMAGE):
        raise FileExistsError("Use a fresh output directory.")
    info = identity()
    with TemporaryDirectory(prefix="verity-image-") as tmp:
        root = Path(tmp) / "AppDir"
        tier, libc = bundle(root, args.binary)
        print(f"Maximum required x86-64 tier {tier}, glibc {libc}")
        if tier != 1 or tuple(map(int, libc.split("."))) > (2, 36):
            raise ValueError("The portable release needs baseline x86-64 and glibc <= 2.36.")
        (root / "usr/share/verity/build.json").write_text(json.dumps(info, sort_keys=True) + "\n")
        # Bind the helper to the signed outer bytes, even in extract-and-run
        # mode. Keep the existing v1 identity at EOF for older scanners.
        helper = root / "usr/libexec/verity-restart"
        trailer = b"\0Verity-Restart-v1\0" + hashlib.sha256(helper.read_bytes()).digest()
        build_image(root, RUNTIME, args.out / IMAGE, trailer + marker(info))


if __name__ == "__main__":
    main()
