"""Exercise the expiry reminder without certificates, private keys, or signing tools."""

from datetime import datetime, timedelta, timezone
from pathlib import Path
import subprocess
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from check_signing_expiry import expiry_status  # noqa: E402

SCRIPT = Path(__file__).resolve().parents[1] / "check_signing_expiry.py"
NOW = datetime(2030, 1, 1, tzinfo=timezone.utc)


class ExpiryReminderTests(unittest.TestCase):
    def run_check(self, *args):
        return subprocess.run([sys.executable, str(SCRIPT), *args], capture_output=True, text=True, check=False)

    def test_warning_window_includes_exact_boundary(self):
        boundary = NOW + timedelta(days=30)
        self.assertEqual(expiry_status(boundary, NOW, 30), "RENEW")
        self.assertEqual(expiry_status(boundary + timedelta(seconds=1), NOW, 30), "OK")

    def test_expiration_includes_exact_not_after(self):
        self.assertEqual(expiry_status(NOW - timedelta(seconds=1), NOW, 30), "EXPIRED")
        self.assertEqual(expiry_status(NOW, NOW, 30), "EXPIRED")
        self.assertEqual(expiry_status(NOW + timedelta(seconds=1), NOW, 30), "RENEW")
        self.assertEqual(expiry_status(NOW + timedelta(seconds=1), NOW, 0), "OK")

    def test_cli_reports_expired_and_healthy_metadata(self):
        now = datetime.now(timezone.utc)
        for days, expected_status, expected_code in ((-1, "EXPIRED", 1), (60, "OK", 0)):
            with self.subTest(days=days):
                expiry = (now + timedelta(days=days)).strftime("%Y-%m-%dT%H:%M:%SZ")
                result = self.run_check(expiry)
                self.assertEqual(result.returncode, expected_code, result.stderr)
                self.assertEqual(result.stdout, f"{expected_status}: NotAfter={expiry}, warning window=30 days\n")

    def test_cli_uses_configured_warning_window(self):
        expiry = (datetime.now(timezone.utc) + timedelta(days=40)).strftime("%Y-%m-%dT%H:%M:%SZ")
        result = self.run_check(expiry, "--warn-days", "45")
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertEqual(result.stdout, f"RENEW: NotAfter={expiry}, warning window=45 days\n")

    def test_cli_rejects_missing_or_invalid_metadata_and_negative_window(self):
        for args in ((), ("2030-01-01T00:00:00",), ("2030-01-01T00:00:00+00:00",),
                     ("2030-02-30T00:00:00Z",), ("2030-01-01T00:00:00Z", "--warn-days", "-1")):
            with self.subTest(args=args):
                result = self.run_check(*args)
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertEqual(result.stdout, "")
                self.assertIn("error:", result.stderr)
