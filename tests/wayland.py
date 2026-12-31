"""Test production binaries with the real KDE watcher, a test host and AT-SPI."""

import hashlib
import json
import os
import re
import shlex
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import dbus
import gi
from dbus.mainloop.glib import DBusGMainLoop
from dbus.service import BusName

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, GLib

if not __debug__:
    raise RuntimeError("Run the isolated Wayland tests with Python assertions enabled")
assert os.environ["HOME"].startswith("/tmp/verity-kwin-") or (
    os.getenv("VERITY_TEST_RESTART_GEAR") == "1" and os.getenv("VERITY_TEST_RESTART")
    and os.environ["HOME"] == "/home/test" and Path("/.verity-gear-fixture").is_file()
)
assert os.environ["WAYLAND_DISPLAY"] == "verity-test"
DBusGMainLoop(set_as_default=True)
bus = dbus.SessionBus()
watch = "org.kde.StatusNotifierWatcher"
props = "org.freedesktop.DBus.Properties"
service = "org.kde.StatusNotifierHost-" + str(os.getpid())
host = BusName(service, bus)


class Notifications(dbus.service.Object):
    api = "org.freedesktop.Notifications"

    def __init__(self):
        self.owner = BusName(self.api, bus, do_not_queue=True)
        self.received = []
        super().__init__(self.owner, "/org/freedesktop/Notifications")

    @dbus.service.method(api, in_signature="susssasa{sv}i", out_signature="u")
    def Notify(self, app, replace, icon, summary, body, actions, hints, timeout):
        if app == "Verity":
            self.received.append((str(icon), str(summary), str(body), list(actions), dict(hints)))
        return 47

    @dbus.service.method(api, in_signature="", out_signature="as")
    def GetCapabilities(self):
        return ["actions", "body"]

    @dbus.service.signal(api, signature="us")
    def ActionInvoked(self, ident, action):
        pass


class TrayGeometry(dbus.service.Object):
    """A private PlasmaShell fixture. Never execute the received script."""

    def __init__(self):
        self.owner = BusName("org.kde.plasmashell", bus, do_not_queue=True)
        self.answer = "[]"
        self.requests = []
        super().__init__(self.owner, "/PlasmaShell")

    @dbus.service.method("org.kde.PlasmaShell", in_signature="s", out_signature="s")
    def evaluateScript(self, query):
        self.requests.append(str(query))
        return self.answer


geometry = TrayGeometry()
notifications = Notifications()


def call(s, p, i):
    return dbus.Interface(bus.get_object(s, p), i)


def until(f, description, timeout=7):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        while GLib.MainContext.default().pending():
            GLib.MainContext.default().iteration(False)
        r = f()
        if r:
            return r
        time.sleep(0.01)
    raise RuntimeError("Timed out waiting for " + description)


until(lambda: bus.name_has_owner(watch), "KDE watcher")
watcher = call(watch, "/StatusNotifierWatcher", watch)
watcher.RegisterStatusNotifierHost(service)


def items():
    return list(watcher.Get(watch, "RegisteredStatusNotifierItems", dbus_interface=props))


Atspi.init()
desktop = Atspi.get_desktop(0)


def children(parent):
    return [parent.get_child_at_index(i) for i in range(parent.get_child_count())]


def find(parent, target, action=False):
    for w in children(parent):
        if (
            w is not None
            and w.get_name() == target
            and w.get_state_set().contains(Atspi.StateType.VISIBLE)
            and (not action or w.get_n_actions() > 0)
        ):
            return w
        if w is not None and (item := find(w, target, action)) is not None:
            return item


def press(parent, name):
    w = until(lambda: find(parent, name, action=True), name)
    assert w.get_n_actions() > 0, name
    # The primary action is toggle on a check box and press on a button.
    index = 0
    assert w.do_action(index), name
    time.sleep(0.2)


def screens():
    log = re.sub(r"\x1b\[[0-9;]*m", "", Path("screens.log").read_text())
    displays = [
        tuple(map(int, m)) for m in re.findall(r"Geometry: (-?\d+),(-?\d+) (\d+)x(\d+)", log)
    ]
    assert len(displays) == 2, log
    return sorted(displays)


