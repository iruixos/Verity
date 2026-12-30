"""Drive an isolated update with real Qt, D-Bus and the AppImage runtime.

Called only by the private session in wayland.sh. No production key or
network connection is required. See docs/TESTING.md.
"""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import time


def companion(routes, folder):
    """Use a real signed LinkWatch pair when running a mixed batch."""
    fixtures = Path(os.environ["VERITY_TEST_ARTIFACTS"])
    current = fixtures / "linkwatch-new"
    raw = (current / "release.json").read_bytes()
    release = json.loads(raw)
    assert release["tag_name"] == "release-1.1.1"
    def write(url, blob):
        (routes / hashlib.sha256(url.encode()).hexdigest()).write_bytes(blob)

    write("https://api.github.com/repos/iruixos/LinkWatch/releases/latest", raw)
    for a in release["assets"]:
        path = current / a["name"]
        if path.parent == current and path.is_file():
            write(a["browser_download_url"], path.read_bytes())
    old = fixtures / "linkwatch-old/LinkWatch-1.1.0-x86_64.AppImage"
    selected = folder / "LinkWatch.AppImage"
    shutil.copyfile(old, selected)
    selected.chmod(0o755)
    return selected, current / "LinkWatch-1.1.1-x86_64.AppImage"


def exercise(parent, scenario, items, children, desktop, find, press, until):
    import restart_fixture as data
    if not __debug__ or scenario not in {
        "good", "crash", "probe", "corrupt", "withdrawn", "choices", "batch", "mixed", "blocked",
    }:
        raise ValueError("Use a known restart test scenario with assertions enabled.")
    home = Path.home()
    assert os.environ["WAYLAND_DISPLAY"] == "verity-test"
    fixture = Path(parent).resolve(strict=True)
    gear = os.environ.get("VERITY_TEST_RESTART_GEAR") == "1"
    if gear:
        assert Path("/.verity-gear-fixture").is_file() and home == Path("/home/test")
        from gear import APP, COMMIT
        assert subprocess.check_output(
            ["flatpak", "info", "--system", "--show-commit", APP], text=True, timeout=10
        ).strip() == COMMIT
    else:
        assert str(home).startswith("/tmp/verity-kwin-")
        assert os.environ["XDG_RUNTIME_DIR"].startswith("/tmp/verity-kwin-")
    routes = home / "test-feed"
    failure = scenario in ("crash", "probe", "corrupt", "withdrawn", "choices")
    data.route(fixture, scenario if scenario in ("crash", "probe") else "good", routes)
    folder = home / ("AppImages" if gear else "Applications")
    folder.mkdir(mode=0o700)
    original = next((fixture / "old").glob("*.AppImage"))
    target = next((fixture / "good").glob("*.AppImage"))
    (home / ".local/share/applications").mkdir(parents=True, exist_ok=True)
    if gear:
        seed = home / original.name
        shutil.copy2(original, seed)
        subprocess.run(["flatpak", "run", "--system", "--unshare=network",
                        "it.mijorus.gearlever", "--integrate", seed, "--replace", "--yes"],
                       check=True, timeout=40)
        exe = next(folder.glob("*.appimage"))
        print("Disposable Gear Lever integration", exe, flush=True)
    else:
        exe = folder / "Verity test.AppImage"
        shutil.copy2(original, exe)
    old = data.digest(original)
    original_id = exe.stat().st_ino
    mixed = scenario in ("mixed", "blocked")
    if mixed:
        peer, peer_target = companion(routes, folder)
        if scenario == "blocked":
            import fcntl
            hold = peer.open("rb")
            fcntl.flock(hold, fcntl.LOCK_EX | fcntl.LOCK_NB)
    assert data.digest(exe) == old
    env = dict(os.environ, QT_LINUX_ACCESSIBILITY_ALWAYS_ON="1", VERITY_FIXTURE=str(routes))
    if gear:
        env["DESKTOPINTEGRATION"] = "1"
    config = home / ".config/org.iruixos.verity/settings.json"
    config.write_text(json.dumps(dict(theme="Dark", interval=0, notifications=False,
                                       time_format="24-hour", manager_scale=100)))
    cfg = config.read_bytes()
    state = home / ".local/state/org.iruixos.verity"
    history = state / "history.json"
    env["QT_FORCE_STDERR_LOGGING"] = "1"

    def app():
        return next((a for a in children(desktop) if a and a.get_name().lower() == "verity"), None)

    def entry():
        if history.exists():
            return json.loads(history.read_bytes())["entries"][0]

    def names(a):
        for w in children(a):
            if w:
                yield w.get_name()
                yield from names(w)

    def close():
        a = until(app, "manager", timeout=15)
        press(a, "Quit Verity")
        press(a, "Quit")
        until(lambda: not items(), "no active tray")
    started = time.monotonic()
    with open("test-app.log", "wb") as log:
        proc = subprocess.Popen([exe, "--appimage-extract-and-run", "--manager"], env=env,
                                stdout=log, stderr=log)
        try:
            first = until(app, "Verity started", timeout=15)
            until(lambda: find(first, "Not checked yet"), "initial model", 12)
            time.sleep(0.3)
            press(first, "Check now")
            until(lambda: find(first, "Review all eligible updates", True), "verified self-update", 20)
            press(first, "Review Verity")
            until(lambda: find(first, "Update and restart Verity", True), "restart approval")
            press(first, "Cancel review")
            assert proc.poll() is None and data.digest(exe) == old and not history.exists()
            press(first, "Review all eligible updates" if scenario == "batch" or mixed else "Review Verity")
            until(lambda: find(first, "Update and restart Verity", True), "restart approval")
            if mixed:
                assert find(first, "Continue with remaining updates after a failure")
            initial_tray = items()
            if scenario == "corrupt":
                release = json.loads((fixture / "good.json").read_bytes())
                url = next(a["browser_download_url"] for a in release["assets"]
                           if a["name"].endswith(".AppImage"))
                with (routes / hashlib.sha256(url.encode()).hexdigest()).open("r+b") as out:
                    out.write(b"X")
            if scenario == "withdrawn":
                (routes / hashlib.sha256((data.API + "/latest").encode()).hexdigest()).unlink()
            if scenario == "choices":
                config.write_text(json.dumps(dict(interval=0, apps={"Verity": {"previews": True}})))
                cfg = config.read_bytes()
            press(first, "Update and restart Verity")
            result = until(lambda: (e if (e := entry()) and e["app"] == "Verity" else None),
                           "installation history", timeout=100 if gear else 55)
            if mixed:
                entries = json.loads(history.read_bytes())["entries"]
                assert [e["app"] for e in entries[:2]] == ["Verity", "LinkWatch"]
                if scenario == "blocked":
                    assert entries[0]["outcome"] == "Skipped" and entries[1]["outcome"] == "Failed"
                    assert proc.poll() is None and items() == initial_tray and data.digest(exe) == old
                    hold.close()
                    press(first, "Done")
                    close()
                    print("PASS restart skipped on earlier failure", flush=True)
                    return
                assert entries[1]["outcome"] == "Updated" and data.digest(peer) == data.digest(peer_target)
                print("PASS mixed batch, LinkWatch verified before Verity", flush=True)
            print(scenario, result, flush=True)
            assert result["app"] == "Verity" and result["before"] == data.OLD and result["target"] == data.NEW
            assert result["outcome"] == ("Failed" if failure else "Updated")
            if scenario in ("probe", "corrupt", "withdrawn", "choices"):
                assert proc.poll() is None and items() == initial_tray
                assert exe.stat().st_ino == original_id and data.digest(exe) == old
                assert not list(folder.glob(".verity-*"))
                assert not (state / "download-v1.json").exists()
                assert not list(state.glob("restart-v1-*"))
            else:
                assert proc.wait(timeout=8) == 0
                until(lambda: len(items()) == 1 and items() != initial_tray, "one new tray", 18)
                version = data.OLD if failure else data.NEW
                until(lambda: app() and find(app(), "Verity " + version), "reopened version " + version, 15)
                expected = old if failure else data.digest(target)
                assert data.digest(exe) == expected and result["observed"] == version
                saved = json.loads(next(state.glob("restart-v1-*.json")).read_bytes())
                assert saved["pending"] is None
                if failure:
                    until(lambda: find(app(), "The update could not finish. Verity " + data.OLD +
                                       " reopened. See History for details."), "recovery banner")
                    assert saved["failed"] == data.digest(next((fixture / "crash").glob("*.AppImage")))
                    assert not find(app(), "Review all eligible updates", True)
                else:
                    assert saved["highest"][1] == expected and saved["backup"]["hash"] == old
                    backup = (state / "gear-lever" / f"verity-{old}.AppImage" if gear
                              else exe.parent / saved["backup"]["name"])
                    assert data.digest(backup) == old and backup.stat().st_mode & 0o7777 == 0o600
                assert not (state / "download-v1.json").exists()
                assert config.read_bytes() == cfg
                close()
            print("PASS restart", scenario, "Gear Lever" if gear else "standalone",
                  round(time.monotonic() - started, 2), "s", flush=True)
        except BaseException:
            if app():
                print(list(names(app()))[:90], flush=True)
            print("Application output", Path("test-app.log").read_text()[-2500:], flush=True)
            print("Files", list(folder.glob("*")), list(state.glob("*")), flush=True)
            if history.exists():
                print(history.read_text()[:1400], flush=True)
            raise
        finally:
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=10)
