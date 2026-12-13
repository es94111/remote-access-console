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
import struct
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
}
MACOS_MINIMUM_VERSION = "27.2"
APPLE_FLUTTER_VERSION = "3.44.9"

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


def require_flutter(source, env, expected):
    flutter = json.loads(tool("flutter", "--version", "--machine", cwd=source, env=env, capture=True))
    if flutter["frameworkVersion"] != expected:
        raise RuntimeError(f"Flutter {expected} is required, found {flutter['frameworkVersion']}")


def generate_bridge(source, env, header):
    tool("flutter", "pub", "get", cwd=source / "flutter", env=env)
    tool("flutter_rust_bridge_codegen", "--rust-input", "src/flutter_ffi.rs",
         "--dart-output", "flutter/lib/generated_bridge.dart", "--c-output", header,
         cwd=source, env=dict(env, RUST_LOG="info"))
    tool("dart", "run", "build_runner", "build", "--delete-conflicting-outputs", cwd=source / "flutter", env=env)


def install_apple_dependencies(source, env, triplet, minimum_version):
    vcpkg = Path(env.get("VCPKG_ROOT", "")).expanduser().resolve()
    if not env.get("VCPKG_ROOT") or not (vcpkg / "vcpkg").is_file():
        raise RuntimeError("VCPKG_ROOT must point to a bootstrapped vcpkg checkout")
    installed = Path(env.get("VCPKG_INSTALLED_ROOT", vcpkg / f"installed-{triplet}")).expanduser().resolve()
    env.update(VCPKG_ROOT=str(vcpkg), VCPKG_INSTALLED_ROOT=str(installed))

    overlay = source / "res/vcpkg-triplets"
    native_triplet = vcpkg / ("triplets/community" if triplet == "arm64-ios" else "triplets") / f"{triplet}.cmake"
    (overlay / native_triplet.name).write_text(
        native_triplet.read_text(encoding="utf-8") + f'\nset(VCPKG_OSX_DEPLOYMENT_TARGET "{minimum_version}")\n',
        encoding="utf-8",
    )
    tool(vcpkg / "vcpkg", "install", "--triplet", triplet, f"--x-install-root={installed}",
         "--x-wait-for-lock", f"--overlay-triplets={overlay}", cwd=source, env=env)

    # The pinned hwcodec crate always looks for libraries under VCPKG_ROOT/installed.
    native = source / ".native-dependencies"
    native.mkdir()
    (native / "installed").symlink_to(installed, target_is_directory=True)
    env["VCPKG_ROOT"] = str(native)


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
    expected = APPLE_FLUTTER_VERSION if target == "macos-arm64" else "3.24.5"
    require_flutter(source, env, expected)
    if target == "macos-arm64":
        tool("bash", ".github/patches/apply_flutter_3.44_source_patches.sh", cwd=source, env=env)
        set_macos_minimum(source)
        install_apple_dependencies(source, env, "arm64-osx", MACOS_MINIMUM_VERSION)
    generate_bridge(source, env, "flutter/macos/Runner/bridge_generated.h")


def set_macos_minimum(source):
    version = MACOS_MINIMUM_VERSION
    targets = {
        "build.py": [(r"MACOSX_DEPLOYMENT_TARGET=[0-9.]+", f"MACOSX_DEPLOYMENT_TARGET={version}")],
        "Cargo.toml": [(r'osx_minimum_system_version = "[0-9.]+"', f'osx_minimum_system_version = "{version}"')],
        "flutter/macos/Podfile": [
            (r"platform :osx, '[0-9.]+'", f"platform :osx, '{version}'"),
            (
                r"(?m)^    flutter_additional_macos_build_settings\(target\)$"
                r"(?:\n    target.build_configurations.each do \|config\|\n"
                r"      config.build_settings\['MACOSX_DEPLOYMENT_TARGET'\] = '[0-9.]+'\n    end)?",
                "    flutter_additional_macos_build_settings(target)\n"
                "    target.build_configurations.each do |config|\n"
                f"      config.build_settings['MACOSX_DEPLOYMENT_TARGET'] = '{version}'\n"
                "    end",
            ),
        ],
        "flutter/macos/Runner.xcodeproj/project.pbxproj": [
            (r"MACOSX_DEPLOYMENT_TARGET = [0-9.]+;", f"MACOSX_DEPLOYMENT_TARGET = {version};"),
        ],
    }
    for relative, substitutions in targets.items():
        path = source / relative
        contents = path.read_text(encoding="utf-8")
        for pattern, replacement in substitutions:
            contents, changed = re.subn(pattern, replacement, contents)
            if not changed:
                raise RuntimeError(f"No macOS deployment target found in {relative}")
        path.write_text(contents, encoding="utf-8")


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
                name = parts[1]
                if (not name or name.startswith(".") or ".." in name
                        or any(ch in name for ch in "\\/:")):
                    raise ValueError(f"Unsafe printer driver entry: {entry.filename!r}")
                (printer / name).write_bytes(archive.read(entry))
    with zipfile.ZipFile(assets["printer_driver_adapter.zip"]) as archive:
        (release / "printer_driver_adapter.dll").write_bytes(archive.read("printer_driver_adapter.dll"))


