"""Private signed fixture and black-box AT-SPI test for the shipped executable."""
import json
import os
import shutil
import subprocess
from pathlib import Path


def prepare(home, fixtures):
    """Populate only a test profile, never the live desktop."""
    assert __debug__ and home.is_relative_to("/tmp") and home.resolve() == home
    app = home / ".local/share/org.iruixos.verity/apps/linkwatch/LinkWatch.AppImage"
    app.parent.mkdir(parents=True)
    source = fixtures / "LinkWatch/LinkWatch-1.1.2-x86_64-system-qt.AppImage"
    shutil.copyfile(source, app)
    app.chmod(0o700)
    proof = {
        "raw": (source.parent / "updates-v1.json").read_text(),
        "signature": (source.parent / "updates-v1.json.sig").read_bytes().hex(),
    }
    state = home / ".local/state/org.iruixos.verity"
    state.mkdir(parents=True, mode=0o700)
    (state / "receipts-v1.json").write_text(json.dumps({"LinkWatch": [proof]}))
    prefs = home / ".config/iruixos-linkwatch/settings.json"
    prefs.parent.mkdir()
    prefs.write_text("{}")
    launcher = home / ".local/share/applications/org.iruixos.verity.linkwatch.desktop"
    launcher.parent.mkdir()
    launcher.write_text(
        f'[Desktop Entry]\nType=Application\nName=LinkWatch\nExec="{app}"\n'
        "Icon=org.iruixos.verity.linkwatch\nTerminal=false\nCategories=Utility;\n"
        "X-Verity-Managed=true\n"
    )
    icon = home / ".local/share/icons/hicolor/scalable/apps/org.iruixos.verity.linkwatch.svg"
    icon.parent.mkdir(parents=True)
    shutil.copyfile(Path(__file__).resolve().parents[1] / "resources/application-icons/linkwatch.svg", icon)
    original = {f: f.read_bytes() for f in (app, launcher, icon, prefs)}
    return app, prefs, state, original


def exercise(binary, fixtures, items, children, desktop, find, press, until):
    """Exercise the real release with no UI test build or network."""
    from gi.repository import Atspi

    home = Path.home()
    assert str(home).startswith("/tmp/verity-kwin-")
    assert os.environ["WAYLAND_DISPLAY"] == "verity-test"
    assert Path(os.environ["XDG_STATE_HOME"]) == home / ".local/state"
    image, prefs, state, original = prepare(home, fixtures)
    history = state / "history.json"
    command = [binary]
    if binary.endswith(".AppImage"):
        command.append("--appimage-extract-and-run")
    command.append("--manager")

    def application():
        return next((a for a in children(desktop) if a and a.get_name().lower() == "verity"), None)

    def outcome():
        if history.exists():
            return json.loads(history.read_text())["entries"][0]["outcome"]

    def quit_app(app, process):
        press(app, "Quit Verity")
        press(app, "Quit")
        until(lambda: not items() and not application(), "quit and unregister")
        assert process.wait(timeout=10) == 0

    with open("uninstall.log", "wb") as log:
        for phase in ("remove", "restore"):
            proc = subprocess.Popen(
                command, stdout=log, stderr=subprocess.STDOUT,
                env=dict(os.environ, QT_LINUX_ACCESSIBILITY_ALWAYS_ON="1"),
            )
            try:
                app = until(application, "Verity on the private bus", timeout=15)
                # The initial “Starting…” tree is replaced by the inventory.
                until(lambda: find(app, "Not checked yet"), "initial model", timeout=15)
                if phase == "remove":
                    details = "Details for LinkWatch · AppImage · Verity"
                    press(app, details)
                    press(app, "Review uninstall of LinkWatch")
                    keep = until(lambda: find(app, "Keep settings and data", True), "profile")
                    assert keep.get_state_set().contains(Atspi.StateType.CHECKED)
                    confirm = until(lambda: find(app, "Confirm uninstall of LinkWatch"), "confirmation")
                    assert not confirm.get_state_set().contains(Atspi.StateType.ENABLED)
                    press(app, "Cancel uninstall")
                    assert all(p.read_bytes() == data for p, data in original.items())
                    assert not history.exists()
                    press(app, details)
                    press(app, "Review uninstall of LinkWatch")
                    press(app, "I’ve reviewed these files.")
                    press(app, "Confirm uninstall of LinkWatch")
                    until(lambda: outcome() == "Uninstalled", "uninstall", timeout=20)
                    assert prefs.read_bytes() == original[prefs]
                    assert all(not p.exists() for p in original if p != prefs)
                    backup, = (state / "uninstalled").glob("*/LinkWatch.AppImage")
                    assert backup.read_bytes() == original[image]
                    assert backup.stat().st_mode & 0o777 == 0o600
                    press(app, "View history")
                else:
                    press(app, "History")
                    press(app, "Uninstall backups")
                    press(app, "Review restore of LinkWatch")
                    press(app, "I’ve reviewed these files.")
                    press(app, "Confirm restore of LinkWatch")
                    until(lambda: outcome() == "Restored", "restore", timeout=20)
                    assert all(p.read_bytes() == data for p, data in original.items())
                    assert image.stat().st_mode & 0o777 == 0o700 and not backup.exists()
                    press(app, "View history")
                quit_app(app, proc)
                print("PASS packaged LinkWatch", phase, "and quit via AT-SPI", flush=True)
            finally:
                if proc.poll() is None:
                    proc.terminate()
                    proc.wait(timeout=10)
