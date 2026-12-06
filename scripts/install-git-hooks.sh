#!/usr/bin/env bash
# Install repo-managed git hooks into this clone's .git/hooks (does not replace LFS hooks).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
HOOKS_DIR="$(git -C "$ROOT" rev-parse --git-path hooks)"
mkdir -p "$HOOKS_DIR"

install_hook() {
  local name="$1"
  local src="$ROOT/scripts/githooks/$name"
  local dst="$HOOKS_DIR/$name"
  if [ ! -f "$src" ]; then
    echo "error: missing $src" >&2
    exit 1
  fi
  chmod +x "$src"
  local rel_src
  rel_src="$(python3 -c 'import os,sys; print(os.path.relpath(sys.argv[1], sys.argv[2]))' "$src" "$HOOKS_DIR")"
  ln -sfn "$rel_src" "$dst"
  echo "Installed $name hook -> $dst"
}

install_hook pre-commit
install_hook commit-msg
echo "  (pre-commit: English comments + rustfmt; commit-msg: Conventional Commits; bypass with --no-verify)"
