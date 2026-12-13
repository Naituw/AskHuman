# AGENTS.md

## Engineering principles

- **No workaround patches**: Find and fix the root cause. Never ship polling, delayed retries, framework nudging, or private-class probing as a fix without explicit owner approval through AskHuman.
- **Verify changes**: After logic changes, run `./scripts/install.sh` (or `.\scripts\install-windows.cmd` on Windows) and verify with the newly installed binary. Before direct `cargo test`, `cargo clippy`, or `xcodebuild`, run `node scripts/machine-health.mjs` and report to the human if it exits 2.
- **Windows VM testing**: For native Windows verification, see [the Parallels test guide](docs/windows-vm-testing.md). Ask for missing Mac host SSH details and the target VM name or IP. Keep personal connection details out of the repository.
- **Test isolation**: A test that re-executes the test binary under a throwaway `HOME` must set `TARGET_ENV` (`ASKHUMAN_RESOLVED_TARGET_V1`) to its own isolated target (`development::testkit::isolated_target_json`), replacing any target leaked from an older launcher or inherited shell (enforced by `development::routing::tests::test_children_under_a_throwaway_home_pin_their_own_target`). A leaked target pins `paths::integration_home()` and `config_dir()` to the real account whatever `HOME` says: it once let a reset-the-home test empty the developer's real home and overwrite `~/.askhuman/config.json`. A test that deletes inside a home must call `onboarding::testutil::throwaway_home()` first. The test binary also refuses to start (exit 2, `development::test_gate`) while that variable names the real account; clear it with `env -u ASKHUMAN_RESOLVED_TARGET_V1 cargo test ...` if a launcher leaked it.
- **Markdown table layout verification**: Whenever changing Markdown table layout CSS or width-allocation logic (Desktop or iOS WebMarkdown), run `pnpm table-lab -- --base HEAD --check --out <path>` ([`scripts/table-layout-lab.mjs`](scripts/table-layout-lab.mjs)) and attach the generated self-contained HTML comparison report via `AskHuman -f` so before/after effects across all historical bad cases are reviewed.
- **Git worktree selection**: When asking about worktree setup via AskHuman, always offer **main worktree** alongside **separate Dev Worktree** (including any needed channel preset in that same single question round), recommend one with rationale, and honor an already-chosen location. For Dev Instance setup and verification, run `AskHuman dev --help` and `node scripts/dev.mjs --help`.

## Architecture & invariants

Read [`docs/architecture-invariants.md`](docs/architecture-invariants.md) for cross-module boundaries not enforced by static checks.
Mechanical contracts (IPC `PROTOCOL_VERSION`, SQLite recovery `SCHEMA_VERSION`/fixtures/hashes, Conventional Commits, English added comments, cross-language constants, `ah-preview` opt-level, `objc2` features, Tauri command parity, manifest versions) are enforced by `pnpm test`, `cargo test`, and `scripts/githooks/*`.
