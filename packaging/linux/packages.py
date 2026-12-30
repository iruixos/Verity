#!/usr/bin/env python3
"""Package a baseline binary using dpkg-deb and rpmbuild. No package installation."""

import argparse
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools"))
from source import EPOCH, VERSION, archive
from stage import stage

sys.path.pop(0)


def run(*args):
    subprocess.run(
        args, check=True, env=dict(os.environ, LC_ALL="C.UTF-8", SOURCE_DATE_EPOCH=str(EPOCH))
    )


def check_binary(binary):
    name = subprocess.check_output([binary, "--version"], text=True).strip()
    if name != "Verity " + VERSION:
        raise ValueError("Unexpected binary version " + name)
    requirements = subprocess.check_output(["readelf", "--version-info", binary], text=True)
    for lib, ceiling in (("GLIBC", (2, 34)), ("GLIBCXX", (3, 4, 22)), ("Qt", (6, 4))):
        versions = [
            tuple(map(int, x.split(".")))
            for x in re.findall(r"Name: " + lib + r"_([0-9.]+)\s", requirements)
        ]
        if not versions or max(versions) > ceiling:
            raise ValueError(f"Recheck {lib} dependencies for this build {versions}")


def assemble(out, binary):
    check_binary(binary)
    out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="verity-packages-") as tmp:
        work = Path(tmp)
        tree = work / "root"
        stage(tree, binary)
        native = f"verity-{VERSION}-linux-x86_64"
        rpmdir = work / "rpmbuild"
        for directory in ("SOURCES", "SPECS", "BUILD", "BUILDROOT", "RPMS", "SRPMS"):
            (rpmdir / directory).mkdir(parents=True, exist_ok=True)
        files = [path for path in tree.rglob("*") if path.is_file()]
        archive(tree, files, rpmdir / "SOURCES" / (native + ".tar.gz"), native)
        spec = rpmdir / "SPECS/verity.spec"
        spec.write_text(
            (ROOT / "packaging/rpm/verity.spec").read_text().replace("@VERSION@", VERSION)
        )
        run(
            "rpmbuild",
            "--define",
            "_tmppath " + str(work),
            "--define",
            "_topdir " + str(rpmdir),
            "--define",
            "_buildhost localhost",
            "--define",
            "use_source_date_epoch_as_buildtime 1",
            "--define",
            "clamp_mtime_to_source_date_epoch 1",
            "-bb",
            str(spec),
        )
        (rpm,) = (rpmdir / "RPMS").glob("*/*.rpm")
        run("rpm", "-K", "--nosignature", rpm)
        output = out / rpm.name
        with rpm.open("rb") as f, output.open("xb") as g:
            shutil.copyfileobj(f, g)
        control = (ROOT / "packaging/deb/control").read_text()
        size = sum((p.stat().st_size + 1023) // 1024 for p in files)
        (tree / "DEBIAN").mkdir()
        (tree / "DEBIAN/control").write_text(
            control.replace("@VERSION@", VERSION).replace("@KIB@", str(size))
        )
        docs = tree / "usr/share/doc/verity"
        shutil.copyfile(ROOT / "LICENSE", docs / "copyright")
        deb = out / f"verity_{VERSION}-1_amd64.deb"
        if os.path.lexists(deb):
            raise FileExistsError(deb)
        run("dpkg-deb", "--root-owner-group", "-Zxz", "-z6", "--build", tree, deb)
        print("Built", deb, output)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    os.umask(0o022)
    assemble(args.out.absolute(), args.binary.resolve(strict=True))
