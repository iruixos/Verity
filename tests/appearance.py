"""Private desktop preferences portal. Run using dbus-run-session with the UI test build."""

import json
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import dbus
import dbus.service
from dbus.mainloop.glib import DBusGMainLoop
from gi.repository import GLib

if "DBUS_SESSION_BUS_ADDRESS" not in os.environ or os.getenv("VERITY_ISOLATED_PORTAL") != "1":
    sys.exit("Use a fresh dbus-run-session as described in docs/TESTING.md")
DBusGMainLoop(set_as_default=True)
bus = dbus.SessionBus()
service = "org.freedesktop.portal.Desktop"
api = "org.freedesktop.portal.Settings"
group = "org.freedesktop.appearance"
assert not bus.name_has_owner(service)
owner = dbus.service.BusName(service, bus, do_not_queue=True)


class Portal(dbus.service.Object):
    @dbus.service.method(api, in_signature="ss", out_signature="v")
    def ReadOne(self, ns, key):
        if "--legacy" in sys.argv:
            raise dbus.exceptions.DBusException(
                "ReadOne unavailable", name="org.freedesktop.DBus.Error.UnknownMethod"
            )
        return self.value(ns, key)

    @dbus.service.method(api, in_signature="ss", out_signature="v")
    def Read(self, ns, key):
        if "--legacy" not in sys.argv:
            raise dbus.exceptions.DBusException("Unexpected fallback")
        return dbus.UInt32(self.value(ns, key), variant_level=2)

    def value(self, ns, key):
        if ns == group and key in ("color-scheme", "reduced-motion"):
            return dbus.UInt32(1)
        raise dbus.exceptions.DBusException("Unknown key")

    @dbus.service.signal(api, signature="ssv")
    def SettingChanged(self, ns, key, value):
        pass


portal = Portal(owner, "/org/freedesktop/portal/desktop")
with tempfile.TemporaryDirectory(prefix="verity-portal-", dir="/tmp") as tmp:
    config = Path(tmp) / ".config/org.iruixos.verity"
    config.mkdir(parents=True)
    (config / "settings.json").write_text(json.dumps({"interval": 0, "theme": "System"}))
    env = {
        "DBUS_SESSION_BUS_ADDRESS": os.environ["DBUS_SESSION_BUS_ADDRESS"],
        "HOME": tmp,
        "XDG_RUNTIME_DIR": tmp,
        "PATH": "/usr/bin:/bin",
        "QT_QPA_PLATFORM": "offscreen",
        "VERITY_UI_PORTAL_TEST": "1",
        "VERITY_UI_CAPTURE": tmp,
        "LANG": "C.UTF-8",
        "QT_FORCE_STDERR_LOGGING": "1",
    }
    with tempfile.TemporaryFile(mode="w+") as log:
        proc = subprocess.Popen([sys.argv[1], "--compact"], env=env, stdout=log, stderr=log)
        phase = 0
        try:
            end = time.monotonic() + 18
            while time.monotonic() < end and proc.poll() is None:
                while GLib.MainContext.default().pending():
                    GLib.MainContext.default().iteration(False)
                content = os.pread(log.fileno(), 32768, 0).decode(errors="replace")
                if phase == 0 and "PORTAL initial" in content:
                    portal.SettingChanged(group, "color-scheme", dbus.UInt32(2))
                    portal.SettingChanged(group, "reduced-motion", dbus.UInt32(0))
                    phase = 1
                if phase == 1 and "PORTAL override" in content:
                    portal.SettingChanged(group, "color-scheme", dbus.UInt32(2))
                    portal.SettingChanged(group, "reduced-motion", dbus.UInt32(1))
                    phase = 2
                time.sleep(0.01)
            assert phase == 2 and proc.poll() == 0, os.pread(log.fileno(), 32768, 0)[-900:]
            print(
                "PASS",
                "Read" if "--legacy" in sys.argv else "ReadOne",
                "appearance, reduced motion, live changes and saved override",
            )
        finally:
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=5)
