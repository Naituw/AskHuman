# Architecture Invariants

Cross-module invariants that cannot be inferred from a single file or enforced purely by static lints:

## Process & IPC topology
- Single binary (`AskHuman`) switches roles: short-lived CLI, one headless per-user Daemon, one Popup Host, and one GUI Host.
- CLI `stdout` is strictly structured result blocks; all diagnostics go to `stderr`.
- Coordinator accepts only the first terminal answer per request, cancels all other channels, and records history at that single convergence point.
- Daemon `Status`, tray, and shutdown must never block waiting on IM/iOS channel connection slots.
- A request another Mac asked (Mac Multiplex) is recorded in the receiving Mac's history when it ends and only if its popup was shown (`daemon/remote_history.rs`, hooked in `Bridge::resolved`). Such entries carry `remote`; every lookup that means "what this Mac's Agents received" (`show_last`, session history for the phone, `has_agent_origin`) must skip them through `history::is_own`.

## Keychain & state boundaries
- Non-secret paths (language, theme, read-only status/list/help commands, window creation) MUST call `AppConfig::load_without_secrets()` — never `AppConfig::load()`, which touches macOS Keychain.
- Read-only CLI commands like `AskHuman away status` read `~/.askhuman/state/away.json` directly without starting the Daemon or accessing Keychain.
- `ASKHUMAN_HOME` isolates daemon/state/config paths but does NOT isolate user-level Agent files (`~/.cursor/`, `~/.codex/`, `~/.claude/`); never `export ASKHUMAN_HOME` in a persistent shell.

## Away / mute safety
- Agents must never disable away mode: `AskHuman away off` is refused when invoked inside an Agent session.
- Stop, permission, and `AskUserQuestion` hooks read `state/away.json` directly (no IPC) and fail open if missing or unreadable.
- `AwayEngine` state persistence uses atomic writes and must remain backward-compatible with older `state/away.json` files lacking newly added optional fields.

## iOS & relay security
- End-to-end encrypted between Mac Gateway and iOS App; MQTT broker and push relay see only ciphertext, and Mac never holds APNs keys.
- Production push relay (`askhuman-relay`) enforces per-instance concurrency 8 and 256 MB reserved quota (16 concurrent slots); never expose `Environment`/`Variables` or call `GetFunctionAddress`, and never set quota to 128 MB.
- Cross-language wire fixtures live in `ios/Fixtures/wire-v1/`, `ios/Fixtures/multiplex-v1/`, and `todo-sync-helper/Fixtures/rpc-v1/`; update fixtures before changing wire types and run both Rust and Swift tests.
- The iOS app deploys to iOS 17, so Swift-only WebKit conveniences (the async and `Result` forms of `evaluateJavaScript(_:in:contentWorld:)`, `callAsyncJavaScript`, `createPDF`, `find`) would link `libswiftWebKit.dylib`, which iOS 18.4+ no longer has: the app would die at launch there. Use the Objective-C forms (a handler of `(value, error)`, e.g. `__evaluateJavaScript(_:inFrame:in:completionHandler:)` for a content world); `scripts/lint-repo-invariants.mjs` (`ios-webkit-overlay`) enforces it.

## Attachment preview
- One limit table serves every surface (Mac popup and history, Mac interconnect, iOS): `src-tauri/src/attachment_preview/limits.rs` and `ios/Packages/AskHumanKit/Sources/AHProtocol/PreviewLimits.swift`, both pinned by `ios/Fixtures/preview-limits/cases.json`. Change the fixture first, then both implementations; `SOURCE_BYTES` must equal the wire `MAX_ASSET_BYTES`, so a file that can be delivered can always be viewed.
- A previewable file is shown rendered, or as its complete source when it is too large to render, or handed to the system viewer. It is never shown as a truncated prefix.

## Popup readiness
- A popup becomes ready through a layout transaction, then the page's `ready`, then `PopupReady`; the daemon drops the popup surface when that takes longer than `GUI_CONNECT_TIMEOUT_SECS` (10 s). Nothing on that path may wait without a bound, or on system-wide input state (a button held in another app, or stuck). Giving way to the user's own drag is scoped to a press on that window, never waits for a hidden window, and always ends (`src-tauri/src/app/popup_gesture.rs`).

## Common verification commands
- Frontend & script lints/tests: `pnpm run typecheck && pnpm test`
- Rust tests & clippy: `cargo test --manifest-path src-tauri/Cargo.toml` / `cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings`
- Relay tests: `cd relay && npm test` and `node --test scripts/relay-release-*.node-test.mjs`
- iOS Swift package tests: `cd ios/Packages/AskHumanKit && swift test`
