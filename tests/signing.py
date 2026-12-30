#!/usr/bin/env python3
"""Exercise the offline signer using a disposable key and inert data only."""

import hashlib
import json
import secrets
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
import sign_updates as signer

sys.path.pop(0)


class ReleaseCase(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.tmp = Path(work.name)
        for name in ("Cargo.toml", "sign_updates.py"):
            shutil.copyfile(ROOT / name, self.tmp / name)
        self.public = self.tmp / "packaging/updater/public.pem"
        self.public.parent.mkdir(parents=True)
        self.key = self.tmp / "test.key"
        self.password = secrets.token_hex(32).encode() + b"\n"

        def openssl(*args):
            return subprocess.run(
                ["/usr/bin/openssl", *args], input=self.password, capture_output=True, check=True
            ).stdout

        openssl(
            "genpkey", "-algorithm", "Ed25519", "-aes-256-cbc", "-pass", "stdin", "-out", self.key
        )
        self.key.chmod(0o600)
        openssl("pkey", "-in", self.key, "-passin", "stdin", "-pubout", "-out", self.public)
        der = openssl("pkey", "-in", self.public, "-pubin", "-outform", "DER")
        self.pin = hashlib.sha256(der).hexdigest()
        self.out = self.tmp / "release"
        self.image = self.tmp / signer.IMAGE
        self.payload = (
            b"\x7fELF\x02\x01\0\0AI\x02"
            + bytes(7)
            + b"\x3e\0"
            + bytes(4096)
            + signer.marker(dict(signer.identity(), key_sha256=self.pin))
        )
        self.image.write_bytes(self.payload)
        self.base = ["--out", self.out]

    def run_cli(self, action, *args, fail=False):
        program = [sys.executable, "-IB", self.tmp / "sign_updates.py", action, *self.base, *args]
        if action in ("create", "sign-inventory"):
            program.extend(["--key", self.key])
        result = subprocess.run(
            program, check=False, input=self.password, capture_output=True, timeout=15
        )
        self.assertEqual(result.returncode != 0, fail, (action, result.stderr.decode()))
        self.assertNotIn(self.password.strip(), result.stdout + result.stderr)

    def test_sign_verify_and_reject_changes(self):
        self.run_cli("create", self.image)
        self.run_cli("create", self.image, fail=True)
        self.run_cli("verify", self.image)
        self.run_cli("verify", "--tag", "release-9.9.9", self.image, fail=True)
        self.run_cli("verify", self.image, self.image, fail=True)
        self.image.write_bytes(self.payload[:512] + b"changed" + self.payload[519:])
        self.run_cli("verify", self.image, fail=True)
        self.image.write_bytes(self.payload)
        shutil.copyfile(self.image, self.out / self.image.name)
        package = self.out / "placeholder.deb"
        package.write_bytes(b"Inert test data")
        sums = self.out / signer.SUMS
        sums.write_text(
            "".join(f"{signer.digest(p)}  {p.name}\n" for p in sorted(self.out.iterdir()))
        )
        self.run_cli("sign-inventory")
        self.run_cli("verify-inventory")
        self.run_cli("sign-inventory", fail=True)
        package.write_bytes(b"tampered")
        self.run_cli("verify-inventory", fail=True)
        package.write_bytes(b"Inert test data")
        (self.out / "extra").write_bytes(b"unreviewed")
        self.run_cli("verify-inventory", fail=True)
        (self.out / "extra").unlink()
        sums.write_text(sums.read_text() + sums.read_text())
        with self.assertRaises(ValueError):
            signer.inventory(self.out)
        doc = self.out / signer.NAME
        doc.write_text(json.dumps(dict(json.loads(doc.read_bytes()), expires=0)))
        self.run_cli("verify", self.image, fail=True)

    def test_identity_and_key_permissions(self):
        self.image.write_bytes(self.payload[:-1])
        self.run_cli("create", self.image, fail=True)
        self.assertFalse(self.out.exists())
        self.image.write_bytes(self.payload)
        self.key.chmod(0o644)
        self.run_cli("create", self.image, fail=True)
        self.assertFalse((self.out / "updates-v1.json.sig").exists())

    def test_project_public_key(self):
        key = ROOT / "resources/trust/Verity.der"
        self.assertEqual(signer.key_pin(), hashlib.sha256(key.read_bytes()).hexdigest())
        self.assertNotEqual(signer.key_pin(), self.pin)
        self.assertEqual(len({p.read_bytes() for p in key.parent.glob("*.der")}), 4)


if __name__ == "__main__":
    unittest.main()
