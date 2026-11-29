#!/usr/bin/env python3
"""Build the branded RustDesk iPhone controller for local testing or TestFlight."""

import argparse
import base64
import json
import os
from pathlib import Path
import platform
import plistlib
import re
import subprocess
import tempfile
from urllib.parse import urlsplit

from build_worker import APPLE_FLUTTER_VERSION, file_hash, generate_bridge, install_apple_dependencies, require_flutter, tool
from checkout import ROOT, SOURCES, checkout


IOS_MINIMUM_VERSION = "15.0"


def load_config(path, mode):
    config = json.loads(path.read_text(encoding="utf-8"))
    fields = ("app_name", "bundle_id", "team_id", "icon_png", "id_server", "api_server", "public_key")
    if not isinstance(config, dict) or any(not isinstance(config.get(key), str) for key in fields):
        raise ValueError("The controller configuration must include " + ", ".join(fields))
    name = config["app_name"]
    if not name.strip() or name.strip() != name or not name.isprintable() or len(name) > 64:
        raise ValueError("app_name must be 1–64 printable characters without surrounding whitespace")
    bundle = config["bundle_id"]
    if not re.fullmatch(r"[A-Za-z][A-Za-z0-9-]*(?:\.[A-Za-z0-9][A-Za-z0-9-]*)+", bundle):
        raise ValueError("bundle_id must use reverse DNS notation")
    if bundle.lower() in ("com.carriez.flutterhbb", "com.carriez.rustdesk"):
        raise ValueError("Use your own iOS bundle identifier")
    team = config["team_id"]
    if (team or mode == "testflight") and not re.fullmatch(r"[A-Z0-9]{10}", team):
        raise ValueError("team_id must contain 10 uppercase letters or digits for a signed build")
    number = config.get("build_number")
    if type(number) is not int or not 1 <= number <= 9999:
        raise ValueError("build_number must be an integer from 1 to 9999")
    id_server = config["id_server"]
    if not re.fullmatch(r"[A-Za-z0-9.\[\]:-]+", id_server):
        raise ValueError("id_server must be a hostname or IP address with an optional port")
    server = urlsplit(f"//{id_server}")
    if not server.hostname or id_server.endswith(":") or server.port == 0:
        raise ValueError("id_server must have a host and use a valid port")
    api_server = config["api_server"]
    api = urlsplit(api_server)
    if (api.scheme != "https" or not api.hostname or api.username is not None or api.port == 0
            or api.path not in ("", "/") or any(char in api_server for char in ("?", "#", "\\"))
            or any(char.isspace() for char in api_server)):
        raise ValueError("api_server must be an HTTPS origin")
    if len(base64.b64decode(config["public_key"], validate=True)) != 32:
        raise ValueError("public_key must be the base64-encoded 32-byte hbbs public key")
    config["api_server"] = api_server.rstrip("/")
    config["icon_png"] = (path.parent / config["icon_png"]).resolve(strict=True)
    return config


