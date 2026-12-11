# Architecture Invariants

Cross-module invariants that cannot be inferred from a single file or enforced purely by static lints:

## Process & IPC topology
- Single binary (`AskHuman`) switches roles: short-lived CLI, one headless per-user Daemon, one Popup Host, and one GUI Host.
- CLI `stdout` is strictly structured result blocks; all diagnostics go to `stderr`.
- Coordinator accepts only the first terminal answer per request, cancels all other channels, and records history at that single convergence point.
- Daemon `Status`, tray, and shutdown must never block waiting on IM/iOS channel connection slots.
- A window may hold several desktop v7 control streams (the Agents window and the new-task form embedded in it each open one). `desktop_v7_connect` returns a connection id, `desktop_v7_send`, `desktop_v7_upload_files` and `desktop_v7_disconnect` name it, and `DesktopV7Client.close()` ends the stream. Never address a stream by window label alone: that once let each stream end the other, so the form never received the result of a task it had created (`app/desktop_connection.rs`).
- A task request sent to another Mac is answered under the id that Mac knows it by (the `clientMsgId` of a create, the `reqId` of a skills request) and `BridgeState.task` maps that id to the desktop operation waiting for it. Whatever ends the request (the answer, a peer error, a failed send, the pairing going away) must resolve or drop that entry, and a request under a key that is still waiting takes it over instead of being refused; an entry that outlived its request once made every retry fail with `operation already pending`. A create that the peer outbox gave up waiting for (`timeout`) is not a failed create: the outbox keeps it and the origin answers the same `clientMsgId` from its journal, so the form reports that outcome as unknown, resends the same ask under the same id and takes a new id only when the ask changes (`daemon/runtime/ios_multiplex.rs`, `ios_multiplex/desktop.rs`, `NewTaskForm.vue`).
- A request another Mac asked (Mac Multiplex) is recorded in the receiving Mac's history when it ends and only if its popup was shown (`daemon/remote_history.rs`, hooked in `Bridge::resolved`). Such entries carry `remote`; every lookup that means "what this Mac's Agents received" (`show_last`, session history for the phone, `has_agent_origin`) must skip them through `history::is_own`.

## Keychain & state boundaries
- Non-secret paths (language, theme, read-only status/list/help commands, window creation) MUST call `AppConfig::load_without_secrets()` — never `AppConfig::load()`, which touches macOS Keychain.
- Read-only CLI commands like `AskHuman away status` read `~/.askhuman/state/away.json` directly without starting the Daemon or accessing Keychain.
- The command line, never the environment, names the instance a command talks to. A plain `AskHuman` is always the formal (System) instance; `--instance isolated --home <dir>` selects a hermetic sandbox (own daemon, socket and config, no keychain, never reaches the phone or the Mac mesh); `--instance dev` and `dev ask` verify a worktree build. A process tree that is already inside an instance carries it as one resolved target (`ASKHUMAN_RESOLVED_TARGET_V1`) and nothing else; code reads its identity from that target (`dev_instance::is_dev_instance`, `paths::config_dir`, `secrets`) and from no other channel. The two environment variables that used to name an instance and its keychain stance are retired: no code reads or writes them, and a command that finds one in its environment is refused before it does anything (`development::retired_env`, called first in `cli::dispatch`; only help and version output still run). The refusal names the replacement, so no command has to guess whether a leftover value was junk or intent, and a leftover can never turn a command meant for a sandbox into a change of the everyday instance. Do not add a reader for them, a new environment variable that names an instance, or an exemption for a class of commands.
- A process tree that must stay in a sandbox (a real Agent harness whose hooks and MCP servers are spawned by the Agent, not by the test) inherits `ASKHUMAN_RESOLVED_TARGET_V1` taken from `AskHuman --instance isolated --home <dir> dev target`.
- A sandbox isolates daemon/state/config paths but NOT user-level Agent files (`~/.cursor/`, `~/.codex/`, `~/.claude/`).

## Away / mute safety
- Agents must never disable away mode: `AskHuman away off` is refused when invoked inside an Agent session.
- Stop, permission, and `AskUserQuestion` hooks read `state/away.json` directly (no IPC) and fail open if missing or unreadable.
- `AwayEngine` state persistence uses atomic writes and must remain backward-compatible with older `state/away.json` files lacking newly added optional fields.

