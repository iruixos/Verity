#!/usr/bin/env python3
"""Black-box XEmbed and trayless tests inside an offline, disposable build root."""

import argparse
import json
import os
import re
import shutil
import subprocess as sp
import tempfile
import time
from contextlib import ExitStack
from pathlib import Path

p = argparse.ArgumentParser(description=__doc__)
p.add_argument("binary", type=Path)
p.add_argument("--edge", choices=["bottom", "left", "right", "top", "none"], default="bottom")
p.add_argument(
    "--fuse", action="store_true", help="Require a real AppImage mount in an isolated guest"
)
p.add_argument(
    "--notification", action="store_true", help="Exercise the Qt XEmbed balloon without a bus"
)
args = p.parse_args()
if args.notification and args.edge == "none":
    p.error("The Qt fallback needs an XEmbed tray.")
assert __debug__ and os.environ.get("VERITY_ISOLATED_X11") == "1", (
    "Run only inside the disposable offline environment"
)
binary = [str(args.binary.absolute())]
if args.fuse:
    assert binary[0].endswith(".AppImage") and Path("/dev/fuse").is_char_device()
elif binary[0].endswith(".AppImage"):
    binary += ["--appimage-extract-and-run"]
edge = args.edge


def call(*command):
    return sp.check_output(command, stderr=sp.DEVNULL, text=True, timeout=10).strip()


def until(fn, what, timeout=18 if args.fuse else 6):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        try:
            result = fn()
            if result:
                return result
        except sp.CalledProcessError:
            pass
        time.sleep(0.04)
    raise RuntimeError("Timed out waiting for " + what)


def windows():
    # Include only viewable surfaces, distinguishing the embedded indicator.
    result = []
    for xid in re.findall(r'(0x[0-9a-f]+) "Verity":', call("xwininfo", "-root", "-tree")):
        info = call("xwininfo", "-id", xid)
        if "Map State: IsViewable" not in info:
            continue
        values = [
            int(re.search(rf"{key}:\s+(-?\d+)", info)[1])
            for key in ("Absolute upper-left X", "Absolute upper-left Y", "Width", "Height")
        ]
        result.append(values)
    return result


def find(kind):
    try:
        for x, y, w, h in windows():
            if (
                kind == "tray"
                and 10 <= w <= 64
                and 10 <= h <= 64
                or kind == "compact"
                and 300 <= w < 580
                and h >= 340
                or kind == "manager"
                and w >= 590
            ):
                return x, y, w, h
    except sp.CalledProcessError:
        pass
    return None


def seed_notification(home):
    # A future release with no assets can trigger a reminder but cannot install.
    now = int(time.time())
    preferences = {
        "theme": "Dark",
        "interval": 0,
        "notifications": True,
        "apps": {"Verity": {"snooze_until": now + 4}},
    }
    tag = "release-9.0.0"
    release = {
        "id": 42,
        "tag_name": tag,
        "name": None,
        "prerelease": False,
        "draft": False,
        "assets": [],
        "html_url": "https://github.com/iruixos/Verity/releases/tag/" + tag,
        "published_at": "2026-12-28T18:00:00Z",
        "body": "Test case",
    }
    record = {
        "checked": now,
        "error": None,
        "previews": False,
        "snapshot": {"release": release, "proof": None, "blocked": None},
    }
    cache = home / ".cache/org.iruixos.verity/github-v1.json"
    cache.parent.mkdir(parents=True, exist_ok=True)
    cache.write_text(json.dumps({"records": {"Verity": record}}))
    (home / ".config/org.iruixos.verity/settings.json").write_text(json.dumps(preferences))


def key(*keys):
    call("xdotool", "key", "--clearmodifiers", *keys)
    time.sleep(0.42 if args.fuse else 0.15)


def stop(p):
    if p.poll() is None:
        p.terminate()
        try:
            p.wait(timeout=3)
        except sp.TimeoutExpired:
            p.kill()
            p.wait()


