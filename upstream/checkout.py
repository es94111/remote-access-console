#!/usr/bin/env python3
"""Check out RustDesk at the revisions used by the managed deployment."""

import argparse
import json
from pathlib import Path
import subprocess


ROOT = Path(__file__).resolve().parent
SOURCES = json.loads((ROOT / "sources.json").read_text(encoding="utf-8"))


def git(path, *args):
    return subprocess.check_output(
        ["git", "-C", str(path), "-c", "core.autocrlf=false", *args],
    )


def apply_patch(path, patch):
    git(path, "apply", "--check", str(patch))
    git(path, "apply", str(patch))


def checkout(kind, target):
    source = SOURCES[kind]
    target.mkdir(parents=True, exist_ok=False)
    git(target, "init", "-q")
    git(target, "config", "core.autocrlf", "false")
    git(target, "remote", "add", "origin", source["url"])
    git(target, "fetch", "--depth", "1", "origin", source["revision"])
    git(target, "checkout", "--detach", source["revision"])
    git(target, "submodule", "update", "--init", "--recursive", "--depth", "1")
    common = target / "libs" / "hbb_common"
    for directory, expected in [(target, source["revision"]), (common, source["hbb_common"])]:
        if git(directory, "rev-parse", "HEAD").decode().strip() != expected:
            raise RuntimeError(f"Unexpected source revision in {directory}")
    apply_patch(target, ROOT / "patches" / f"{kind}.patch")
    if kind == "client":
        apply_patch(common, ROOT / "patches" / "client-common.patch")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("kind", choices=SOURCES)
    parser.add_argument("destination", type=Path)
    args = parser.parse_args()
    checkout(args.kind, args.destination.resolve())
