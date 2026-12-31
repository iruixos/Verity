#!/usr/bin/env python3
"""Exercise the native test build with disposable XDG directories and no real installation."""

import argparse
import fcntl
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

parser = argparse.ArgumentParser()
parser.add_argument("binary", type=Path)
parser.add_argument("capture", type=Path)
parser.add_argument("--fixtures", type=Path, help="optional audited release fixtures")
parser.add_argument("--installed", action="store_true")
parser.add_argument("--spectrum", action="store_true", help="start layout checks in Spectrum")
parser.add_argument("--offline", action="store_true")
parser.add_argument("--uninstall", action="store_true", help="test uninstall and recovery offline")
parser.add_argument("--alerts", action="store_true", help="exercise clock, history and tray states")
parser.add_argument(
    "--layout",
    metavar="WIDTHxHEIGHT",
    help="exercise five installed rows, tracking, dropdowns and both window scales offline",
)
parser.add_argument(
    "--screen", metavar="WIDTHxHEIGHT", help="virtual screen for offscreen captures"
)
parser.add_argument("--platform", default="offscreen")
parser.add_argument(
    "--transaction",
    choices=["batch", "install", "downgrade", "migrate"],
    help="explicit online trial in a new private home",
)
parser.add_argument(
    "--links", action="store_true", help="test xdg-open in a disposable root with a recording stub"
)
parser.add_argument(
    "--launch", type=Path, help="verified LinkWatch portable fixture in an offline X11 build root"
)
args = parser.parse_args()
if args.alerts:
    assert args.platform == "offscreen" and not (
        args.layout or args.transaction or args.fixtures or args.launch or args.links
    )
if args.uninstall:
    assert __debug__ and args.fixtures and args.platform == "offscreen"
    assert not (args.layout or args.transaction or args.alerts or args.launch or args.links)
    args.offline = True
if args.spectrum:
    assert args.layout or args.alerts or args.uninstall
if args.layout:
    assert __debug__ and args.fixtures and args.platform == "offscreen"
    assert not (args.transaction or args.links or args.launch)
    assert not args.screen
    args.screen = args.layout
    args.offline = args.installed = True
if args.screen:
    assert __debug__ and args.platform == "offscreen"
    width, height = map(int, args.screen.split("x"))
    assert 700 <= width <= 4096 and 600 <= height <= 2560
if args.transaction:
    assert __debug__ and args.fixtures and not args.offline and args.platform == "offscreen"
    args.installed = args.transaction in ("batch", "downgrade", "migrate")
if args.launch:
    assert __debug__ and args.platform == "xcb" and os.environ.get("VERITY_ISOLATED_X11") == "1"
    assert not (args.transaction or args.fixtures or args.links)
if args.links:
    assert __debug__ and os.environ.get("VERITY_ISOLATED_LINKS") == "1"

