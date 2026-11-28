#!/usr/bin/env python3
"""Claim and sign branded installers on a dedicated native build machine."""

import argparse
import base64
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import platform
import plistlib
import re
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
import zipfile

from checkout import ROOT, SOURCES, checkout, git


TARGETS = {
    ("Windows", "amd64"): "windows-x64",
    ("Windows", "x86_64"): "windows-x64",
    ("Darwin", "arm64"): "macos-arm64",
    ("Darwin", "x86_64"): "macos-x64",
}

WINDOWS_ASSETS = {
    "usbmmidd_v2.zip": (
        "https://github.com/rustdesk-org/rdev/releases/download/usbmmidd_v2/usbmmidd_v2.zip",
        "629b51e9944762bae73948171c65d09a79595cf4c771a82ebc003fbba5b24f51",
    ),
    "rustdesk_printer_driver_v4-1.4.zip": (
        "https://github.com/rustdesk/hbb_common/releases/download/driver/rustdesk_printer_driver_v4-1.4.zip",
        "c4cf4d3b48c4d9079b243edc43bb1db03b076282bc259c9f49883e9db20fa8b5",
    ),
    "printer_driver_adapter.zip": (
        "https://github.com/rustdesk/hbb_common/releases/download/driver/printer_driver_adapter.zip",
        "e90e5d52c8807b4c6293c78a52479338715e0bf396b1b34802777b8c452e6781",
    ),
}


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None


def request(origin, token, route, method="POST", data=None, lease=None, length=None, checksum=None):
    headers = {"Authorization": f"Bearer {token}"}
    if isinstance(data, dict):
        headers["Content-Type"] = "application/json"
        data = json.dumps(data).encode()
    if lease:
        headers["X-Build-Lease"] = lease
    if length is not None:
        headers.update({"Content-Type": "application/zip", "Content-Length": str(length)})
    if checksum:
        headers["X-Build-SHA256"] = checksum
    opener = urllib.request.build_opener(NoRedirect())
    req = urllib.request.Request(f"{origin}/api/internal/client-builds/{route}", data, headers, method=method)
    with opener.open(req, timeout=300) as response:
        return None if response.status == 204 else json.load(response)


def tool(*args, cwd, env, capture=False):
    return subprocess.run([str(arg) for arg in args], cwd=cwd, env=env, check=True,
                          text=True, stdout=subprocess.PIPE if capture else None).stdout


