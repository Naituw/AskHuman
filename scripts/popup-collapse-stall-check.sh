#!/usr/bin/env bash
# Check that the inbox collapse driver ends a run by its own deadline when the display never ticks
# (docs/specs/popup-inbox-collapse.md, "显示器不出帧"). macOS only; opens a few small windows for a few seconds
# without taking the keyboard focus, and never touches the daemon, IM channels or user configuration.
#
#   scripts/popup-collapse-stall-check.sh                 check the product driver (src-tauri/swift/PopupCollapse.swift)
#   scripts/popup-collapse-stall-check.sh <driver.swift>  check another copy of the driver, e.g. an older revision:
#       git show <rev>:src-tauri/swift/PopupCollapse.swift > /tmp/old-driver.swift
#       (an older driver without the deadline fails the "stalled clock" checks)
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SWIFT_DIR="$ROOT/src-tauri/swift"
DRIVER="${1:-$SWIFT_DIR/PopupCollapse.swift}"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/ah-stall-check.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

xcrun swiftc -O -swift-version 5 -module-name stallcheck \
  "$DRIVER" "$SWIFT_DIR/PopupCanvas.swift" "$SWIFT_DIR/verify/main.swift" \
  -o "$WORK/stall-check" 2>&1 | { grep -E "error" || true; }
test -x "$WORK/stall-check" || { echo "build failed" >&2; exit 1; }
"$WORK/stall-check"