def panels():
    log = Path("kwin.log").read_text(errors="replace")
    return [
        tuple(round(float(v)) for v in m)
        for m in re.findall(r"VERITY_PANEL ([\d.-]+) ([\d.-]+) ([\d.]+) ([\d.]+)", log)
    ]


def foreground_pid():
    log = Path("kwin.log").read_text(errors="replace")
    seen = re.findall(r"VERITY_TEST_FOREGROUND (\d+)", log)
    return int(seen[-1]) if seen else None


def check_reactivation(cmd, pid, env, log):
    # A second client deliberately has "Verity" in its title. A title-only
    # match must not be enough to target it instead of the original manager.
    if not Path("/usr/bin/kdialog").is_file():
        print("SKIP manager focus fixture (kdialog unavailable)", flush=True)
        return
    with subprocess.Popen(
        ["/usr/bin/kdialog", "--title", "Verity test", "--msgbox", "Other window"],
        stdout=log,
        stderr=log,
        env=env,
    ) as other:
        try:
            until(lambda: foreground_pid() == other.pid, "other client active")
            subprocess.run([*cmd, "--manager"], check=True, timeout=10, env=env)
            until(lambda: foreground_pid() == pid, "original Verity manager reactivated")
            assert other.poll() is None
            print("PASS manager reactivated over another Wayland client, same PID", flush=True)
        finally:
            if other.poll() is None:
                other.terminate()
                try:
                    other.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    other.kill()


def run(binary, number):
    with open(f"client-{number}.log", "w") as log:
        run_session(binary, log)


def steady_warning(properties):
    """The ordinary tray image carries the triangle without requesting animation."""
    assert properties["Status"] == "Active"
    assert not properties["AttentionIconName"] and not properties["AttentionIconPixmap"]
    assert not properties["AttentionMovieName"]
    icons = properties["IconPixmap"]
    assert icons
    yellow = bytes.fromhex("ffffda49")
    assert any(w >= 32 for w, _, _ in icons)
    for w, h, data in icons:
        assert w == h and len(data) == 4 * w * h
        # StatusNotifierItem uses big-endian ARGB. Check the yellow badge at
        # several sizes, independently of the tooltip and the notification.
        if w >= 32:
            pixels = bytes(data)
            assert any(pixels[i : i + 4] == yellow for i in range(0, len(pixels), 4))


def notification_mark(hint, spectrum=False):
    width, height, stride, alpha, depth, channels, data = hint
    assert 64 <= width == height <= 128 and alpha and depth == 8 and channels == 4
    assert stride == width * 4 and len(data) == height * stride
    # Notifications use RGBA with straight alpha, unlike the SNI pixmaps.
    rgba = bytes(data)
    pixels = list(zip(rgba[0::4], rgba[1::4], rgba[2::4], rgba[3::4]))
    assert pixels[0][3] == pixels[-1][3] == 0
    opaque = [(r, g, b) for r, g, b, a in pixels if a == 255]
    assert width * height // 8 < len(opaque) < width * height // 2
    if spectrum:
        # Both ends and the purple centre of the iruixos Spectrum mark.
        assert any(b > r + 70 and g > r for r, g, b in opaque)
        assert any(r > 220 and b < 86 for r, g, b in opaque)
        assert any(114 < r < 165 and b > 120 and g < 68 for r, g, b in opaque)
        return
    assert all(r >= 230 for r, g, b in opaque)
    assert any(b > g + 50 for r, g, b in opaque)
    assert any(g > b + 35 for r, g, b in opaque)
    assert any(0 < a < 150 and r > 220 for r, g, b, a in pixels)


