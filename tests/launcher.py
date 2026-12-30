"""Check both launcher forms with desktop-file-utils and the supported launch modes."""

import configparser
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools"))
from stage import ID, portable_entry

sys.path.pop(0)


def check(path, version=None):
    subprocess.run(["desktop-file-validate", str(path)], check=True)
    desktop = configparser.ConfigParser(interpolation=None)
    desktop.optionxform = str
    desktop.read_string(path.read_text(encoding="utf-8"))
    entry = desktop["Desktop Entry"]
    # Version describes a desktop-entry spec. Debian 12's validator doesn't
    # know 1.5. This optional field is unrelated to the application version.
    assert "Version" not in entry
    assert entry["Exec"] == "verity" and entry["Icon"] == ID
    assert entry["Name"] == "Verity" and entry["StartupWMClass"] == "Verity"
    if version is None:
        assert entry["Actions"] == "Manager;Settings;"
        assert desktop["Desktop Action Manager"]["Exec"] == "verity --manager"
        assert desktop["Desktop Action Settings"]["Exec"] == "verity --settings"
        assert "X-AppImage-Version" not in entry
    else:
        assert desktop.sections() == ["Desktop Entry"]
        assert "Actions" not in entry
        assert entry["X-AppImage-Version"] == version


if __name__ == "__main__":
    if not __debug__:
        sys.exit("Launcher checks require Python assertions")
    native = ROOT / "packaging/linux" / (ID + ".desktop")
    check(native)
    release = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["version"]
    with tempfile.TemporaryDirectory() as tmp:
        portable = Path(tmp) / native.name
        portable.write_text(portable_entry(native.read_text(), release), encoding="utf-8")
        check(portable, release)
    print("PASS native desktop actions, portable single command, icon, identity and app version")