with tempfile.TemporaryDirectory() as tmp, ExitStack() as cleanup:

    def start(*cmd):
        proc = sp.Popen(cmd, stdout=sp.DEVNULL, stderr=None if args.fuse else sp.DEVNULL)
        cleanup.callback(stop, proc)
        return proc

    home = Path(tmp)
    config = home / ".config/org.iruixos.verity"
    config.mkdir(parents=True)
    (config / "settings.json").write_text('{"theme":"Dark","interval":0,"notifications":false}\n')
    os.environ.update(
        HOME=tmp,
        XDG_CONFIG_HOME=str(home / ".config"),
        XDG_CACHE_HOME=str(home / ".cache"),
        XDG_DATA_HOME=str(home / ".local/share"),
        XDG_STATE_HOME=str(home / ".local/state"),
        XDG_RUNTIME_DIR=tmp,
        DISPLAY=":93",
        QT_QPA_PLATFORM="xcb",
        XDG_SESSION_TYPE="x11",
        DBUS_SESSION_BUS_ADDRESS="unix:path=" + tmp + "/no-bus",
    )
    # On Xorg 26.1 Xvfb's RandR geometry can retain its 1280x1024
    # default while the root is smaller. stalonetray uses the former and
    # would place its icon below the bottom of the clickable screen.
    width, height = (1366, 768) if shutil.which("trayer") else (1280, 1024)
    start("Xvfb", ":93", "-screen", "0", f"{width}x{height}x24", "-noreset", "-nolisten", "tcp")
    until(lambda: call("xwininfo", "-root"), "Xvfb")
    start("openbox")
    if edge != "none" and shutil.which("trayer"):
        start(
            "trayer", "--edge", edge, "--align", "right", "--widthtype", "request", "--height", "38"
        )
    elif edge == "bottom":
        start("stalonetray", "--geometry", "1x1-0-0", "--icon-size", "24")
    elif edge != "none":
        raise RuntimeError("Side and top panels require trayer")
    time.sleep(1.6 if args.fuse else 0.45)
    if args.notification:
        seed_notification(home)
    proc = start(*binary, "--background")
    until(lambda: (home / "org.iruixos.verity").is_socket(), "single-instance server")
    if args.fuse:
        mounts = Path("/proc/self/mountinfo").read_text()
        assert any("/.mount_" in line and " - fuse" in line for line in mounts.splitlines()), (
            "No FUSE mount"
        )
        print("PASS live FUSE mount as UID", os.geteuid(), flush=True)
    time.sleep(1 if args.fuse else 0.35)
    assert not find("manager") and not find("compact")
    if edge != "none":
        x, y, w, h = until(lambda: find("tray"), "tray icon")

        assert 0 <= x <= width - w and 0 <= y <= height - h, (x, y, w, h, width, height)

        if args.notification:
            # No other Verity surface should be visible except the embedded icon.
            def balloon():
                return next((v for v in windows() if 120 < v[2] < 570 and 36 < v[3] < 258), None)

            bx, by, bw, bh = until(balloon, "Qt notification", timeout=18)
            call("xdotool", "mousemove", str(bx + bw // 2), str(by + bh // 2), "click", "1")
            until(lambda: find("manager"), "Applications from Qt notification")
            assert proc.poll() is None
            key("ctrl+w")
            until(lambda: not find("manager") and not balloon(), "dismissed Qt notification")
            print("PASS notification without D-Bus and click to open Applications", flush=True)

        def click(n):
            call("xdotool", "mousemove", str(x + w // 2), str(y + h // 2), "click", str(n))
            time.sleep(0.63 if args.fuse else 0.25)

        click(1)
        rect = until(lambda: find("compact"), "first activation")
        a, b, c, d = rect
        assert 0 <= a <= width - c and 0 <= b <= height - d, rect
        # The final slot touches two edges. Placing the window to the side
        # of a horizontal panel (or vice versa) obscures neighbouring items.
        if shutil.which("trayer"):
            gap = {
                "top": b - (y + h),
                "left": a - (x + w),
                "bottom": y - (b + d),
                "right": x - (a + c),
            }[edge]
            assert 0 < gap <= 10, (edge, gap, rect, (x, y, w, h))
        print(edge, "tray", x, y, w, h, "compact", *rect, flush=True)
        click(1)
        assert not find("compact"), "Repeated activation must dismiss"
        click(1)
        assert find("compact")
        key("Escape")
        assert not find("compact"), "Escape must dismiss"
        click(3)
        key("Down", "Return")
        until(lambda: find("manager"), "Open Verity from the context menu")
    else:
        call(*binary, "--compact")
        until(lambda: find("compact"), "launcher without tray")
        key("Escape")
        assert not find("compact")
        call(*binary, "--manager")
        until(lambda: find("manager"), "manager without tray")
    key("ctrl+w")
    assert not find("manager") and proc.poll() is None
    call(*binary, "--settings")
    until(lambda: find("manager"), "settings from a second invocation")
    key("ctrl+q")
    until(
        lambda: call("xdotool", "search", "--onlyvisible", "--name", "Quit Verity"),
        "quit confirmation",
    )
    key("Tab", "space")
    assert proc.wait(timeout=8) == 0
    print("PASS", edge, "activation, dismissal, manager, single instance, close, settings and quit")
