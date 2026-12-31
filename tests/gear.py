"""Test the actual Gear Lever handoff without exposing the desktop, bus or home."""

import json
import os
import pwd
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FLATPAK = Path("/var/lib/flatpak")
APP = "it.mijorus.gearlever"
# Match the independently reviewed deployment in linux/gear.rs.
COMMIT = "76f4b07aefffc823b3605f9ce11fb9bb9b8beb36e6082ad390408bc7ec778835"


def test_binary():
    built = subprocess.check_output(
        [
            "cargo",
            "test",
            "--locked",
            "--offline",
            "--release",
            "-p",
            "verity-core",
            "--test",
            "rehearse",
            "--features",
            "gear-tests",
            "--no-run",
            "--message-format=json",
        ],
        cwd=ROOT,
        text=True,
    )
    (binary,) = [
        record["executable"]
        for line in built.splitlines()
        if (record := json.loads(line)).get("executable") and record["target"]["name"] == "rehearse"
    ]
    return binary


def main():
    if not __debug__ or os.getuid() == 0:
        raise SystemExit("Run the fixture as an ordinary user with assertions enabled.")
    if sys.argv[1:] not in ([], ["--uninstall"]):
        raise SystemExit("Expected no option or --uninstall")
    fixtures = Path(os.environ["VERITY_TEST_ARTIFACTS"]).resolve(strict=True)
    active = FLATPAK / "app" / APP / "current" / "active"
    if active.resolve(strict=True).name != COMMIT:
        raise SystemExit(
            "This test requires the reviewed system Flatpak. No installation attempted."
        )
    binary = test_binary()
    user = pwd.getpwuid(os.getuid())
    with tempfile.TemporaryDirectory(prefix="verity-gear-", dir="/tmp") as tmp:
        work = Path(tmp)
        (work / "home").mkdir(mode=0o700)
        (work / "marker").write_text("network isolated\n")
        # Keep system service accounts, including pacman's download user.
        # Only the test user's home is mounted in the namespace.
        accounts = [
            row
            for row in Path("/etc/passwd").read_text().splitlines()
            if int(row.split(":")[2]) < 1000 and int(row.split(":")[2]) != user.pw_uid
        ]
        accounts.append(f"{user.pw_name}:x:{user.pw_uid}:{user.pw_gid}:Test:/home/test:/bin/bash")
        (work / "passwd").write_text("\n".join(accounts) + "\n")
        args = ["bwrap", "--unshare-all", "--new-session", "--die-with-parent", "--clearenv"]
        for source, dest in [
            ("/usr", "/usr"),
            ("/etc", "/etc"),
            (work / "passwd", "/etc/passwd"),
            (FLATPAK, FLATPAK),
            (work / "marker", "/.verity-gear-fixture"),
            (fixtures, "/fixtures"),
            (binary, "/rehearse"),
        ]:
            args.extend(["--ro-bind", source, dest])
        for peer in ("LinkWatch", "DiskLens", "Vocum"):
            args.extend(["--ro-bind", (fixtures / peer).resolve(strict=True), f"/peers/{peer}"])
        if Path("/var/lib/pacman").is_dir():
            args.extend(["--ro-bind", "/var/lib/pacman", "/var/lib/pacman"])
        for name in ("bin", "sbin", "lib", "lib64"):
            if (Path("/") / name).is_symlink():
                args.extend(["--symlink", os.readlink("/" + name), "/" + name])
        args.extend(
            [
                "--dev",
                "/dev",
                "--proc",
                "/proc",
                "--tmpfs",
                "/tmp",
                "--tmpfs",
                "/run",
                "--tmpfs",
                "/var/tmp",
                "--bind",
                work / "home",
                "/home/test",
                "--chdir",
                "/home/test",
                "--setenv",
                "HOME",
                "/home/test",
                "--setenv",
                "USER",
                user.pw_name,
                "--setenv",
                "XDG_RUNTIME_DIR",
                f"/run/user/{user.pw_uid}",
                "--setenv",
                "PATH",
                "/usr/bin:/bin",
                "--setenv",
                "LC_ALL",
                "C.UTF-8",
                "--setenv",
                "VERITY_GEAR_SANDBOX",
                "1",
                "--setenv",
                "VERITY_GEAR_UNINSTALL",
                "1" if "--uninstall" in sys.argv else "0",
                "/bin/bash",
                "-ec",
                """
                test -f /.verity-gear-fixture
                mkdir -pm700 "$XDG_RUNTIME_DIR" "$HOME/.local/share/applications" "$HOME/AppImages" seed
                exec dbus-run-session -- /bin/bash -ec "$1" -- "$2" "$3"
            """,
                "--",
                """
                # Empty fixture only. The CLI's default KEEP renames even a
                # first install to "Name (version)", which cannot be matched
                # by the interactive replacement flow. Production never uses
                # these unattended integration flags.
                test -z "$(ls -A "$HOME/AppImages")"
                test -z "$(ls -A "$HOME/.local/share/applications")"
                for path in /fixtures/linkwatch-new/*system-qt.AppImage \
                            /fixtures/disklens/*.AppImage \
                            /fixtures/vocum-preview/*-x86_64.AppImage; do
                    file="$HOME/seed/$(basename "$path")"
                    cp "$path" "$file"
                    flatpak run --system --unshare=network --commit="$2" "$1" --integrate "$file" --replace --yes
                done
                exec /rehearse gear_lever_round_trips --exact --ignored --nocapture
            """,
                APP,
                COMMIT,
            ]
        )
        subprocess.run(args, check=True, timeout=300)


if __name__ == "__main__":
    main()