def run_session(binary, log):
    initial = items()
    cmd = [binary] + (["--appimage-extract-and-run"] if binary.endswith(".AppImage") else [])
    env = dict(os.environ, QT_LINUX_ACCESSIBILITY_ALWAYS_ON="1")
    started = time.monotonic()
    proc = subprocess.Popen([*cmd, "--background"], stdout=log, stderr=log, env=env)
    try:
        s = until(
            lambda: next((str(v) for v in items() if v not in initial), None), "tray registration"
        )
        elapsed = 1000 * (time.monotonic() - started)
        dest, _, path = s.partition("/")
        item = call(dest, "/" + path, "org.kde.StatusNotifierItem")

        def prop(p):
            return item.Get("org.kde.StatusNotifierItem", p, dbus_interface=props)

        menu = call(dest, prop("Menu"), "com.canonical.dbusmenu")

        def actions():
            return {str(x[1].get("label")): int(x[0]) for x in menu.GetLayout(0, -1, [])[1][2]}

        acts = until(actions, "menu")
        expected = {
            "Open Verity",
            "Open compact panel",
            "Check for updates",
            "Settings",
            "History",
            "Quit Verity",
        }
        assert set(acts).issuperset(expected), acts
        assert not any(action.startswith("Update all") for action in acts)
        assert not prop("ItemIsMenu")
        images = prop("IconPixmap")
        assert images and all(len(data) == 4 * w * h for w, h, data in images)
        assert {w for w, h, _ in images if w == h} >= {16, 22, 32, 48}
        assert prop("Status") == "Active" and not prop("AttentionIconPixmap")
        labels = menu.GetLayout(acts["Pause all checks"], 1, ["label"])[1][2]
        assert len(labels) == 7 and all("label" in row[1] for row in labels)
        # A shell can retain an old menu ID after a check finishes.
        hidden = next(
            (i, data) for i, data in menu.GetGroupProperties([], [])
            if data.get("label") == "Update all (0)"
        )
        assert not hidden[1]["visible"] and not hidden[1]["enabled"]
        menu.Event(hidden[0], "clicked", dbus.String(""), dbus.UInt32(0))

        def select(k):
            menu.Event(acts[k], "clicked", dbus.String(""), dbus.UInt32(0))

        pid = call(
            "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus"
        ).GetConnectionUnixProcessID(dest)
        root = Path("/proc", str(pid))

        def memory():
            a = {
                i.split(":")[0]: int(i.split()[1])
                for i in (root / "smaps_rollup").read_text().splitlines()[1:]
                if "kB" in i
            }
            return a["Rss"], a["Pss"]

        def cpu():
            t = sum(int(x) for x in (root / "stat").read_text().split()[13:15])
            s = sum(
                int(i.split()[1])
                for i in (root / "status").read_text().splitlines()
                if "ctxt_switches" in i
            )
            return t, s

        until(lambda: "Starting" not in str(prop("ToolTip")), "initial tooltip")
        time.sleep(0.42)
        print(
            Path(binary).name,
            "registered in",
            round(elapsed, 2),
            "ms",
            str(prop("ToolTip"))[-76:],
            "hidden KiB RSS/PSS",
            memory(),
            flush=True,
        )
        seconds = float(os.environ.get("VERITY_IDLE_SECONDS", "2.10"))
        assert 1 <= seconds <= 600
        before = cpu()
        time.sleep(seconds)
        print(
            "idle CPU ticks/main switch delta",
            tuple(a - b for a, b in zip(cpu(), before)),
            "over",
            seconds,
            "s, ending KiB RSS/PSS",
            memory(),
            flush=True,
        )

        def app():
            return next(
                (a for a in children(desktop) if a and a.get_name().lower() == "verity"), None
            )

        def exposed():
            if (a := app()) is None:
                return []
            return [
                w for w in children(a) if w and w.get_state_set().contains(Atspi.StateType.VISIBLE)
            ]

        assert not exposed(), "Unexpected visible window on background startup"
        outputs = screens()
        x, y, w, h = outputs[0]
        position = (x + w // 2, y + 20)
        count = len(panels())
        start = time.monotonic()
        item.Activate(*position)
        first = until(exposed, "compact surface")
        print(
            "compact to accessibility",
            round(1000 * (time.monotonic() - start), 2),
            "ms",
            [(w.get_name(), w.get_role_name()) for w in first],
            memory(),
            flush=True,
        )
        assert find(app(), "Open application manager")
        until(lambda: len(panels()) > count, "top placement")
        px, py, pw, ph = panels()[-1]
        assert (
            abs(py - y - 45) <= 1 and abs(px + pw // 2 - position[0]) <= 1 and py + ph <= y + h
        ), (panels(), outputs)
        item.Activate(*position)
        until(lambda: not exposed(), "repeated click")
        # A launcher (including Gear Lever) sends no icon coordinates. Make
        # the active tray deliberately different from the last click and put
        # it on the second output, including with fractional display scales.
        x, y, w, h = outputs[1]
        mid = 2 * w // 3
        geometry.answer = json.dumps(
            [
                [0, 0, 1, 1, "top", 0, 0, 1, 1, "fill", "center", 0, 1],
                [x, y, w, h, "top", mid - 64, 4, 128, 22, "fill", "center", 0, w // 2],
            ]
        )
        before = len(geometry.requests)
        count = len(panels())
        subprocess.run([*cmd, "--compact"], check=True, timeout=8)
        until(lambda: len(geometry.requests) > before, "tray widget request")
        query = geometry.requests[-1]
        assert "org.kde.plasma.systemtray" in query and "screenGeometry" in query
        assert str(Path.home()) not in query
        until(lambda: len(panels()) > count, "launcher panel placement")
        px, py, pw, ph = panels()[-1]
        assert abs(py - y - 35) <= 1 and abs(px + pw // 2 - x - mid) <= 1, (panels(), outputs)
        press(app(), "Dismiss compact panel")
        until(lambda: not exposed(), "after launcher")
        geometry.answer = "malformed"
        count = len(panels())
        select("Open compact panel")
        until(lambda: len(panels()) > count, "malformed tray fallback")
        assert geometry.requests[-1] == query
        assert find(app(), "Open application manager")
        press(app(), "Dismiss compact panel")
        until(lambda: not exposed(), "after fallback")
        geometry.answer = "[]"
        queries = len(geometry.requests)
        print(
            "PASS coordinate-free activation on second screen, malformed reply fallback", flush=True
        )
        count = len(panels())
        t1 = time.monotonic()
        item.Activate(x + w // 2, y + h - 20)
        until(exposed, "reopen")
        assert len(geometry.requests) == queries, "tray clicks must use the host coordinates"
        print(
            "warm activation to accessibility",
            round(1000 * (time.monotonic() - t1), 2),
            "ms",
            flush=True,
        )
        until(lambda: len(panels()) > count, "bottom placement")
        px, py, pw, ph = panels()[-1]
        assert abs(py + ph - y - h + 45) <= 1 and abs(px + pw // 2 - x - w // 2) <= 1 and py >= y, (
            panels(),
            outputs,
        )
        print(
            "PASS tray pixmaps, submenu, disabled action, top and bottom on two KWin outputs",
            panels()[-2:],
            flush=True,
        )
        press(app(), "Open application manager")
        until(lambda: find(app(), "About"), "manager navigation")
        print("manager KiB RSS/PSS", memory(), flush=True)
        check_reactivation(cmd, pid, env, log)
        press(app(), "About")
        credit = until(lambda: find(app(), "by iruixos"), "animated credit")
        assert credit.get_role_name() == "link" and "iruixos.com" in credit.get_description()
        select("Settings")
        until(lambda: find(app(), "Check interval"), "Settings menu action")
        if binary.endswith(".AppImage"):
            base = Path(os.environ["XDG_DATA_HOME"])
            shortcut = base / "applications/org.iruixos.verity.desktop"
            icon = base / "icons/hicolor/scalable/apps/org.iruixos.verity.portable.svg"
            assert not shortcut.exists() and not icon.exists()
            press(app(), "Add Verity shortcut")
            press(app(), "Cancel")
            assert not shortcut.exists() and not icon.exists()
            press(app(), "Add Verity shortcut")
            press(app(), "Add shortcut")
            until(shortcut.is_file, "menu entry")
            assert icon.is_file()
            subprocess.run(["desktop-file-validate", shortcut], check=True)
            shortcuts = [
                shlex.split(line[5:])
                for line in shortcut.read_text().splitlines()
                if line.startswith("Exec=")
            ]
            assert shortcuts == [cmd, [*cmd, "--manager"], [*cmd, "--settings"]], shortcuts
            subprocess.run(shortcuts[1], check=True, timeout=10)
            until(lambda: find(app(), "Rescan local installations"), "manager from launcher")
            subprocess.run(shortcuts[2], check=True, timeout=10)
            until(lambda: find(app(), "Remove Verity shortcut"), "settings from launcher")
            press(app(), "Remove Verity shortcut")
            press(app(), "Remove shortcut")
            until(lambda: not shortcut.exists() and not icon.exists(), "shortcut removal")
            print(
                "PASS shortcut review, cancel, XDG entry, icon, manager, settings and removal",
                flush=True,
            )
        else:
            assert not find(app(), "Add Verity shortcut")
        login = Path(os.environ["XDG_CONFIG_HOME"], "autostart/org.iruixos.verity.desktop")
        assert not login.exists()
        press(app(), "Start at login")
        until(login.is_file, "autostart entry")
        subprocess.run(["desktop-file-validate", login], check=True)
        args = shlex.split(
            next(
                x.removeprefix("Exec=")
                for x in login.read_text().splitlines()
                if x.startswith("Exec=")
            )
        )
        assert args == [*cmd, "--background"], args
        subprocess.run(args, check=True, timeout=10)
        if binary.endswith(".AppImage"):
            assert login.resolve().is_relative_to(Path.home())
            saved = login.read_bytes()
            different = saved.replace(
                os.fsencode(binary), os.fsencode(Path.home() / "Previous Verity.AppImage")
            )
            assert different != saved
            login.write_bytes(different)
            press(app(), "Review login shortcut")
            until(lambda: prop("IconPixmap") != images, "login caution badge")
            steady_warning(item.GetAll("org.kde.StatusNotifierItem", dbus_interface=props))
            press(app(), "Cancel")
            assert login.read_bytes() == different
            dismiss = "Dismiss login notice for this session"
            press(app(), dismiss)
            assert not find(app(), dismiss) and login.read_bytes() == different
            until(lambda: prop("IconPixmap") == images, "caution cleared")
            assert prop("Status") == "Active" and not prop("AttentionIconPixmap")
            press(app(), "Review start at login")
            press(app(), "Confirm login shortcut change")
            until(lambda: login.read_bytes() == saved, "reviewed login target")
            until(lambda: find(app(), "Start at login", action=True), "restored login setting")
            login.write_bytes(different)
            press(app(), "Review start at login")
            press(app(), "Turn off start at login")
            until(lambda: not login.exists(), "reviewed opt-out")
            config = Path(os.environ["XDG_CONFIG_HOME"], "org.iruixos.verity/settings.json")
            assert json.loads(config.read_text())["startup"] is False
            print("PASS login review, cancel, session dismissal, repair and opt-out", flush=True)
            press(app(), "Start at login")
            until(login.is_file, "autostart restored")
        press(app(), "Start at login")
        until(lambda: not login.exists(), "autostart opt-out")
        print("PASS isolated XDG login opt-in, command, second launch and removal", flush=True)
        select("Open compact panel")
        until(lambda: find(app(), "Open application manager"), "compact menu action")
        select("Quit Verity")
        press(app(), "Quit")
        assert proc.wait(6) == 0
        print("PASS KDE watcher, native menu, activation, AT-SPI link, quit", flush=True)
    finally:
        if proc.poll() is None:
            proc.terminate()
        proc.wait(5)


def notification_check(binary):
    # A future self release fixture cannot be installed. Only the temporary
    # session's notifications service is registered. No network requests.
    assert not os.environ.get("DISPLAY")
    cfg = Path(os.environ["XDG_CONFIG_HOME"], "org.iruixos.verity/settings.json")
    cache = Path(os.environ["XDG_CACHE_HOME"], "org.iruixos.verity/github-v1.json")
    cache.parent.mkdir(parents=True, exist_ok=True)
    t = int(time.time())
    spectrum = os.environ.get("VERITY_TEST_SPECTRUM") == "1"
    cfg.write_text(
        json.dumps(
            {
                "theme": "Dark",
                "spectrum": spectrum,
                "interval": 0,
                "notifications": True,
                "apps": {"Verity": {"snooze_until": t + 3}},
            }
        )
    )
    tag = "release-9.0.0"
    fixture = {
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
        "checked": t,
        "error": None,
        "previews": False,
        "snapshot": {"release": fixture, "proof": None, "blocked": None},
    }
    cache.write_text(json.dumps({"records": {"Verity": record}}))
    cmd = [binary] + (["--appimage-extract-and-run"] if binary.endswith(".AppImage") else [])
    env = dict(os.environ, QT_LINUX_ACCESSIBILITY_ALWAYS_ON="1")
    with open("notify.log", "w") as log:
        proc = subprocess.Popen([*cmd, "--background"], stdout=log, stderr=log, env=env)
        try:
            until(lambda: notifications.received, "native notification", timeout=10)
            assert len(notifications.received) == 1
            icon, title, text, actions, hints = notifications.received[0]
            assert not icon and title == "Updates available"
            assert hints["category"] == "software-update.available"
            notification_mark(hints["image-data"], spectrum)
            assert (
                text == "Verity " + tag.removeprefix("release-")
                and actions == ["default", "Open Verity"]
                and hints["desktop-entry"] == "org.iruixos.verity"
            )
            dest, _, path = next(str(i) for i in items()).partition("/")
            interface = "org.kde.StatusNotifierItem"
            item = call(dest, "/" + path, interface)
            props_now = item.GetAll(interface, dbus_interface=props)
            steady_warning(props_now)
            if spectrum:
                icons = props_now["IconPixmap"]
                raw = bytes(max(icons, key=lambda p: p[0])[2])
                pixels = zip(raw[0::4], raw[1::4], raw[2::4], raw[3::4])
                assert any(a == 255 and b > r + 70 and g > r for a, r, g, b in pixels)
                print("PASS Spectrum SNI artwork and matching notification pixels", flush=True)
            assert "needs review" in props_now["ToolTip"][3]
            for _ in range(3):
                time.sleep(0.27)
                current = item.GetAll(interface, dbus_interface=props)
                steady_warning(current)
                assert current["IconPixmap"] == props_now["IconPixmap"]
            assert len(notifications.received) == 1
            print("PASS inline Verity logo and steady review badge with Active status", flush=True)
            notifications.ActionInvoked(47, "default")
            app = until(
                lambda: next(
                    (
                        a
                        for a in children(desktop)
                        if a and a.get_name().lower() == "verity" and find(a, "Applications")
                    ),
                    None,
                ),
                "manager from notification",
            )
            assert find(app, "Review Verity")
            press(app, "Quit Verity")
            press(app, "Quit")
            assert proc.wait(timeout=8) == 0
            print(
                "PASS notification fixture, snooze expiry, default D-Bus action and manager",
                flush=True,
            )
        finally:
            if proc.poll() is None:
                proc.terminate()
            proc.wait(5)


def vocum_check(binary, source):
    """The GUI supervisor and a FUSE runtime need not share a process tree."""
    assert not os.environ.get("DISPLAY")
    # Use the actual portable Beta 16 and its supervisor. Keep the outer
    # file on the log filesystem (choose a Btrfs subvolume for regression
    # testing) and the extracted program under the disposable /tmp.
    catalog = Path(__file__).resolve().parents[1] / "resources/manifests/Vocum.json"
    metadata = (json.loads(entry["raw"]) for entry in json.loads(catalog.read_text()))
    release = next(row for row in metadata if row["tag"] == "beta-1.3.0-16")
    target = next(row for row in release["targets"] if row["edition"] == "x86_64")
    cmd = [binary] + (["--appimage-extract-and-run"] if binary.endswith(".AppImage") else [])
    config = Path(os.environ["XDG_CONFIG_HOME"], "Vocum")
    config.mkdir(exist_ok=True)
    (config / "VocumBeta.conf").write_text("[General]\nminimiseToTray=true\n")
    with (
        tempfile.TemporaryDirectory(dir=Path.cwd()) as work,
        tempfile.TemporaryDirectory() as extracted,
        open("vocum.log", "w") as log,
    ):
        env = dict(os.environ, XDG_DATA_HOME=work, QT_LINUX_ACCESSIBILITY_ALWAYS_ON="1")
        image = Path(work, "org.iruixos.verity/apps/vocum/Vocum.AppImage")
        image.parent.mkdir(parents=True)
        shutil.copyfile(source, image)
        with image.open("rb") as stream:
            if hashlib.file_digest(stream, "sha256").hexdigest() != target["sha256"]:
                raise RuntimeError("Expected the catalogued portable Vocum Beta 16")
        image.chmod(0o700)
        subprocess.run([image, "--appimage-extract"], cwd=extracted, check=True, stdout=log)
        appdir = Path(extracted, ".mount_Vocum.test")
        Path(extracted, "squashfs-root").rename(appdir)
        peer = subprocess.Popen(
            [appdir / "AppRun"], env=dict(env, APPDIR=str(appdir), APPIMAGE=str(image)),
            stdout=log, stderr=log,
        )
        client = None
        try:
            service = "com.iruixos.VocumBeta"
            until(lambda: bus.name_has_owner(service), "Vocum session")
            dbus_api = call("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus")
            pid = int(dbus_api.GetConnectionUnixProcessID(service))
            assert Path(f"/proc/{pid}/exe").samefile(appdir / "usr/bin/vocum")
            until(lambda: foreground_pid() == pid, "Vocum was shown")
            script = Path.cwd() / "close-peer.js"
            script.write_text(
                "for (const w of workspace.windowList()) "
                f"if (w.pid === {pid} && w.normalWindow) w.closeWindow();"
            )
            scripting = call("org.kde.KWin", "/Scripting", "org.kde.kwin.Scripting")
            script_id = scripting.loadScript(str(script))
            call("org.kde.KWin", f"/Scripting/Script{script_id}", "org.kde.kwin.Script").run()
            until(lambda: f"VERITY_TEST_REMOVED {pid}" in Path("kwin.log").read_text(), "hidden to tray")
            assert peer.poll() is None
            client = subprocess.Popen([*cmd, "--compact"], env=env, stdout=log, stderr=log)

            def control(verb):
                for app in children(desktop):
                    if app and app.get_name().lower() == "verity":
                        for window in children(app):
                            if window and find(window, "Open application manager"):
                                button = find(window, verb + " Vocum · AppImage · Verity", action=True)
                                if button:
                                    return button

            show = until(lambda: control("Show"), "Show Vocum in compact panel")
            start = len(Path("kwin.log").read_text())
            assert show.do_action(0)
            until(lambda: f"VERITY_TEST_FOREGROUND {pid}" in Path("kwin.log").read_text()[start:],
                  "original Vocum window reactivated")
            assert int(dbus_api.GetConnectionUnixProcessID(service)) == pid
            with os.fdopen(os.pidfd_open(pid), "rb", buffering=0) as handle:
                if not Path(f"/proc/{pid}/exe").samefile(appdir / "usr/bin/vocum"):
                    raise RuntimeError("Vocum test process identity changed")
                signal.pidfd_send_signal(handle.fileno(), signal.SIGTERM)
            until(lambda: not bus.name_has_owner(service), "Vocum exited")
            if not control("Launch"):
                subprocess.run([*cmd, "--compact"], env=env, check=True, timeout=8)
            launch = until(lambda: control("Launch"), "Launch restored")
            app = launch.get_application()
            press(app, "Quit Verity")
            press(app, "Quit")
            assert client.wait(timeout=8) == 0
            print("PASS external Vocum Beta 16 hidden to tray, Show focused same PID, exit detected")
        finally:
            for process in (client, peer):
                if process and process.poll() is None:
                    process.terminate()
                    process.wait(timeout=5)


if fixture := os.getenv("VERITY_TEST_RESTART"):
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    from restart_wayland import exercise
    exercise(fixture, os.environ.get("VERITY_TEST_SCENARIO", "good"),
             items, children, desktop, find, press, until)
elif fixtures := os.getenv("VERITY_TEST_UNINSTALL"):
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    from uninstall import exercise
    exercise(sys.argv[1], Path(fixtures), items, children, desktop, find, press, until)
elif peer_path := os.getenv("VERITY_TEST_VOCUM"):
    vocum_check(sys.argv[1], Path(peer_path).resolve(strict=True))
else:
    for index, target in enumerate(sys.argv[1:]):
        run(target, index)
    notification_check(sys.argv[1])
