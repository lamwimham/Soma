#!/usr/bin/env python3
"""Check that the package release version is consistent across the workspace and Tauri host."""

from __future__ import annotations

import json
import re
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SEMVER = re.compile(
    r"^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)"
    r"(?:-[0-9A-Za-z]+(?:\.[0-9A-Za-z]+)*)?$"
)


def read_versions() -> list[tuple[str, str]]:
    workspace = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))
    tauri_cargo = tomllib.loads(
        (ROOT / "src-tauri" / "Cargo.toml").read_text(encoding="utf-8")
    )
    tauri_conf = json.loads(
        (ROOT / "src-tauri" / "tauri.conf.json").read_text(encoding="utf-8")
    )
    return [
        ("Cargo.toml workspace.package.version", workspace["workspace"]["package"]["version"]),
        ("src-tauri/Cargo.toml package.version", tauri_cargo["package"]["version"]),
        ("src-tauri/tauri.conf.json version", tauri_conf["version"]),
    ]


def main() -> int:
    versions = read_versions()
    errors: list[str] = []
    for location, version in versions:
        if not isinstance(version, str) or not SEMVER.match(version):
            errors.append(f"{location}: invalid SemVer version {version!r}")

    unique = {version for _, version in versions if isinstance(version, str)}
    if len(unique) != 1:
        expected = versions[0][1]
        for location, version in versions[1:]:
            if version != expected:
                errors.append(f"{location} is {version!r}, expected {expected!r}")

    if errors:
        for error in errors:
            print(f"error: {error}", file=sys.stderr)
        return 1

    print(f"release version {next(iter(unique))} is consistent across workspace and Tauri host")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