## iOS & relay security
- End-to-end encrypted between Mac Gateway and iOS App; MQTT broker and push relay see only ciphertext, and Mac never holds APNs keys.
- Production push relay (`askhuman-relay`) enforces per-instance concurrency 8 and 256 MB reserved quota (16 concurrent slots); never expose `Environment`/`Variables` or call `GetFunctionAddress`, and never set quota to 128 MB.
- Cross-language wire fixtures live in `ios/Fixtures/wire-v1/`, `ios/Fixtures/multiplex-v1/`, and `todo-sync-helper/Fixtures/rpc-v1/`; update fixtures before changing wire types and run both Rust and Swift tests.
- The iOS app deploys to iOS 17, so Swift-only WebKit conveniences (the async and `Result` forms of `evaluateJavaScript(_:in:contentWorld:)`, `callAsyncJavaScript`, `createPDF`, `find`) would link `libswiftWebKit.dylib`, which iOS 18.4+ no longer has: the app would die at launch there. Use the Objective-C forms (a handler of `(value, error)`, e.g. `__evaluateJavaScript(_:inFrame:in:completionHandler:)` for a content world); `scripts/lint-repo-invariants.mjs` (`ios-webkit-overlay`) enforces it.

## Agent conversation sources
- A Cursor host-native (Molten) session is read from its own `<daemon-root>/sessions/<sid>/session.sqlite` first (`agents/cursor_molten.rs`), then `state.vscdb`, then `agent-transcripts/*.jsonl`. The jsonl of a Molten root session is written only when a turn settles, and a session driven through AskHuman never settles one, so a reader that skips the store shows nothing for a running session on the Mac, the phone and the IM cards. The store is opened read-only and every read is bounded (newest messages, byte budgets, a cap per message); an idle session is served from a memo keyed by the store's modification time and newest message instead of being parsed again.

## Attachment preview
- One limit table serves every surface (Mac popup and history, Mac interconnect, iOS): `src-tauri/src/attachment_preview/limits.rs` and `ios/Packages/AskHumanKit/Sources/AHProtocol/PreviewLimits.swift`, both pinned by `ios/Fixtures/preview-limits/cases.json`. Change the fixture first, then both implementations; `SOURCE_BYTES` must equal the wire `MAX_ASSET_BYTES`, so a file that can be delivered can always be viewed.
- A previewable file is shown rendered, or as its complete source when it is too large to render, or handed to the system viewer. It is never shown as a truncated prefix.

## Popup readiness
- A popup becomes ready through a layout transaction, then the page's `ready`, then `PopupReady`; the daemon drops the popup surface when that takes longer than `GUI_CONNECT_TIMEOUT_SECS` (10 s). Nothing on that path may wait without a bound, or on system-wide input state (a button held in another app, or stuck). Giving way to the user's own drag is scoped to a press on that window, never waits for a hidden window, and always ends (`src-tauri/src/app/popup_gesture.rs`).

## Rex terminal messages
- A message reaches an Agent's Rex terminal only through `integrations/rex_terminal::deliver`: it presses Enter only after the program in the foreground is the Agent of the registry record (same pid), the Agent's own screen has been read as an idle input box, and the pasted text has been seen in the box exactly. It never retries Enter, and what it cannot confirm it does not type (`NotSent`) or takes back only when the box holds exactly its own text (`Left` otherwise). A draft is put aside with the Agent's own stash and brought back, or the message is refused; a draft is never overwritten.
- The journal keeps the message `queued` while it is typed, so a turn the person starts meanwhile cancels it (`cancel_unsubmitted`), and moves it to `dispatched` through `ControlStore::dispatch` only right before Enter (`before_enter`). Delivery is proven by the Agent's own `TurnStart` hook (`claim_turn_start`), never by what the screen shows.
- Each Agent's screen is read by an adapter that is pinned by real captures (`rex_terminal/fixtures/<agent>-<version>/*.vt`, stored `-text -diff`). When an Agent changes its input box, capture again and update the fixture first; a screen the adapter cannot read means "not ready", never a guess. An Agent is enabled only after its screen and a real turn were verified on the real program.
- A message the terminal never got may be queued for the next hook instead (`falls_back_to_queue`, used for a conversation parked on a background task); one left in the input box or possibly entered is never queued as well. A parked conversation is typed to from the phone, IM `/msg` and the console's append (`append_to_parked`); the Mac's interjection window replaces the whole queue and keeps using it.
- Only a session that is still running is offered the terminal (`idle`, or `working` while parked): an ended session keeps the process and terminal it had, and nobody is there.

## Common verification commands
- Frontend & script lints/tests: `pnpm run typecheck && pnpm test`
- Rust tests & clippy: `cargo test --manifest-path src-tauri/Cargo.toml` / `cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings`
- Relay tests: `cd relay && npm test` and `node --test scripts/relay-release-*.node-test.mjs`
- iOS Swift package tests: `cd ios/Packages/AskHumanKit && swift test`