def prepare_client(source, config, target, env):
    logo = config["logo_png"]
    if logo:
        from PIL import Image

        icon_file = source.parent / "brand.png"
        icon_file.write_bytes(base64.b64decode(logo, validate=True))
        with Image.open(icon_file, formats=["PNG"]) as image:
            if max(image.size) > 2048:
                raise ValueError("Brand PNG exceeds 2048 × 2048")
            icon = image.convert("RGBA")
            icon.thumbnail((1024, 1024))
            square = Image.new("RGBA", (1024, 1024))
            square.paste(icon, ((1024 - icon.width) // 2, (1024 - icon.height) // 2))
            if target == "windows-x64":
                square.save(source / "flutter/windows/runner/resources/app_icon.ico", sizes=[
                    (16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256),
                ])
                shutil.copyfile(source / "flutter/windows/runner/resources/app_icon.ico", source / "res/icon.ico")
            else:
                square.save(source / "flutter/macos/Runner/AppIcon.icns")
    flutter = json.loads(tool("flutter", "--version", "--machine", cwd=source, env=env, capture=True))
    expected = "3.44.9" if target == "macos-arm64" else "3.24.5"
    if flutter["frameworkVersion"] != expected:
        raise RuntimeError(f"{target} requires Flutter {expected}")
    if target == "macos-arm64":
        tool("bash", ".github/patches/apply_flutter_3.44_source_patches.sh", cwd=source, env=env)
        targets = [
            ("build.py", r"MACOSX_DEPLOYMENT_TARGET=[0-9.]+", "MACOSX_DEPLOYMENT_TARGET=12.3"),
            ("Cargo.toml", r'osx_minimum_system_version = "[0-9.]+"', 'osx_minimum_system_version = "12.3"'),
            ("flutter/macos/Podfile", r"platform :osx, '[0-9.]+'", "platform :osx, '12.3'"),
            ("flutter/macos/Runner.xcodeproj/project.pbxproj", r"MACOSX_DEPLOYMENT_TARGET = [0-9.]+;", "MACOSX_DEPLOYMENT_TARGET = 12.3;"),
        ]
        for relative, pattern, replacement in targets:
            path = source / relative
            path.write_text(re.sub(pattern, replacement, path.read_text(encoding="utf-8")), encoding="utf-8")
    tool("flutter", "pub", "get", cwd=source / "flutter", env=env)
    tool("flutter_rust_bridge_codegen", "--rust-input", "src/flutter_ffi.rs",
         "--dart-output", "flutter/lib/generated_bridge.dart",
         "--c-output", "flutter/macos/Runner/bridge_generated.h", cwd=source, env=env)
    tool("dart", "run", "build_runner", "build", "--delete-conflicting-outputs", cwd=source / "flutter", env=env)


def build_windows(source, app_name, env):
    sign_id = os.environ["RUSTDESK_WINDOWS_SIGN_THUMBPRINT"]
    timestamp = os.environ["RUSTDESK_WINDOWS_SIGN_TIMESTAMP"]
    if not re.fullmatch(r"[0-9a-fA-F]{40}", sign_id) or not timestamp.startswith("https://"):
        raise ValueError("Windows requires an Authenticode certificate and HTTPS timestamp URL")
    tool(sys.executable, "build.py", "--portable", "--flutter", "--skip-portable-pack", "--hwcodec", cwd=source, env=env)
    release = source / "flutter/build/windows/x64/runner/Release"
    executable = release / f"{app_name}.exe"
    if executable.name != "rustdesk.exe" and app_name.lower() != "rustdesk":
        (release / "rustdesk.exe").rename(executable)
    if not executable.is_file():
        raise RuntimeError("Windows build did not produce an executable")
    stage_windows_assets(release, source.parent)

    def sign(path):
        tool("signtool", "sign", "/sha1", sign_id, "/fd", "SHA256", "/tr", timestamp, "/td", "SHA256", path, cwd=source, env=env)
        tool("signtool", "verify", "/pa", "/all", path, cwd=source, env=env)

    sign(executable)
    for name in ("librustdesk.dll", "dylib_virtual_display.dll"):
        sign(release / name)
    msi = source / "res/msi"
    tool(sys.executable, "preprocess.py", "--app-name", app_name, "--conn-type", "incoming",
         "--custom", "-d", release.resolve(), cwd=msi, env=env)
    tool("nuget", "restore", "msi.sln", cwd=msi, env=env)
    tool("msbuild", "msi.sln", "-p:Configuration=Release", "-p:Platform=x64", "/p:TargetVersion=Windows10", cwd=msi, env=env)
    installers = list(msi.glob("Package/bin/*/Release/en-us/Package.msi"))
    if len(installers) != 1:
        raise RuntimeError("WiX did not produce the x64 MSI")
    sign(installers[0])
    return installers[0]


def download_asset(filename, destination):
    url, digest = WINDOWS_ASSETS[filename]
    path = destination / filename
    with urllib.request.urlopen(url, timeout=60) as response, path.open("wb") as asset:
        shutil.copyfileobj(response, asset)
    if file_hash(path) != digest:
        raise RuntimeError(f"Driver asset digest mismatch: {filename}")
    return path


def stage_windows_assets(release, directory):
    assets = {name: download_asset(name, directory) for name in WINDOWS_ASSETS}
    with zipfile.ZipFile(assets["usbmmidd_v2.zip"]) as archive:
        display = release / "usbmmidd_v2"
        (display / "x64").mkdir(parents=True)
        for name in ("License.txt", "idd_instructions.txt", "usbmmidd.cat", "usbmmIdd.inf", "x64/usbmmIdd.dll"):
            (display / name).write_bytes(archive.read(f"usbmmidd_v2/{name}"))
    with zipfile.ZipFile(assets["rustdesk_printer_driver_v4-1.4.zip"]) as archive:
        printer = release / "drivers/RustDeskPrinterDriver"
        printer.mkdir(parents=True)
        for entry in archive.infolist():
            parts = PurePosixPath(entry.filename).parts
            if not entry.is_dir() and len(parts) == 2 and parts[0] == "rustdesk_printer_driver_v4-1.4":
                (printer / parts[1]).write_bytes(archive.read(entry))
    with zipfile.ZipFile(assets["printer_driver_adapter.zip"]) as archive:
        (release / "printer_driver_adapter.dll").write_bytes(archive.read("printer_driver_adapter.dll"))


def build_macos(source, app_name, target, env):
    identity = os.environ["RUSTDESK_MACOS_SIGN_IDENTITY"]
    notary_profile = os.environ["RUSTDESK_MACOS_NOTARY_PROFILE"]
    if not identity.startswith("Developer ID Application:") or not notary_profile:
        raise ValueError("macOS requires a Developer ID Application certificate and notarization profile")
    tool(sys.executable, "build.py", "--flutter", "--hwcodec", "--unix-file-copy-paste", cwd=source, env=env)
    app = source / "flutter/build/macos/Build/Products/Release/RustDesk.app"
    plist = app / "Contents/Info.plist"
    metadata = plistlib.loads(plist.read_bytes())
    executable = app / "Contents/MacOS" / metadata["CFBundleExecutable"]
    architecture = "arm64" if target == "macos-arm64" else "x86_64"
    tool("lipo", "-verify_arch", architecture, executable, cwd=source, env=env)
    metadata["CFBundleDisplayName"] = app_name
    plist.write_bytes(plistlib.dumps(metadata, fmt=plistlib.FMT_XML, sort_keys=False))
    tool("bash", ".github/scripts/sign-macos-app.sh", app, identity, "flutter/macos/Runner/Release.entitlements", cwd=source, env=env)
    tool("codesign", "--verify", "--deep", "--strict", app, cwd=source, env=env)
    output = source.parent / "RustDesk.dmg"
    tool("create-dmg", "--volname", app_name, "--icon", "RustDesk.app", "200", "190",
         "--hide-extension", "RustDesk.app", "--app-drop-link", "600", "185", output, app, cwd=source, env=env)
    tool("codesign", "--force", "--timestamp", "--sign", identity, output, cwd=source, env=env)
    result = json.loads(tool("xcrun", "notarytool", "submit", output, "--wait", "--output-format", "json",
                             "--keychain-profile", notary_profile, cwd=source, env=env, capture=True))
    if result.get("status") != "Accepted":
        raise RuntimeError("Apple notarization rejected the disk image")
    tool("xcrun", "stapler", "staple", output, cwd=source, env=env)
    tool("xcrun", "stapler", "validate", output, cwd=source, env=env)
    tool("codesign", "--verify", "--strict", output, cwd=source, env=env)
    return output


def file_hash(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def package(source, installer, target, job, output):
    config = {key: value for key, value in job["config"].items() if key != "logo_png"}
    installer_name = f"rustdesk-managed-{target}{installer.suffix}"
    receipt = {
        "id": job["id"],
        "platform": target,
        "source": SOURCES["client"],
        "patch_sha256": {name: file_hash(ROOT / "patches" / name) for name in ("client.patch", "client-common.patch")},
        "installer_sha256": file_hash(installer),
        "configuration": config,
    }
    if target == "windows-x64":
        receipt["windows_assets"] = {
            name: {"url": url, "sha256": checksum} for name, (url, checksum) in WINDOWS_ASSETS.items()
        }
    paths = git(source, "ls-files", "--recurse-submodules", "-z").decode("utf-8").split("\0")
    paths.extend(["src/managed.rs", "src/bridge_generated.rs", "src/bridge_generated.io.rs",
                  "flutter/pubspec.lock", "flutter/macos/Runner/bridge_generated.h"])
    paths.extend(str(path.relative_to(source)) for path in (source / "flutter/lib").rglob("*.freezed.dart"))
    paths.extend(str(path.relative_to(source)) for path in (source / "flutter/lib").glob("generated_bridge*.dart"))
    with zipfile.ZipFile(output, "w", compression=zipfile.ZIP_DEFLATED) as archive:
        archive.write(installer, installer_name)
        archive.writestr("SHA256SUMS", f'{receipt["installer_sha256"]}  {installer_name}\n')
        archive.writestr("build.json", json.dumps(receipt, ensure_ascii=False, indent=2))
        archive.write(ROOT / "build_worker.py", "source/build_worker.py")
        archive.write(ROOT / "checkout.py", "source/checkout.py")
        archive.write(ROOT / "sources.json", "source/sources.json")
        if job["config"]["logo_png"]:
            archive.writestr("source/brand.png", base64.b64decode(job["config"]["logo_png"]))
        for name in receipt["patch_sha256"]:
            archive.write(ROOT / "patches" / name, f"source/patches/{name}")
        for relative in sorted(set(paths) - {""}):
            path = source / relative
            if path.is_file():
                archive.write(path, str(PurePosixPath("source", "rustdesk", *Path(relative).parts)))


def build(job, target, directory):
    config = job["config"]
    env = os.environ.copy()
    for key in ("RUSTDESK_BUILD_TOKEN", "RUSTDESK_WORKER_URL"):
        env.pop(key, None)
    env.update({
        "RUSTDESK_MANAGED_APP_NAME": config["app_name"],
        "RUSTDESK_MANAGED_ID_SERVER": config["id_server"],
        "RUSTDESK_MANAGED_API": config["api_server"],
        "RUSTDESK_MANAGED_PUBLIC_KEY": config["public_key"],
    })
    source = directory / "rustdesk"
    checkout("client", source)
    prepare_client(source, config, target, env)
    if target == "windows-x64":
        installer = build_windows(source, config["app_name"], env)
    else:
        installer = build_macos(source, config["app_name"], target, env)
    output = directory / "managed.zip"
    package(source, installer, target, job, output)
    return output


def upload_with_retry(origin, token, route, lease, artifact, checksum):
    for retry in range(3):
        try:
            with artifact.open("rb") as stream:
                return request(origin, token, route, "PUT", stream, lease, artifact.stat().st_size, checksum)
        except OSError:
            try:
                return request(origin, token, route, method="GET", lease=lease)
            except OSError:
                if retry == 2:
                    raise
            time.sleep(2 * (retry + 1))


def run_job(origin, token, job, target):
    try:
        with tempfile.TemporaryDirectory(prefix="rustdesk-build-") as temporary:
            artifact = build(job, target, Path(temporary))
            sha256 = file_hash(artifact)
            response = upload_with_retry(origin, token, f"{job['id']}/artifact", job["lease"], artifact, sha256)
            if response["sha256"] != sha256:
                raise RuntimeError("Uploaded artifact checksum did not match")
            print(f"Completed {target} build {job['id']} ({sha256})", flush=True)
    except (OSError, ValueError, KeyError, RuntimeError, subprocess.CalledProcessError) as error:
        print(f"Build {job['id']} failed: {error}", file=sys.stderr, flush=True)
        try:
            request(origin, token, f"{job['id']}/failure", lease=job["lease"])
        except OSError as report_error:
            print(f"Unable to report failure: {report_error}", file=sys.stderr, flush=True)
        return False
    return True


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--once", action="store_true", help="claim at most one job")
    args = parser.parse_args()
    target = TARGETS.get((platform.system(), platform.machine().lower()))
    if target is None:
        parser.error("run natively on Windows x64, macOS Intel or macOS Apple Silicon")
    origin = os.environ.get("RUSTDESK_WORKER_URL", "").rstrip("/")
    url = urllib.parse.urlsplit(origin)
    token = os.environ.get("RUSTDESK_BUILD_TOKEN", "")
    if url.scheme != "https" or not url.hostname or url.username or url.path or url.query or url.fragment or len(token) < 32:
        parser.error("configure a private HTTPS RUSTDESK_WORKER_URL and RUSTDESK_BUILD_TOKEN")
    while True:
        try:
            job = request(origin, token, "claim", data={"platform": target})
        except OSError as error:
            print(f"Unable to claim build: {error}", file=sys.stderr, flush=True)
            if args.once:
                return 1
            time.sleep(30)
            continue
        if job:
            succeeded = run_job(origin, token, job, target)
            if args.once:
                return 0 if succeeded else 1
        elif args.once:
            return 0
        time.sleep(15)


if __name__ == "__main__":
    sys.exit(main())
