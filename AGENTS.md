# AGENTS.md

## Engineering principles

- **No workaround patches**: Find and fix the root cause. Never ship polling, delayed retries, framework nudging, or private-class probing as a fix without explicit owner approval through AskHuman.
- **Verify changes**: After logic changes, run `./scripts/install.sh` (or `.\scripts\install-windows.cmd` on Windows) and verify with the newly installed binary. Before direct `cargo test`, `cargo clippy`, or `xcodebuild`, run `node scripts/machine-health.mjs` and report to the human if it exits 2.
- **Markdown table layout verification**: Whenever changing Markdown table layout CSS or width-allocation logic (Desktop or iOS WebMarkdown), run `pnpm table-lab -- --base HEAD --check --out <path>` ([`scripts/table-layout-lab.mjs`](scripts/table-layout-lab.mjs)) and attach the generated self-contained HTML comparison report via `AskHuman -f` so before/after effects across all historical bad cases are reviewed.
- **Git worktree selection**: When asking about worktree setup via AskHuman, always offer **main worktree** alongside **separate Dev Worktree** (including any needed channel preset in that same single question round), recommend one with rationale, and honor an already-chosen location. For Dev Instance setup and verification, run `AskHuman dev --help` and `node scripts/dev.mjs --help`.

## Architecture & invariants

Read [`docs/architecture-invariants.md`](docs/architecture-invariants.md) for cross-module boundaries not enforced by static checks.
Mechanical contracts (IPC `PROTOCOL_VERSION`, SQLite recovery `SCHEMA_VERSION`/fixtures/hashes, Conventional Commits, English added comments, cross-language constants, `ah-preview` opt-level, `objc2` features, Tauri command parity, manifest versions) are enforced by `pnpm test`, `cargo test`, and `scripts/githooks/*`.