def build_macos_app(source, env):
    sdk = tool("xcrun", "--sdk", "macosx", "--show-sdk-version", cwd=source, env=env, capture=True).strip()
    if tuple(map(int, sdk.split("."))) < tuple(map(int, MACOS_MINIMUM_VERSION.split("."))):
        raise RuntimeError(f"macOS SDK {MACOS_MINIMUM_VERSION} or newer is required")
    build_env = dict(env, MACOSX_DEPLOYMENT_TARGET=MACOS_MINIMUM_VERSION, CARGO_TARGET_DIR=str(source / "target"))
    tool(sys.executable, "build.py", "--flutter", "--hwcodec", "--unix-file-copy-paste", cwd=source, env=build_env)
    return source / "flutter/build/macos/Build/Products/Release/RustDesk.app"


def verify_macos_app(app, env):
    plist = app / "Contents/Info.plist"
    metadata = plistlib.loads(plist.read_bytes())
    executable = app / "Contents/MacOS" / metadata["CFBundleExecutable"]
    minimum = MACOS_MINIMUM_VERSION
    if metadata.get("LSMinimumSystemVersion") != minimum:
        raise RuntimeError(f"The Mac app must declare macOS {minimum} in Info.plist")
    engine = app / "Contents/Frameworks/liblibrustdesk.dylib"
    for binary in (executable, executable.with_name("service"), engine):
        arches = tool("lipo", "-archs", binary, cwd=app.parent, env=env, capture=True).split()
        if arches != ["arm64"]:
            raise RuntimeError(f"{binary.name} must contain only the arm64 architecture")
        build = tool("xcrun", "vtool", "-show-build", binary, cwd=app.parent, env=env, capture=True)
        versions = re.findall(r"(?m)^\s*minos\s+(\S+)\s*$", build)
        if (not re.search(r"(?m)^\s*platform\s+MACOS\s*$", build)
                or len(versions) != 1 or versions[0] not in (minimum, f"{minimum}.0")):
            raise RuntimeError(f"{binary.name} must declare macOS {minimum} in its Mach-O build version")
    return metadata


def build_macos(source, app_name, env):
    identity = env.get("RUSTDESK_MACOS_SIGN_IDENTITY", "")
    notary_profile = env.get("RUSTDESK_MACOS_NOTARY_PROFILE", "")
    if not identity.startswith("Developer ID Application:") or not notary_profile:
        raise ValueError("macOS requires a Developer ID Application certificate and notarization profile")
    notary_args = ["--keychain-profile", notary_profile]
    notary_keychain = env.get("RUSTDESK_MACOS_NOTARY_KEYCHAIN")
    if notary_keychain:
        notary_args.extend(("--keychain", notary_keychain))
    app = build_macos_app(source, env)
    metadata = verify_macos_app(app, env)
    metadata["CFBundleDisplayName"] = app_name
    (app / "Contents/Info.plist").write_bytes(plistlib.dumps(metadata, fmt=plistlib.FMT_XML, sort_keys=False))
    tool("bash", ".github/scripts/sign-macos-app.sh", app, identity, "flutter/macos/Runner/Release.entitlements", cwd=source, env=env)
    tool("codesign", "--verify", "--deep", "--strict", app, cwd=source, env=env)
    output = source.parent / "RustDesk.dmg"
    contents = source.parent / "dmg-contents"
    contents.mkdir()
    tool("ditto", app, contents / app.name, cwd=source, env=env)
    tool("create-dmg", "--skip-jenkins", "--volname", app_name, "--app-drop-link", "600", "185",
         output, contents, cwd=source, env=env)
    tool("codesign", "--force", "--timestamp", "--sign", identity, output, cwd=source, env=env)
    result = json.loads(tool("xcrun", "notarytool", "submit", output, "--wait", "--output-format", "json",
                             *notary_args, cwd=source, env=env, capture=True))
    if result.get("status") != "Accepted":
        raise RuntimeError(f"Apple notarization status: {result.get('status')}, submission: {result.get('id')}")
    tool("xcrun", "stapler", "staple", output, cwd=source, env=env)
    tool("xcrun", "stapler", "validate", output, cwd=source, env=env)
    tool("codesign", "--verify", "--strict", output, cwd=source, env=env)
    tool("spctl", "--assess", "--type", "open", "--context", "context:primary-signature", output, cwd=source, env=env)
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
    if target == "macos-arm64":
        receipt["minimum_macos"] = MACOS_MINIMUM_VERSION
    paths = git(source, "ls-files", "--recurse-submodules", "-z").decode("utf-8").split("\0")
    paths.extend(["src/managed.rs", "src/bridge_generated.rs", "src/bridge_generated.io.rs",
                  "flutter/pubspec.lock", "flutter/macos/Runner/bridge_generated.h"])
    if target == "macos-arm64":
        paths.append("res/vcpkg-triplets/arm64-osx.cmake")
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


