import contextlib
import io
from pathlib import Path
import plistlib
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import build_ios


class SigningTests(unittest.TestCase):
    def test_archive_and_local_export_only_update_signing_on_opt_in(self):
        for opt_in in (False, True):
            with self.subTest(opt_in=opt_in), tempfile.TemporaryDirectory() as work:
                staging = Path(work)
                config = {"team_id": "TESTTEAM01"}
                export_stopped = subprocess.CalledProcessError(65, "xcodebuild")
                flags = {"allow_provisioning_updates": True} if opt_in else {}
                with patch.object(build_ios, "tool", side_effect=[None, export_stopped]) as tool:
                    with self.assertRaises(subprocess.CalledProcessError):
                        build_ios.export_testflight(staging, staging, config, {}, **flags)

                archive, export = [call.args for call in tool.call_args_list]
                self.assertIn("archive", archive)
                self.assertIn("-exportArchive", export)
                for command in (archive, export):
                    self.assertEqual("-allowProvisioningUpdates" in command, opt_in)
                    self.assertNotIn("-allowProvisioningDeviceRegistration", command)
                options = plistlib.loads((staging / "ExportOptions.plist").read_bytes())
                self.assertEqual(options["destination"], "export")
                self.assertEqual(options["method"], "app-store-connect")
                self.assertTrue(options["testFlightInternalTestingOnly"])

    def test_cli_rejects_provisioning_updates_for_unsigned_build(self):
        args = ["build_ios.py", "--config", __file__, "--output", "unused", "--allow-provisioning-updates"]
        stderr = io.StringIO()
        with patch.object(sys, "argv", args), contextlib.redirect_stderr(stderr):
            with self.assertRaises(SystemExit) as stopped:
                build_ios.main()
        self.assertEqual(stopped.exception.code, 2)
        self.assertIn("requires --mode testflight", stderr.getvalue())

    def test_cli_forwards_explicit_provisioning_opt_in(self):
        args = ["build_ios.py", "--mode", "testflight", "--config", __file__, "--output", "unused",
                "--allow-provisioning-updates"]
        with patch.object(sys, "argv", args), contextlib.redirect_stdout(io.StringIO()):
            with patch.object(build_ios, "load_config", return_value={}), patch.object(build_ios, "build_ios") as build:
                build_ios.main()
        self.assertTrue(build.call_args.kwargs["allow_provisioning_updates"])
