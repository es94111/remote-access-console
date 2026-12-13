"""Validator tests for the build worker / checkout helpers (review3-B N-12).

Covers ``validate_build_config`` (build_worker.py, B-04) and
``_validate_source_url`` / ``_validate_revision`` (checkout.py, B-10/B-11).
Run from the repo root, e.g.::

    python3 -m unittest discover -s upstream/tests -v
"""

import base64
import struct
import sys
import unittest
import zlib
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import build_worker  # noqa: E402
import checkout  # noqa: E402


def _tiny_png_base64() -> str:
    """A minimal valid 1x1 PNG (IHDR only, no IDAT needed for validation)."""
    ihdr_data = struct.pack(">IIBBBBB", 1, 1, 8, 2, 0, 0, 0)
    ihdr = struct.pack(">I", len(ihdr_data)) + b"IHDR" + ihdr_data
    ihdr += struct.pack(">I", zlib.crc32(b"IHDR" + ihdr_data) & 0xFFFFFFFF)
    raw = b"\x89PNG\r\n\x1a\n" + ihdr
    return base64.b64encode(raw).decode("ascii")


def _valid_config() -> dict:
    return {
        "app_name": "RustDesk Managed",
        "id_server": "id.example.com:21116",
        "api_server": "https://api.example.com",
        "public_key": base64.b64encode(bytes(range(32))).decode("ascii"),
        "logo_png": None,
    }


class ValidateBuildConfigTests(unittest.TestCase):
    def test_valid_config_passes(self):
        build_worker.validate_build_config(_valid_config(), "windows-x64")
        build_worker.validate_build_config(_valid_config(), "macos-arm64-27.2")

    def test_valid_config_with_logo_passes(self):
        config = _valid_config()
        config["logo_png"] = _tiny_png_base64()
        build_worker.validate_build_config(config, "windows-x64")

    def test_non_object_config_rejected(self):
        for bad in (None, "x", [], 42):
            with self.subTest(bad=bad):
                with self.assertRaises(ValueError):
                    build_worker.validate_build_config(bad, "windows-x64")

    def test_bad_app_name_rejected(self):
        for bad in ("", " leading", "trailing ", "bad/name", "CON", "a..b", "x" * 97):
            with self.subTest(bad=bad):
                config = _valid_config()
                config["app_name"] = bad
                with self.assertRaises(ValueError):
                    build_worker.validate_build_config(config, "windows-x64")

    def test_bad_id_server_rejected(self):
        for bad in ("", "id.example.com/path", "user@id.example.com", "id.example.com:bad",
                    "id.example.com:0", "id.example.com:99999"):
            with self.subTest(bad=bad):
                config = _valid_config()
                config["id_server"] = bad
                with self.assertRaises(ValueError):
                    build_worker.validate_build_config(config, "windows-x64")

    def test_bad_api_server_rejected(self):
        for bad in (
            "http://api.example.com",
            "https://api.example.com/path",
            "https://user@api.example.com",
            "https://api.example.com?x=1",
            "https://api.example.com:bad",
            "https://api.example.com:0",
            "https://api.example.com:99999",
        ):
            with self.subTest(bad=bad):
                config = _valid_config()
                config["api_server"] = bad
                with self.assertRaises(ValueError):
                    build_worker.validate_build_config(config, "windows-x64")

    def test_bad_public_key_rejected(self):
        for bad in ("not-base64!!", base64.b64encode(b"short").decode("ascii"), None):
            with self.subTest(bad=bad):
                config = _valid_config()
                config["public_key"] = bad
                with self.assertRaises(ValueError):
                    build_worker.validate_build_config(config, "windows-x64")

    def test_bad_logo_rejected(self):
        for bad in ("not-base64!!", base64.b64encode(b"not a png").decode("ascii")):
            with self.subTest(bad=bad):
                config = _valid_config()
                config["logo_png"] = bad
                with self.assertRaises(ValueError):
                    build_worker.validate_build_config(config, "windows-x64")


class ValidateSourceUrlTests(unittest.TestCase):
    def test_valid_github_url_passes(self):
        checkout._validate_source_url("https://github.com/rustdesk/rustdesk")
        checkout._validate_source_url("https://github.com/rustdesk/hbb_common")

    def test_non_github_url_rejected(self):
        for bad in (
            "http://github.com/rustdesk/rustdesk",
            "https://github.com.evil.com/rustdesk/rustdesk",
            "https://evil.com/github.com/rustdesk",
            "https://gitlab.com/rustdesk/rustdesk",
            "--upload-pack=touch /tmp/pwned",
            "",
            None,
            42,
        ):
            with self.subTest(bad=bad):
                with self.assertRaises(ValueError):
                    checkout._validate_source_url(bad)

    def test_valid_revision_passes(self):
        checkout._validate_revision("a" * 40)
        checkout._validate_revision("0123456789abcdef" * 2 + "01234567")

    def test_bad_revision_rejected(self):
        for bad in (
            "abc",
            "a" * 39,
            "A" * 40,
            "--upload-pack=touch /tmp/pwned",
            "g" * 40,
            "",
            None,
        ):
            with self.subTest(bad=bad):
                with self.assertRaises(ValueError):
                    checkout._validate_revision(bad)


if __name__ == "__main__":
    unittest.main()
