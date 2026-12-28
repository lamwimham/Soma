#!/usr/bin/env python3
"""Render GitHub Release notes from the CHANGELOG section for one release tag."""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tag", required=True, help="Release tag, for example v0.3.0")
    parser.add_argument("--version", required=True, help="Package version, for example 0.3.0")
    parser.add_argument("--mode", choices=("developer-id", "ad-hoc"), required=True)
    parser.add_argument("--sha256", required=True, help="DMG SHA-256 checksum")
    parser.add_argument("--changelog", default=str(ROOT / "CHANGELOG.md"))
    args = parser.parse_args()

    text = Path(args.changelog).read_text(encoding="utf-8")
    pattern = re.compile(
        rf"^## {re.escape(args.tag)}(?:\s|$).*?(?=^## |\Z)",
        re.MULTILINE | re.DOTALL,
    )
    match = pattern.search(text)
    if not match:
        print(f"error: CHANGELOG.md has no section for {args.tag}", file=sys.stderr)
        return 1

    lines = [
        match.group(0).strip(),
        "",
        f"**Build:** macOS arm64 (aarch64), version {args.version}.",
        "",
        f"**DMG SHA-256:** `{args.sha256}`",
    ]
    if args.mode == "ad-hoc":
        lines += [
            "",
            "## Installation note",
            "",
            "This cloud build is ad-hoc signed because no Apple Developer certificate secrets are "
            "configured. Drag Soma.app into Applications, then on first launch right-click "
            "Soma.app and choose **Open** (or run "
            "`xattr -dr com.apple.quarantine /Applications/Soma.app`).",
        ]
    print("\n".join(lines))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
