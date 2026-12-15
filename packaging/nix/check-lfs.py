#!/usr/bin/env python3
"""Verify that Git LFS assets required for building AskHuman are materialized."""

from __future__ import annotations

import json
import sys
from pathlib import Path

LFS_POINTER_PREFIX = b"version https://git-lfs.github.com/spec/v1"


def collect_required_assets(root: Path) -> list[Path]:
    tauri_dir = root / "src-tauri"
    tauri_conf = tauri_dir / "tauri.conf.json"
    if not tauri_conf.is_file():
        raise FileNotFoundError(f"missing {tauri_conf}")

    config = json.loads(tauri_conf.read_text(encoding="utf-8"))
    bundle_icons = config.get("bundle", {}).get("icon", [])

    candidates: set[Path] = {tauri_dir / "icons" / "icon.png"}
    for entry in bundle_icons:
        candidates.add(tauri_dir / entry)

    icons_dir = tauri_dir / "icons"
    if icons_dir.is_dir():
        candidates.update(icons_dir.rglob("*.png"))

    return sorted(candidates)


def main() -> int:
    root = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(".")
    assets = collect_required_assets(root)

    missing: list[Path] = []
    unsmudged: list[Path] = []

    for asset in assets:
        if not asset.is_file():
            missing.append(asset)
            continue
        with asset.open("rb") as handle:
            header = handle.read(len(LFS_POINTER_PREFIX))
        if header == b"" or header.startswith(LFS_POINTER_PREFIX):
            unsmudged.append(asset)

    if not missing and not unsmudged:
        return 0

    lines = [
        "error: AskHuman build requires materialized Git LFS assets, but the following files are missing or still LFS pointers:",
    ]
    for path in missing:
        lines.append(f"  - missing: {path}")
    for path in unsmudged:
        lines.append(f"  - unsmudged LFS pointer: {path}")
    lines.extend(
        [
            "",
            "How to fix:",
            "  - Local build:  nix build '.?lfs=1'",
            "  - Remote flake: git+https://github.com/Naituw/AskHuman.git?lfs=1",
            "  - Or in a git checkout: git lfs pull",
        ]
    )
    print("\n".join(lines), file=sys.stderr)
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