def install_branding(icon_path, assets):
    from PIL import Image

    icon_set = assets / "AppIcon.appiconset"
    contents = json.loads((icon_set / "Contents.json").read_text(encoding="utf-8"))
    with Image.open(icon_path, formats=["PNG"]) as image:
        if image.size != (1024, 1024) or image.convert("RGBA").getchannel("A").getextrema() != (255, 255):
            raise ValueError("The iOS app icon must be an opaque 1024 × 1024 PNG")
        icon = image.convert("RGB")
        for entry in contents["images"]:
            width, height = map(float, entry["size"].split("x"))
            scale = int(entry["scale"].removesuffix("x"))
            icon.resize((round(width * scale), round(height * scale)), Image.Resampling.LANCZOS).save(
                icon_set / entry["filename"]
            )
        launch_set = assets / "LaunchImage.imageset"
        contents = json.loads((launch_set / "Contents.json").read_text(encoding="utf-8"))
        for entry in contents["images"]:
            path = launch_set / entry["filename"]
            with Image.open(path, formats=["PNG"]) as placeholder:
                width, height = placeholder.size
            side = min(width, height)
            canvas = Image.new("RGBA", (width, height))
            canvas.paste(icon.resize((side, side), Image.Resampling.LANCZOS),
                         ((width - side) // 2, (height - side) // 2))
            canvas.save(path)


def prepare_project(source, config):
    ios = source / "flutter/ios"
    # The pinned iOS project explicitly links CocoaPods plugin frameworks.
    pubspec = ios.parent / "pubspec.yaml"
    contents, changed = re.subn(
        r"(?m)^flutter:$", "flutter:\n  config:\n    enable-swift-package-manager: false",
        pubspec.read_text(encoding="utf-8"),
    )
    if changed != 1:
        raise RuntimeError("Could not set the iPhone project's CocoaPods integration")
    pubspec.write_text(contents, encoding="utf-8")

    project = ios / "Runner.xcodeproj/project.pbxproj"
    contents = project.read_text(encoding="utf-8")
    for setting, original, value in (
        ("PRODUCT_BUNDLE_IDENTIFIER", "com.carriez.flutterHbb", config["bundle_id"]),
        ("DEVELOPMENT_TEAM", "HZF9JMC8YN", config["team_id"] or '""'),
    ):
        pattern = rf"\b{setting} = {re.escape(original)};"
        contents, changed = re.subn(pattern, f"{setting} = {value};", contents)
        if changed != 3:
            raise RuntimeError(f"Unexpected Xcode configurations for {setting}")
    project.write_text(contents, encoding="utf-8")
    plist = ios / "Runner/Info.plist"
    metadata = plistlib.loads(plist.read_bytes())
    metadata["CFBundleDisplayName"] = config["app_name"]
    metadata["CFBundleName"] = config["app_name"]
    # Use a scheme owned by this bundle so the official app can stay installed for comparison.
    metadata["CFBundleURLTypes"][0]["CFBundleURLName"] = config["bundle_id"]
    metadata["CFBundleURLTypes"][0]["CFBundleURLSchemes"] = [config["bundle_id"].lower()]
    metadata["NSLocalNetworkUsageDescription"] = "Connect to computers on the same network during remote support."
    metadata.pop("ITSAppUsesNonExemptEncryption", None)
    plist.write_bytes(plistlib.dumps(metadata, sort_keys=False))

    # The controller uses neither APNs nor the current Wi-Fi network name.
    entitlements = ios / "Runner/Runner.entitlements"
    signing = plistlib.loads(entitlements.read_bytes())
    signing.pop("aps-environment", None)
    signing.pop("com.apple.developer.networking.wifi-info", None)
    entitlements.write_bytes(plistlib.dumps(signing))
    install_branding(config["icon_png"], ios / "Runner/Assets.xcassets")


def verify_app(app, config, env):
    metadata = plistlib.loads((app / "Info.plist").read_bytes())
    expected = {
        "CFBundleIdentifier": config["bundle_id"],
        "CFBundleDisplayName": config["app_name"],
        "CFBundleShortVersionString": SOURCES["client"]["version"],
        "CFBundleVersion": str(config["build_number"]),
        "DTPlatformName": "iphoneos",
        "MinimumOSVersion": IOS_MINIMUM_VERSION,
    }
    for key, value in expected.items():
        if metadata.get(key) != value:
            raise RuntimeError(f"Unexpected {key} in the iPhone app")
    executable = app / metadata["CFBundleExecutable"]
    if tool("lipo", "-archs", executable, cwd=app.parent, env=env, capture=True).split() != ["arm64"]:
        raise RuntimeError("The iPhone executable must contain only the arm64 architecture")


def only_apple_artifact(directory, pattern):
    matches = list(directory.glob(pattern))
    if len(matches) != 1:
        raise RuntimeError(f"Expected one {pattern} in {directory}, found {len(matches)}")
    return matches[0]


def export_testflight(flutter, staging, config, env, *, allow_provisioning_updates=False):
    provisioning = ("-allowProvisioningUpdates",) if allow_provisioning_updates else ()
    archive = staging / "testflight.xcarchive"
    tool("xcodebuild", *provisioning, "-workspace", "ios/Runner.xcworkspace", "-scheme", "Runner",
         "-configuration", "Release", "-destination", "generic/platform=iOS",
         "-archivePath", archive, "CODE_SIGN_STYLE=Automatic", "archive", cwd=flutter, env=env)
    options = staging / "ExportOptions.plist"
    options.write_bytes(plistlib.dumps({
        "method": "app-store-connect",
        "destination": "export",
        "testFlightInternalTestingOnly": True,
        "signingStyle": "automatic",
        "teamID": config["team_id"],
        "manageAppVersionAndBuildNumber": False,
    }))
    exported = staging / "export"
    tool("xcodebuild", "-exportArchive", *provisioning, "-archivePath", archive, "-exportPath", exported,
         "-exportOptionsPlist", options, cwd=flutter, env=env)
    ipa = only_apple_artifact(exported, "*.ipa")
    payload = staging / "verified"
    tool("ditto", "-x", "-k", ipa, payload, cwd=staging, env=env)
    app = only_apple_artifact(payload / "Payload", "*.app")
    verify_app(app, config, env)
    tool("codesign", "--verify", "--deep", "--strict", app, cwd=staging, env=env)
    details = subprocess.check_output(["codesign", "-dv", str(app)], cwd=staging, env=env,
                                      stderr=subprocess.STDOUT, text=True)
    if f"TeamIdentifier={config['team_id']}" not in details.splitlines():
        raise RuntimeError("The exported iPhone app uses a different signing team")
    return ipa


def build_ios(config, mode, output, *, allow_provisioning_updates=False):
    if platform.system() != "Darwin" or platform.machine() != "arm64":
        raise RuntimeError("Use a native Apple Silicon Mac with Xcode")
    env = os.environ.copy()
    env.pop("MACOSX_DEPLOYMENT_TARGET", None)
    env.pop("IPHONEOS_DEPLOYMENT_TARGET", None)
    env.update({
        "RUSTDESK_IOS_ID_SERVER": config["id_server"],
        "RUSTDESK_IOS_API_SERVER": config["api_server"],
        "RUSTDESK_IOS_PUBLIC_KEY": config["public_key"],
    })
    require_flutter(ROOT, env, APPLE_FLUTTER_VERSION)
    tool("xcrun", "--sdk", "iphoneos", "--show-sdk-version", cwd=ROOT, env=env)

    if output.exists():
        raise FileExistsError(f"Choose a new output directory: {output}")
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".rustdesk-ios-", dir=output.parent) as work:
        staging = Path(work)
        source = staging / "rustdesk"
        checkout("client", source, profile="ios-controller")
        prepare_project(source, config)
        tool("bash", ".github/patches/apply_flutter_3.44_source_patches.sh", cwd=source, env=env)
        # The pinned Xcode project links this exact Rust output directory.
        env["CARGO_TARGET_DIR"] = str(source / "target")
        install_apple_dependencies(source, env, "arm64-ios", IOS_MINIMUM_VERSION)
        generate_bridge(source, env, "flutter/ios/Runner/bridge_generated.h")
        # vcpkg and the bridge generator also build tools for the macOS host.
        env["IPHONEOS_DEPLOYMENT_TARGET"] = IOS_MINIMUM_VERSION
        tool("cargo", "build", "--locked", "--features", "flutter,hwcodec", "--release",
             "--target", "aarch64-apple-ios", "--lib", cwd=source, env=env)

        flutter = source / "flutter"
        version = SOURCES["client"]["version"]
        tool("flutter", "build", "ipa", "--release", "--no-codesign", "--build-name", version,
             "--build-number", config["build_number"], cwd=flutter, env=env)
        archive = only_apple_artifact(flutter / "build/ios/archive", "*.xcarchive")
        verify_app(only_apple_artifact(archive / "Products/Applications", "*.app"), config, env)

        delivery = staging / "delivery"
        delivery.mkdir()
        receipt = {
            "source": SOURCES["client"],
            "patch_sha256": file_hash(ROOT / "patches/ios-controller-common.patch"),
            "icon_sha256": file_hash(config["icon_png"]),
            "flutter": APPLE_FLUTTER_VERSION,
            "bundle_id": config["bundle_id"],
            "build_number": config["build_number"],
        }
        if mode == "unsigned":
            artifact = delivery / "RustDesk-iPhone-unsigned.xcarchive"
            tool("ditto", archive, artifact, cwd=staging, env=env)
        else:
            ipa = export_testflight(flutter, staging, config, env,
                                    allow_provisioning_updates=allow_provisioning_updates)
            artifact = delivery / "RustDesk-iPhone-TestFlight.ipa"
            receipt["ipa_sha256"] = file_hash(ipa)
            tool("ditto", ipa, artifact, cwd=staging, env=env)
            (delivery / "SHA256SUMS").write_text(f'{receipt["ipa_sha256"]}  {artifact.name}\n', encoding="utf-8")
        (delivery / "build.json").write_text(json.dumps(receipt, indent=2) + "\n", encoding="utf-8")
        output.mkdir()
        delivery.rename(output)
    return output / artifact.name


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--config", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True, help="New directory for the build result.")
    parser.add_argument("--mode", choices=("unsigned", "testflight"), default="unsigned")
    parser.add_argument("--allow-provisioning-updates", action="store_true",
                        help="Allow Xcode to create or update Apple signing assets in TestFlight mode.")
    args = parser.parse_args()
    if args.allow_provisioning_updates and args.mode != "testflight":
        parser.error("--allow-provisioning-updates requires --mode testflight")
    try:
        config = load_config(args.config.resolve(strict=True), args.mode)
        artifact = build_ios(config, args.mode, args.output.resolve(),
                             allow_provisioning_updates=args.allow_provisioning_updates)
    except (OSError, ValueError, RuntimeError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"iPhone build failed: {error}\n")
    print(artifact)


if __name__ == "__main__":
    main()
