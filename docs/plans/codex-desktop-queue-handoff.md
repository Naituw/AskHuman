# Plan: Codex Desktop Queue-Handoff (`ChatGPT.app >= 26.1117.31558`, Issue #33)

> Owner approved 2026-12-05: implement Option A (zero-invasion durable queue handoff) covering **new task creation**, **idle follow-up via queue**, **working-session Hook interject pass-through**, and **capability-gated Console Stop button**, without modifying `CODEX_CLI_PATH` or `app.asar`.

## 1. Architecture Summary

| Capability | Legacy `ipc.sock` (`< 26.1117.31558` or live socket) | Queue-Handoff (`>= 26.1117.31558`, bundled CLI `>= 0.148.0`) |
|---|---|---|
| **Availability (`launch_status`)** | `desktopAvailable: true`, `createTransport: "legacyIpc"` | `desktopAvailable: true`, `createTransport: "queue"` |
| **Create (`Operation::Create`)** | Preflight IPC → `thread/start` → `codex://threads/<id>` → `thread-follower-start-turn` | Creator (`thread/start` → `thread/name/set` → `thread/settings/update` → exit) → Independent Enqueuer (`thread/queue/add` → exit) → serialized `open codex://threads/<id>` → 3s rollout/queue correlation |
| **Working follow-up** | Native `thread-follower-steer-turn` | Existing `PreToolUse` Hook interject queue (Console / IM / iOS) |
| **Idle follow-up (`Operation::Send`)** | Native `thread-follower-start-turn` | Independent `thread/queue/add` for verified Desktop threads (`state_*.sqlite` Desktop originator); skip `open` if `thread-writer-locks/<id>.lock` is held (preserve focus, 10s watcher picks up), otherwise `open codex://threads/<id>` |
| **Stop button (Console)** | Visible (`desktop.canInterrupt = true`) | Hidden (`desktop.canInterrupt = false`) |
| **Open original chat** | `open -a <app> codex://threads/<id>` | Same (`runtime::detect` static discovery) |

## 2. File-by-File Implementation Slices

### Slice A — Rust Backend (`src-tauri/src/`)
1. **`src-tauri/src/codex_desktop/runtime.rs`**:
   - Add `CreateTransport { LegacyIpc, Queue }` and `ControlInstallation { installation: Installation, transport: CreateTransport }`.
   - `inspect_control(config)` resolves: live `ipc.sock` → `LegacyIpc`; bundle `< 26.1117.31558` or missing `Info.plist` → `LegacyIpc`; bundle `>= 26.1117.31558` + bundled CLI version `>= (0, 148, 0)` (cached by executable path/mtime/len) → `Queue`; otherwise `Err(AppIpcUnavailable)`.
   - Add `create_and_materialize(...)` (Creator stdio `app-server`: `thread/start` → `thread/name/set` on first create only → `thread/settings/update` → wait clean exit) and `enqueue_thread(...)` (Independent stdio `app-server`: `thread/queue/add` with `clientUserMessageId` and structured `input` → wait clean exit).
   - Add read-only helpers:
     - `is_desktop_thread(home, session_id) -> bool` (exact same SQLite `originator`/`source` filter as `runtime::list`)
     - `thread_writer_locked(home, session_id) -> bool` (non-blocking `try_lock_shared` on `thread-writer-locks/<id>.lock`)
     - `find_queued_submission(home, session_id, client_id) -> Option<String>` (read-only `queue_1.sqlite` lookup)
     - `rollout_has_client_message(rollout_path, client_id) -> bool` (correlates `UserMessage.client_id` in rollout JSONL)
     - `initial_title(text, files) -> String` (first non-empty line capped at 80 chars, filename fallback)
2. **`src-tauri/src/codex_desktop/launch.rs`**:
   - Add `create_transport: Option<CreateTransport>` to `LaunchStatus`.
   - Update `available()`, `launch_status()`, and add `queue_send_available(session_id: &str) -> bool`.
3. **`src-tauri/src/codex_desktop/actions.rs` & `mod.rs`**:
   - Pin `transport` (`"legacy-ipc"` / `"queue"`) in ledger record.
   - Implement at-most-once `creating → materialized → enqueueing → queued/opened → accepted` state machine for Queue `Create` and `Send` (reconciling `enqueueing` against `queue_1.sqlite` and rollout `client_id` before refusing as `unknown`, never double-enqueueing).
   - Add `nav_gate` serialization so back-to-back `Create` calls wait briefly for the previous thread to be loaded/consumed before sending the next `open codex://threads/<id>`.
   - After `open`, poll up to 3s for rollout `client_id` correlation; return `accepted` if confirmed, otherwise honest `queued` with `opened: true`.
4. **`src-tauri/src/agents/registry.rs` & `daemon/runtime/{task_launch,agent_control,ios_agents,inbound}.rs` & `cli/doctor.rs`**:
   - `registry.rs`: emit `canInterrupt: connected` inside `desktop` snapshot object.
   - `task_launch.rs`: only call `state.agents.update_desktop(..., true)` when `session.connected` (legacy IPC); do NOT stamp queue-created sessions as disconnected `codex-app` working sessions.
   - `agent_control.rs`, `ios_agents.rs`, `inbound.rs`:
     - Working sessions route to legacy desktop steer ONLY when `desktop.connected == true`; otherwise fall through to Hook interject (`PreToolUse`).
     - Idle/ended Codex Desktop threads route to `codex_desktop::shared().execute_idle(Operation::Send { ... })` when `queue_send_available(sid)` is true.
     - IM `/new` copy distinguishes `queued` vs `accepted` cleanly in zh/en.
   - `cli/doctor.rs`: show `transport=queue` / `transport=legacy-ipc` in `Codex Tasks` text output.

### Slice B — Frontend & Docs (Lead)
1. `docs/specs/codex-desktop-session-integration.md`: document Queue-Handoff transport, title/settings/receipt invariants, idle follow-up, Hook interject pass-through, and `canInterrupt`.
2. `src/lib/types.ts` & `src/lib/ipc.ts`: add `canInterrupt?: boolean` to `AgentRecord["desktop"]` and `createTransport?: "legacyIpc" | "queue" | null` to `CodexLaunchStatus`.
3. `src/views/console/InteractSlot.vue` + unit tests: gate Stop button on `record.desktop?.canInterrupt`, route working sends to Hook interject when `!record.desktop?.connected`, and show Hook pending-interject bar when `!record.desktop?.connected`.

## 3. Verification Plan
- Rust unit tests: `codex_desktop`, `doctor`, `agent_start`, `agent_control`, `ios_agents`, `inbound`, `registry`.
- `cargo clippy -p humaninloop --all-targets -- -D warnings` & `cargo fmt --check`.
- Frontend Vitest (`InteractSlot`, `CodexDesktopSettings`) & `vue-tsc --noEmit`.
- `./scripts/install.sh` + live `AskHuman doctor` / `AskHuman doctor --json` verification on `ChatGPT.app 26.1120.50957`.
- Real-machine acceptance (with `gpt-6-luna`): end-to-end `Operation::Create` through installed AskHuman daemon + idle follow-up verification.
