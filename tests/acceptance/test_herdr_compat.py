import hashlib
import importlib.util
import io
import os
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location("lab", ROOT / "scripts/herdr_compat.py")
lab = importlib.util.module_from_spec(spec)
spec.loader.exec_module(lab)


def client():
    return {
        "version": "0.9.5", "channel": "stable", "protocol": 22,
        "endpoint_protocol_generation": 1, "remote_host_bridge": True,
        "endpoint_capabilities": ["surface_interest", "presentation_effects_fence", "health_check"],
        "remote_bridge_idle_timeout": False, "binary": "private-path",
    }


class CompatibilityTests(unittest.TestCase):
    def test_stable_release_only(self):
        for tag in ("v0.9.5-rc1", "../v0.9.5", "v1.2.3\nrun=1", "v1.2", ""):
            with self.assertRaises(ValueError):
                lab.validate_tag(tag)
        release = {"tag_name": "v0.9.5", "draft": False, "prerelease": True}
        with self.assertRaises(ValueError):
            lab.validate_release(release, "v0.9.5")

    def test_bad_download_is_never_installed(self):
        with tempfile.TemporaryDirectory() as tmp:
            binary = Path(tmp) / "herdr"
            for digest in (None, "sha256:" + "0" * 64):
                with self.assertRaises(ValueError):
                    lab.install(b"test", digest, binary)
                self.assertFalse(binary.exists())
            lab.install(b"test", "sha256:" + hashlib.sha256(b"test").hexdigest(), binary)
            self.assertEqual(binary.read_bytes(), b"test")

    def test_optional_timeout_and_paths_are_not_required_or_exposed(self):
        report = lab.compare(client(), "v0.9.5")
        self.assertEqual(report["missing"], [])
        self.assertNotIn("private-path", str(report))
        self.assertFalse(report["idle_timeout"])
        changed = dict(client(), protocol=23, endpoint_capabilities=["health_check"])
        delta = lab.compare(changed, "v0.9.5")
        self.assertIn("surface_interest", delta["missing"])
        self.assertIn("protocol", delta["missing"])
        self.assertNotIn("idle_timeout", delta["missing"])

    def test_windows_extracts_only_the_cli_after_verification(self):
        data = io.BytesIO()
        with zipfile.ZipFile(data, "w") as archive:
            archive.writestr("herdr.exe", b"test")
            archive.writestr("unrelated.dll", b"unused")
        with tempfile.TemporaryDirectory() as tmp:
            binary = Path(tmp) / "herdr.exe"
            payload = data.getvalue()
            lab.install(payload, "sha256:" + hashlib.sha256(payload).hexdigest(), binary)
            self.assertEqual(list(Path(tmp).iterdir()), [binary])
            self.assertEqual(binary.read_bytes(), b"test")

    def test_no_false_incompatibility_on_invalid_evidence(self):
        for value in ({}, dict(client(), version="0.9.4"), dict(client(), protocol=True)):
            with self.assertRaises(ValueError):
                lab.compare(value, "v0.9.5")
        self.assertEqual(lab.verdict("v0.9.5", {}, "failed"), "inconclusive")
        reports = {os: lab.compare(client(), "v0.9.5") for os in lab.SYSTEMS}
        self.assertEqual(lab.verdict("v0.9.5", reports, "failed"), "inconclusive")
        self.assertEqual(lab.verdict("v0.9.5", reports, "passed"), "passed")
        self.assertEqual(lab.verdict("v0.9.6", reports, "skipped"), "unsupported")
        reports["windows"]["missing"] = ["protocol"]
        self.assertEqual(lab.verdict("v0.9.5", reports, "skipped"), "incompatible")

    def test_schedule_skips_baseline_and_already_reported_tags(self):
        self.assertFalse(lab.should_run("v0.9.5", "schedule", False))
        self.assertFalse(lab.should_run("v0.9.6", "schedule", True))
        self.assertTrue(lab.should_run("v0.9.6", "schedule", False))
        self.assertTrue(lab.should_run("v0.9.5", "workflow_dispatch", True))

    def test_closed_bot_issue_is_not_duplicated(self):
        with patch.object(lab, "gh", return_value=lab.issue_title("v0.9.6") + "\n") as gh:
            lab.notify("v0.9.6")
            gh.assert_called_once()
            self.assertIn("state=all", str(gh.call_args))
            self.assertIn("github-actions", str(gh.call_args))

    def test_new_release_files_one_issue_with_a_run_link(self):
        with patch.dict(os.environ, GITHUB_REPOSITORY="example/lab", GITHUB_RUN_ID="123"), \
                patch.object(lab, "gh", return_value="") as gh:
            lab.notify("v0.9.6")
            self.assertEqual(gh.call_count, 2)
            self.assertEqual(gh.call_args.args[:2], ("issue", "create"))
            self.assertIn("https://github.com/example/lab/actions/runs/123", gh.call_args.args[-1])