MAX_LOGO_BASE64_LENGTH = 8 * 1024 * 1024
MAX_LOGO_DIMENSION = 2048
_WINDOWS_RESERVED_NAMES = {"CON", "PRN", "AUX", "NUL"}
_WINDOWS_RESERVED_SUFFIXES = {"1", "2", "3", "4", "5", "6", "7", "8", "9", "¹", "²", "³"}


def _validate_app_name(app_name, target):
    """Mirror api/src/routes/client_builds.rs validate_app_name (:221-244)
    and is_windows_device_name (:507-525)."""
    if not isinstance(app_name, str):
        raise ValueError("app_name must be a string")
    if (not app_name
            or len(app_name.encode("utf-8")) > 96
            or app_name.strip() != app_name
            or not all(ch.isalnum() or ch in " -_." for ch in app_name)
            or not app_name[0].isalnum()
            or app_name.endswith(".")
            or ".." in app_name):
        raise ValueError("app_name may only use letters, digits, spaces, '-', '_' and '.'")
    if target == "windows-x64":
        base = app_name.split(".")[0].rstrip().upper()
        if base in _WINDOWS_RESERVED_NAMES or (
            (base.startswith("COM") or base.startswith("LPT"))
            and base[3:] in _WINDOWS_RESERVED_SUFFIXES
        ):
            raise ValueError("app_name is a Windows reserved device name")


def _png_dimensions(data):
    """Read PNG IHDR dimensions without decoding the image (cf. client_builds.rs
    png_dimensions :247-253). Returns None for non-PNG or oversized images."""
    if len(data) < 24 or not data.startswith(b"\x89PNG\r\n\x1a\n") or data[12:16] != b"IHDR":
        return None
    width, height = struct.unpack(">II", data[16:24])
    if width == 0 or height == 0 or width > MAX_LOGO_DIMENSION or height > MAX_LOGO_DIMENSION:
        return None
    return width, height


def _validate_logo_png(logo):
    """Mirror api/src/routes/client_builds.rs validated_logo_png (:255-276); the
    worker receives the raw base64 payload (server strips the data: prefix)."""
    if not logo:
        return
    if not isinstance(logo, str):
        raise ValueError("logo_png must be a base64 string")
    if len(logo) > MAX_LOGO_BASE64_LENGTH:
        raise ValueError("logo_png exceeds 8 MiB of base64")
    try:
        raw = base64.b64decode(logo, validate=True)
    except ValueError:
        raise ValueError("logo_png is not valid base64") from None
    if _png_dimensions(raw) is None:
        raise ValueError("logo_png must be a PNG of at most 2048 x 2048")


def _validate_id_server(id_server):
    """Mirror client_builds.rs resolve_config :307-321 (tcp:// host[:port], no
    userinfo/path/query/fragment, no whitespace or / \\ @)."""
    if not isinstance(id_server, str):
        raise ValueError("id_server must be a string")
    url = urllib.parse.urlsplit(f"tcp://{id_server}")
    if (not url.hostname or url.username or url.password or url.path
            or url.query or url.fragment
            or any(ch.isspace() or ch in "/\\@" for ch in id_server)):
        raise ValueError("id_server must be a host[:port] without userinfo, path or whitespace")
    # R3-B N-12：urlsplit 不檢查 port 是否為數字（"host:bad" 會通過上方
    # 檢查），存取 .port 時非數字／超範圍會拋 ValueError，一併拒絕。
    try:
        port = url.port
    except ValueError:
        raise ValueError("id_server port must be numeric (1-65535)") from None
    if port is not None and not 1 <= port <= 65535:
        raise ValueError("id_server port must be numeric (1-65535)")