args.capture.mkdir(parents=True, exist_ok=True)
with tempfile.TemporaryDirectory(prefix="verity-ui-", dir="/tmp") as tmp:
    home = Path(tmp)
    config = home / ".config/org.iruixos.verity"
    config.mkdir(parents=True)
    (config / "settings.json").write_text(
        json.dumps(
            {"interval": 0, "theme": "Spectrum" if args.spectrum else "Dark", "notifications": False}
        )
    )
    env = os.environ.copy()
    for key in (
        "APPDIR",
        "APPIMAGE",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "XDG_STATE_HOME",
    ):
        env.pop(key, None)
    if args.platform == "offscreen":
        if not args.transaction:
            env["VERITY_UI_CHOICES"] = "1"
        env.update(XDG_RUNTIME_DIR=tmp, DBUS_SESSION_BUS_ADDRESS="unix:path=" + tmp + "/no-bus")
    env.update(
        HOME=tmp, QT_QPA_PLATFORM=args.platform, VERITY_UI_CAPTURE=str(args.capture.absolute())
    )
    if args.alerts:
        env["VERITY_UI_ALERTS"] = "1"
        state = home / ".local/state/org.iruixos.verity"
        state.mkdir(parents=True, mode=0o700)
        entries = []
        for app, result in [("LinkWatch", "Failed"), ("Vocum", "Updated"), ("DiskLens", "Installed")]:
            failure = result == "Failed"
            entries.append(
                {
                    "at": 1798502880,
                    "app": app,
                    "before": "Not installed" if result == "Installed" else "1.1.0",
                    "target": "1.1.1",
                    "method": "AppImage · Verity",
                    "instance": f"/home/example/Applications/{app}.AppImage",
                    "observed": None if failure else "1.1.1",
                    "integrity": "Verification stopped" if failure else "Signature and SHA-256 verified",
                    "outcome": result,
                    "message": "Test failure. Original file retained." if failure else "Test entry.",
                    "needs_review": failure,
                }
            )
        (state / "history.json").write_text(json.dumps({"entries": entries, "recorded": 48}))
    if args.screen:
        display = home / "display.json"
        display.write_text(
            json.dumps(
                {
                    "screens": [
                        {"name": "Layout", "width": width, "height": height, "logicalDpi": 96}
                    ]
                }
            )
        )
        env.update(QT_QPA_PLATFORM=f"offscreen:configfile={display}")
        if args.layout:
            env["VERITY_UI_LAYOUT"] = "1"
    if args.launch:
        env.update(
            VERITY_UI_LAUNCH_TEST="1",
            XDG_RUNTIME_DIR=tmp,
            DBUS_SESSION_BUS_ADDRESS="unix:path=" + tmp + "/no-bus",
        )
        images = home / "Applications"
        images.mkdir()
        for i in [1, 2]:
            image = images / f"LinkWatch-{i}.AppImage"
            shutil.copyfile(args.launch, image)
            image.chmod(0o700)
        entry = home / ".local/share/applications/malformed.desktop"
        entry.parent.mkdir(parents=True)
        entry.write_text(f"[Desktop Entry]\nName=LinkWatch\nExec=sh -c 'touch {home}/unexpected'\n")
    if args.links:
        env["VERITY_UI_LINK_TEST"] = "1"
    if args.transaction:
        env["VERITY_UI_TRANSACTION"] = args.transaction
    if args.fixtures:
        records = {}
        for name, sub in (
            ("LinkWatch", "linkwatch-new"),
            ("Vocum", "vocum"),
            ("DiskLens", "disklens"),
        ):
            src = args.fixtures / sub
            data = json.loads((src / "release.json").read_text())
            proof = {
                "raw": (src / "updates-v1.json").read_text(),
                "signature": (src / "updates-v1.json.sig").read_bytes().hex(),
            }
            records[name] = {
                "previews": False,
                "error": "Offline" if args.offline else None,
                "checked": int(time.time()),
                "snapshot": {"release": data, "proof": proof, "blocked": None},
            }
        records["Verity"] = {
            "previews": False,
            "error": "Offline" if args.offline else "No published stable release",
            "checked": 0,
            "snapshot": None,
        }
        cache = home / ".cache/org.iruixos.verity"
        cache.mkdir(parents=True)
        (cache / "github-v1.json").write_text(json.dumps({"records": records}))
        if not args.offline:
            env["VERITY_EXPECT_REVIEW"] = "yes"
        if args.installed:
            path = home / "Applications"
            path.mkdir()
            if args.transaction == "downgrade":
                image = next((args.fixtures / "linkwatch-new").glob("*-x86_64-system-qt.AppImage"))
                updated = path / "LinkWatch.AppImage"
                shutil.copyfile(image, updated)
                updated.chmod(0o750)
            elif args.transaction == "migrate":
                image = next((args.fixtures / "linkwatch-old").glob("*-x86_64.AppImage"))
                previous = path / "LinkWatch.AppImage"
                shutil.copyfile(image, previous)
                previous.chmod(0o700)
                prefs = home / ".config/iruixos-linkwatch/settings.json"
                prefs.parent.mkdir(parents=True)
                prefs.write_text("{}")
            elif args.transaction == "batch":
                image = next((args.fixtures / "linkwatch-old").glob("*-x86_64.AppImage"))
                first, second = (path / f"LinkWatch-{n}.AppImage" for n in ("1", "2"))
                for copy in (first, second):
                    shutil.copyfile(image, copy)
                    copy.chmod(0o750)
                lock = first.open("rb")
                fcntl.flock(lock, fcntl.LOCK_SH)
            else:
                for sub in ["linkwatch-old", "disklens"]:
                    image = (
                        next((args.fixtures / sub).glob("*-x86_64.AppImage"))
                        if sub == "linkwatch-old"
                        else next((args.fixtures / sub).glob("*-x86_64*.AppImage"))
                    )
                    shutil.copyfile(image, path / image.name)
                    (path / image.name).chmod(0o700)
    if args.layout:
        for sub, pattern in (
            ("linkwatch-new", "*-x86_64-system-qt.AppImage"),
            ("vocum-old", "*-x86_64-system-libs.AppImage"),
        ):
            image = next((args.fixtures / sub).glob(pattern))
            shutil.copyfile(image, path / image.name)
            (path / image.name).chmod(0o700)
    if args.uninstall:
        env["VERITY_UI_UNINSTALL"] = "1"
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        from uninstall import prepare

        app, prefs, state, original = prepare(home, Path(os.environ.get("VERITY_PEERS", args.fixtures)))
    subprocess.run(
        [str(args.binary.resolve()), "--compact"],
        env=env,
        check=True,
        timeout=420 if args.transaction else 90 if args.layout else 50,
    )
    if args.uninstall:
        history = json.loads((state / "history.json").read_text())["entries"]
        assert [h["outcome"] for h in history] == ["Restored", "Uninstalled"], history
        assert all(f.read_bytes() == data for f, data in original.items())
        assert app.stat().st_mode & 0o777 == 0o700
        print("PASS offline uninstall and restore, profile and launcher intact")
    if args.alerts:
        saved = json.loads((state / "history.json").read_text())
        assert saved["recorded"] == 48 and not saved["entries"][0]["needs_review"]
        assert [e["outcome"] for e in saved["entries"]] == ["Failed", "Updated", "Installed"]
        print("PASS review persisted without losing history")
    if args.layout:
        saved = json.loads((config / "settings.json").read_text())
        assert saved["time_format"] == "24-hour" and "reduce_motion" not in saved
        assert (saved["tray_scale"], saved["manager_scale"]) == (125, 150)
        if args.spectrum:
            assert saved["theme"] == "Dark" and saved["spectrum"]
            assert saved["spectrum_accent"] == "Purple"
        assert len(list(path.glob("*.AppImage"))) == 4
        print("PASS independent scales persisted and installed files preserved")
    if args.launch:
        assert not (home / "unexpected").exists()
        print(
            "PASS selected signed LinkWatch copy launched, other copy unlocked, unrelated Exec ignored"
        )
    if args.links:
        assert (home / "url.txt").read_text() == "https://iruixos.com\n"
        print("PASS native credit activated the exact website URL using the isolated recorder")
    if args.transaction:
        state = home / ".local/state/org.iruixos.verity"
        history = json.loads((state / "history.json").read_text())["entries"]
        results = [r["outcome"] for r in reversed(history)]
        expected = (
            ["Failed", "Skipped", "Failed", "Updated"]
            if args.installed
            else ["Cancelled", "Installed"]
        )
        if args.transaction == "downgrade":
            expected = ["Downgraded", "Updated"]
        if args.transaction == "migrate":
            expected = ["Installed", "Removed"]
        assert results == expected, (results, [(r["app"], r["message"]) for r in history])
        if args.transaction == "downgrade":
            assert "historical" in history[-1]["integrity"]
            assert updated.stat().st_mode & 0o777 == 0o750
            assert not json.loads((state / "coordination-v1/linkwatch.json").read_text())["holds"]
        elif args.transaction == "migrate":
            updated = home / ".local/share/org.iruixos.verity/apps/linkwatch/LinkWatch.AppImage"
            assert not previous.exists() and prefs.read_text() == "{}"
            (backup,) = (path / ".verity-retired").glob("*.backup")
            assert (
                backup.read_bytes() == image.read_bytes() and backup.stat().st_mode & 0o777 == 0o600
            )
        elif args.installed:
            assert first.read_bytes() == image.read_bytes()
            assert any(f.read_bytes() == image.read_bytes() for f in path.glob(".verity-*"))
            assert second.stat().st_mode & 0o777 == 0o750
            updated = second
            lock.close()
        else:
            updated = home / ".local/share/org.iruixos.verity/apps/linkwatch/LinkWatch.AppImage"
            desktop = home / ".local/share/applications/org.iruixos.verity.linkwatch.desktop"
            subprocess.run(["desktop-file-validate", desktop], check=True)
            assert (
                home / ".local/share/icons/hicolor/scalable/apps/org.iruixos.verity.linkwatch.svg"
            ).is_file()
        new = next((args.fixtures / "linkwatch-new").glob("*-x86_64.AppImage"))
        if args.transaction == "downgrade":
            new = image
        assert (
            hashlib.sha256(updated.read_bytes()).digest()
            == hashlib.sha256(new.read_bytes()).digest()
        )
        assert (
            not (state / "pending-v1.json").exists() and not (state / "download-v1.json").exists()
        )
        print("PASS temporary transaction history and file checks", results)
