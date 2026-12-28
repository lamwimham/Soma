#!/usr/bin/env python3
"""Validate the release version across manifests, lockfiles, changelog, and optional tag."""

from __future__ import annotations

import argparse
import json
import re
import sys
import tomllib
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[1]
SEMVER = re.compile(
    r"^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)"
    r"(?:-[0-9A-Za-z]+(?:\.[0-9A-Za-z]+)*)?$"
)
TAG = re.compile(r"^v(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-[0-9A-Za-z]+(?:\.[0-9A-Za-z]+)*)?$")


def read_toml(path: Path) -> dict[str, Any]:
    return tomllib.loads(path.read_text(encoding="utf-8"))


def read_versions() -> list[tuple[str, Any]]:
    workspace = read_toml(ROOT / "Cargo.toml")
    tauri_cargo = read_toml(ROOT / "src-tauri" / "Cargo.toml")
    tauri_conf = json.loads(
        (ROOT / "src-tauri" / "tauri.conf.json").read_text(encoding="utf-8")
    )
    return [
        ("Cargo.toml workspace.package.version", workspace["workspace"]["package"].get("version")),
        ("src-tauri/Cargo.toml package.version", tauri_cargo["package"].get("version")),
        ("src-tauri/tauri.conf.json version", tauri_conf.get("version")),
    ]


def lock_versions(path: Path) -> dict[str, set[str]]:
    versions: dict[str, set[str]] = {}
    for package in read_toml(path).get("package", []):
        name = package.get("name")
        version = package.get("version")
        if isinstance(name, str) and isinstance(version, str):
            versions.setdefault(name, set()).add(version)
    return versions


def workspace_package_names() -> list[str]:
    manifest = read_toml(ROOT / "Cargo.toml")
    names: list[str] = []
    for member in manifest.get("workspace", {}).get("members", []):
        member_dir = ROOT / str(member)
        if not (member_dir / "Cargo.toml").is_file():
            continue
        package = read_toml(member_dir / "Cargo.toml").get("package", {})
        name = package.get("name")
        if isinstance(name, str):
            names.append(name)
    return names


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--tag",
        help="Require the release tag (vX.Y.Z) to match the package version and changelog heading",
    )
    args = parser.parse_args()

    errors: list[str] = []
    versions = read_versions()
    for location, version in versions:
        if not isinstance(version, str) or not SEMVER.match(version):
            errors.append(f"{location}: invalid SemVer version {version!r}")

    unique = {version for _, version in versions if isinstance(version, str)}
    if len(unique) != 1:
        expected = versions[0][1]
        for location, version in versions[1:]:
            if version != expected:
                errors.append(f"{location} is {version!r}, expected {expected!r}")
    if not unique:
        print_errors(errors)
        return 1
    version = next(iter(unique))
    if not SEMVER.match(version):
        print_errors(errors)
        return 1

    # lockfiles must be refreshed whenever the release version changes.
    workspace_names = workspace_package_names()
    root_lock = lock_versions(ROOT / "Cargo.lock")
    for name in workspace_names:
        if name not in root_lock:
            errors.append(f"Cargo.lock is missing workspace package {name!r}")
            continue
        found = root_lock[name]
        if found != {version}:
            errors.append(
                f"Cargo.lock package {name} is {sorted(found)!r}, expected {version!r}"
            )
    tauri_lock = lock_versions(ROOT / "src-tauri" / "Cargo.lock")
    tauri_names = ["soma-desktop", *workspace_names]
    for name in tauri_names:
        if name not in tauri_lock:
            if name == "soma-desktop":
                errors.append("src-tauri/Cargo.lock is missing soma-desktop")
            continue
        found = tauri_lock[name]
        if found != {version}:
            errors.append(
                f"src-tauri/Cargo.lock package {name} is {sorted(found)!r}, expected {version!r}"
            )

    changelog = ROOT / "CHANGELOG.md"
    changelog_text = changelog.read_text(encoding="utf-8") if changelog.is_file() else ""
    heading = re.compile(rf"^## v{re.escape(version)}(?:\s|$)", re.MULTILINE)
    if not heading.search(changelog_text):
        errors.append(f"CHANGELOG.md has no '## v{version}' release section")

    if args.tag is not None:
        if not TAG.match(args.tag):
            errors.append(f"--tag {args.tag!r} is not a valid release tag (expected vX.Y.Z)")
        elif args.tag != f"v{version}":
            errors.append(f"tag {args.tag!r} does not match package version v{version}")
        tag_heading = re.compile(rf"^## {re.escape(args.tag)}(?:\s|$)", re.MULTILINE)
        if not tag_heading.search(changelog_text):
            errors.append(f"CHANGELOG.md has no '## {args.tag}' release section")

    if errors:
        print_errors(errors)
        return 1

    suffix = f" and tag {args.tag}" if args.tag else ""
    print(f"release version {version} is consistent across manifests, lockfiles, and changelog{suffix}")
    return 0


def print_errors(errors: list[str]) -> None:
    for error in errors:
        print(f"error: {error}", file=sys.stderr)


if __name__ == "__main__":
    raise SystemExit(main())