def _validate_api_server(api_server):
    """Mirror client_builds.rs resolve_config :322-335: https origin only, no
    userinfo/path/query/fragment (urlsplit reports an empty path for a bare
    origin, where Rust Url normalises it to "/")."""
    if not isinstance(api_server, str):
        raise ValueError("api_server must be a string")
    url = urllib.parse.urlsplit(api_server)
    if (url.scheme != "https" or not url.hostname or url.username or url.password
            or url.path not in ("", "/") or url.query or url.fragment
            or any(ch.isspace() for ch in api_server)):
        raise ValueError("api_server must be an https:// origin without userinfo, path, query or fragment")
    # R4-01：與 _validate_id_server 一致——urlsplit 不檢查 port 是否為
    # 數字（"https://host:bad" 會通過上方檢查），存取 .port 時非數字／
    # 超範圍會拋 ValueError，一併拒絕。
    try:
        port = url.port
    except ValueError:
        raise ValueError("api_server port must be numeric (1-65535)") from None
    if port is not None and not 1 <= port <= 65535:
        raise ValueError("api_server port must be numeric (1-65535)")


def _validate_public_key(public_key):
    """Mirror client_builds.rs resolve_config :298-305: base64 decoding to
    exactly 32 bytes (Ed25519)."""
    if not isinstance(public_key, str):
        raise ValueError("public_key must be a base64 string")
    try:
        raw = base64.b64decode(public_key, validate=True)
    except ValueError:
        raise ValueError("public_key is not valid base64") from None
    if len(raw) != 32:
        raise ValueError("public_key must decode to 32 bytes (Ed25519)")


def validate_build_config(config, target):
    """Re-validate the server-issued build config before any value reaches
    environment variables, file names or the compiler (B-04). Raises
    ValueError on the first failing field; nothing is compiled afterwards."""
    if not isinstance(config, dict):
        raise ValueError("build config must be an object")
    _validate_app_name(config.get("app_name"), target)
    _validate_id_server(config.get("id_server"))
    _validate_api_server(config.get("api_server"))
    _validate_public_key(config.get("public_key"))
    _validate_logo_png(config.get("logo_png"))


def build(job, target, directory, progress=lambda stage, percent: None):
    config = job["config"]
    validate_build_config(config, target)
    if target == "macos-arm64" and config.get("minimum_macos") != MACOS_MINIMUM_VERSION:
        raise RuntimeError(f"Mac jobs must request minimum macOS {MACOS_MINIMUM_VERSION}")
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
    progress("preparing", 15)
    prepare_client(source, config, target, env)
    progress("building", 30)
    if target == "windows-x64":
        installer = build_windows(source, config["app_name"], env)
    else:
        installer = build_macos(source, config["app_name"], env)
    output = directory / "managed.zip"
    progress("packaging", 88)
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


def report_progress(origin, token, job, stage, percent):
    """Best-effort progress/heartbeat; abort if the job was cancelled (403)."""
    try:
        request(origin, token, f"{job['id']}/progress", data={"stage": stage, "percent": percent},
                lease=job["lease"])
    except urllib.error.HTTPError as error:
        if error.code == 403:
            raise RuntimeError("build job was cancelled or lease expired") from error
    except Exception:
        pass


def run_job(origin, token, job, target):
    try:
        report_progress(origin, token, job, "preparing", 5)
        with tempfile.TemporaryDirectory(prefix="rustdesk-build-") as temporary:
            artifact = build(job, target, Path(temporary),
                             progress=lambda stage, percent: report_progress(origin, token, job, stage, percent))
            sha256 = file_hash(artifact)
            report_progress(origin, token, job, "uploading", 95)
            response = upload_with_retry(origin, token, f"{job['id']}/artifact", job["lease"], artifact, sha256)
            if response["sha256"] != sha256:
                raise RuntimeError("Uploaded artifact checksum did not match")
            print(f"Completed {target} build {job['id']} ({sha256})", flush=True)
    except (OSError, ValueError, KeyError, RuntimeError, subprocess.CalledProcessError) as error:
        print(f"Build {job['id']} failed: {error}", file=sys.stderr, flush=True)
        try:
            request(origin, token, f"{job['id']}/failure",
                    data={"detail": f"{type(error).__name__}: {error}"[:512]},
                    lease=job["lease"])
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
        parser.error("run natively on Windows x64 or macOS Apple Silicon")
    origin = os.environ.get("RUSTDESK_WORKER_URL", "").rstrip("/")
    url = urllib.parse.urlsplit(origin)
    token = os.environ.get("RUSTDESK_BUILD_TOKEN", "")
    if url.scheme != "https" or not url.hostname or url.username or url.path or url.query or url.fragment or len(token) < 32:
        parser.error("configure a private HTTPS RUSTDESK_WORKER_URL and RUSTDESK_BUILD_TOKEN")
    claim = {"platform": target}
    if target == "macos-arm64":
        claim["minimum_macos"] = MACOS_MINIMUM_VERSION
    while True:
        try:
            job = request(origin, token, "claim", data=claim)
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
