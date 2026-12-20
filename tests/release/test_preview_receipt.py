import hashlib
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
import zipfile


class PreviewReceiptTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.commit = "a" * 40
        self.tool = Path(__file__).resolve().parents[2] / "scripts" / "preview_receipt.py"

    def invoke(self, operation, target="windows", commit=None):
        return subprocess.run([
            sys.executable, str(self.tool), operation, target, str(self.root),
            "--commit", commit or self.commit, "--run", "123", "--attempt", "1",
            "--repository", "example/FarPilot",
        ], capture_output=True, text=True)

    def package(self, inner=b"cli"):
        (self.root / "farpilot.exe").write_bytes(b"cli")
        archive = self.root / "managed.zip"
        with zipfile.ZipFile(archive, "w") as z:
            z.writestr("farpilot.exe", inner)
            z.writestr("farpilot-host-runner.exe", b"runner")
        (self.root / "install.ps1").write_text(
            f"$base = 'https://download.example/downloads/{self.commit}'\n"
            f"$expected = '{hashlib.sha256(b'cli').hexdigest()}'\n"
            f"-LocalPackageSha256 '{hashlib.sha256(archive.read_bytes()).hexdigest()}'\n"
        )

    def test_rejects_mixed_build_and_tampering(self):
        self.package()
        self.assertEqual(self.invoke("create").returncode, 0)
        self.assertEqual(self.invoke("verify").returncode, 0)
        self.assertNotEqual(self.invoke("verify", commit="b" * 40).returncode, 0)
        (self.root / "install.ps1").write_text("changed")
        self.assertNotEqual(self.invoke("verify").returncode, 0)

    def test_zip_cli_must_match_portable_copy(self):
        self.package(inner=b"different")
        self.assertNotEqual(self.invoke("create").returncode, 0)

    def test_linux_binary_is_bound_to_the_receipt(self):
        binary = self.root / "farpilot"
        binary.write_bytes(b"gateway")
        self.assertEqual(self.invoke("create", "linux").returncode, 0)
        self.assertEqual(self.invoke("verify", "linux").returncode, 0)
        binary.write_bytes(b"changed")
        self.assertNotEqual(self.invoke("verify", "linux").returncode, 0)
