# Inline Agent Session References (`agent-ref`)

Status: Shipped across Rust Core/Wire/IM/Desktop IPC/CLI/MCP, Desktop (Vue + `@` mention + Mac Multiplex), iOS (Shared WebMarkdown + SwiftPM + SwiftUI), and Android (Shared WebMarkdown + Kotlin/Compose).

## 1. Goal

Allow Agents and humans to reference any Agent session inline inside AskHuman message Markdown, parallel to `todo-ref` (`[label](askhuman://todo/<id>)`), so messages never have to spell out opaque `<kind>:<session_id>` identifiers.

Capable surfaces render an inline chip showing **Agent logo + tiny status dot + live latest session title**, and clicking/tapping opens that session directly. Surfaces that do not support `agent-ref` (IM channels, non-Markdown text, and older peers) receive clean plain text with no `askhuman://` URL and no opaque ID suffix.

---

## 2. Markdown Syntax & Parsing Contract

Shared test fixture (SSOT): [`ios/Fixtures/wire-v1/agent_refs.json`](../../ios/Fixtures/wire-v1/agent_refs.json).

### 2.1 Link format

```markdown
[label](askhuman://agent/<kind>:<id_or_prefix>)
```

- **Scheme & host**: `askhuman://agent/` matched ASCII case-insensitively (no Unicode case folding; e.g. Kelvin sign `K` is rejected). Leading/trailing whitespace around the entire href target is ignored when parsing `href`.
- **`<kind>`**: Required, separated from `<id_or_prefix>` by the first `:`. Must match one of the 7 supported `AgentKind` identifiers ASCII case-insensitively with no internal whitespace, normalized to lowercase:
  - `claude` (label: `Claude Code`)
  - `codex` (label: `Codex`)
  - `cursor` (label: `Cursor`)
  - `grok` (label: `Grok`)
  - `pi` (label: `Pi`)
  - `antigravity` (label: `Antigravity`)
  - `dsh` (label: `DeepSeek Harness`)
- **`<id_or_prefix>`**: Full session ID or unique prefix:
  - Length: `4..=128` ASCII characters (`MIN_ID_CHARS = 4`, `MAX_ID_CHARS = 128`).
  - Allowed charset: `[A-Za-z0-9_.-]`.
  - Rejects `..` anywhere in `<id_or_prefix>` (covering `.` / `..` / path traversal patterns), whitespace, `/`, `\`, `?`, `#`, `:`, control characters, and non-ASCII characters.
  - Preserves original case as written.
- **Canonical target key**: `"<normalized_kind>:<id_or_prefix>"` (e.g. `ASKHUMAN://AGENT/Codex:AbCd1234` → `"codex:AbCd1234"`).

### 2.2 Markdown scanning rules

Identical to `todo-ref` (`src-tauri/src/todo_refs.rs`):
- Fenced code blocks (` ``` ` / `~~~`, up to 3 leading spaces; unclosed fences hold the rest of the text) are skipped.
- Inline code spans (matching backtick runs) are skipped.
- Images (`![label](askhuman://agent/...)`) are skipped.
- Labels do not span lines (`\n`), do not contain unescaped `[`, and are capped at 500 bytes during scanning.
- Backslash-escaped ASCII punctuation inside `[label]` is unescaped when extracting `label`.

### 2.3 Label escaping (`label_for`)

When tools generate `[label](askhuman://agent/<kind>:<short_id>)`:
- Collapse whitespace runs to a single ASCII space and trim leading/trailing whitespace.
- Replace syntax-breaking characters: `[` → `(`, `]` → `)`, `\` → `/`, `` ` `` → `'`.
- Truncate at `LABEL_CHARS = 30` Unicode scalar values, appending `…` when truncated.
- Empty/whitespace-only input falls back to `"session"`.

### 2.4 UUIDv7-aware shortest unique prefix (`short_id`)

When tools (`agents list`, `spawn`, `inbox`, `read`, Desktop `@` mention) construct a `ref` link for a session of a given `<kind>`:
- **UUIDv7 detection**: A 36-char hyphenated UUID (`xxxxxxxx-xxxx-7xxx-yxxx-xxxxxxxxxxxx`) where indices `8, 13, 18, 23` are `-`, all other 32 chars are ASCII hex digits, index `14` is `'7'`, and index `19` is RFC 9562 variant `[89abAB]`.
- **Starting prefix length**:
  - UUIDv7 IDs: `18` characters (`xxxxxxxx-xxxx-7xxx`, covering the 48-bit millisecond timestamp + version + 12-bit random bits, avoiding collisions across concurrent spawns within the same ~65-second 8-hex bucket).
  - Standard / UUIDv4 / non-UUIDv7 IDs: `8` characters.
  - IDs shorter than the starting length stay as the full ID.
- **Collision extension**: Compare against all other distinct known session IDs of the **same `<kind>`** (live `AgentRegistry` ∪ `session_titles.json` ∪ `history.jsonl`). While any other distinct ID starts with the current prefix and `len < id.len()`, extend by 1 character until unique (or full ID is reached).

### 2.5 Target extraction (`target_of_reference`)

CLI and MCP target-taking commands accept any of:
1. Full Markdown link: `[label](askhuman://agent/<kind>:<id>)` → `Some("<kind>:<id>")`
2. Bare URL: `askhuman://agent/<kind>:<id>` → `Some("<kind>:<id>")`
3. Bare typed target: `<kind>:<id>` (valid kind + valid id) → `Some("<kind>:<id>")`

Everything else (bare short prefixes without `<kind>:`, shorter `<kind>:<1..3 chars>` CLI shorthands, surrounding prose, multiple links, non-agent URLs) returns `None`, so callers fall back to `raw.trim()`.

---

## 3. Resolution, Prefix Pinning & Visual Contract

### 3.1 Resolution sources & fail-closed ambiguity

On the session's origin Mac, resolving `<kind>:<id_or_prefix>` consults three sources (deduplicated by full `session_id`):
1. Live `AgentRegistry` (active + retained ended records, annotated with live `waitingRequestId` from `RequestRegistry`).
2. `session-titles.json` (`session_titles::ExplicitTitles`).
3. Recent own entries in `history.jsonl` (`history::is_own`).

Resolution algorithm:
1. **Exact match wins**: If any source holds an exact `session_id == id_or_prefix` for `<kind>`, resolve directly to that session (never ambiguous with a longer session ID sharing the same prefix).
2. **Unique prefix match**: Otherwise collect every distinct full `session_id` of `<kind>` across all three sources where `full_session_id.starts_with(id_or_prefix)`.
   - `0` matches → `state: "gone"`, `resolvedId: null`, `title: null`, `ambiguous: false`.
   - `>= 2` matches → **fail-closed**: `state: "gone"`, `resolvedId: null`, `title: null`, `ambiguous: true`. Never guess randomly.
   - `1` match → uniquely resolved with `resolvedId: "<kind>:<full_session_id>"`, `ambiguous: false`.
3. **Canonical pinning**: When the daemon constructs `RefView` for a live request (`RequestView.refs`) or history exchange (`SessionExchange.refs`), recording `resolvedId: Some("<kind>:<full_session_id>")` pins the target so later sessions sharing the same prefix can never turn historical references ambiguous.

### 3.2 State mapping (5 states)

| State | Meaning | Clickable? |
|---|---|---|
| `"working"` | Active in `AgentRegistry`, not waiting on human, `state == working` | Yes |
| `"waiting"` | Active in `AgentRegistry`, currently waiting on an in-flight human request | Yes |
| `"idle"` | Active in `AgentRegistry`, not waiting on human, `state == idle` | Yes |
| `"ended"` | Retained in `AgentRegistry` with `state == ended` | Yes (muted text) |
| `"gone"` | Not in `AgentRegistry` (evicted/unknown) or `ambiguous == true` | No |

Note: A historical session evicted from `AgentRegistry` that still uniquely resolves via `session-titles.json` or `history.jsonl` reports `state: "gone"` while still carrying `resolvedId` and its latest known `title`, so chips display the real title without offering a broken Console jump.

### 3.3 Live title precedence

1. Explicit title (`session-titles.json`, including pinned user title or `AskHuman agents title`)
2. Live/observed title (`AgentRegistry.title`)
3. `spawnLabel` (`AgentRegistry.spawn_label`)
4. Historical session title (`history.jsonl` newest own entry `session_title`, when absent from live registry or untitled)
5. Author's `[label]` from Markdown (client-side fallback when backend `title` is `null` or `ambiguous == true`)
6. Short ID fallback (only when everything else is blank)

### 3.4 Visual & click contract (for Stage 2 UI tracks)

- Inline chip: **Agent logo (from `agentKind`, always known offline from URL) + tiny status dot (`working`/`waiting`/`idle`/`ended`/`gone`) + live latest session title**.
- Monochrome stroke SVG / platform vector icons only (no emojis or dingbats).
- Decoration (logo + status dot) is non-text (`aria-hidden="true"` / non-selectable) so search, copy, and text annotations see only the visible text.
- `ended`: muted text styling, remains clickable.
- `gone` / `ambiguous`: non-clickable; `ambiguous` shows a localized ambiguity tooltip and displays the author's `[label]`.
- **Click action**:
  - **Desktop (Track 2)**: call `openConsoleTarget(hostId, bareSessionId)` where `bareSessionId` strips the leading `"<kind>:"` prefix from `resolvedId` (matching `sessionSelectionKey(hostId, sessionId)` in `src/lib/desktopV7.ts`). No new side panel in Phase 1.
  - **iOS (Track 3) / Android (Track 4)**: navigate to native `AgentDetailScreen` for `(macId, resolvedId)` (where `resolvedId` is `"<kind>:<full_session_id>"`, matching `AgentView.key`).

---

## 4. Wire Protocol & Capability Negotiation

All wire additions are strictly additive and omitted when false/empty/none so older peers decode existing frames identically.

### 4.1 Capability bits (`src-tauri/src/ios/wire.rs`)

- `Caps.agentRefs: bool` (`#[serde(default, skip_serializing_if = "is_false")]`): Mac resolves `askhuman://agent/...` links into `RefView` sidecars for capable peers.
- `Hello.agentRefs: bool` (`#[serde(default, skip_serializing_if = "is_false")]`): Peer renders `kind == "agent"` chips and opens `askhuman://agent/...` links inside the app.
- `SessionHistoryGet.agentRefs: bool` & `HistoryExchangeGet.agentRefs: bool` (`#[serde(default, skip_serializing_if = "is_false")]`): Peer wants `askhuman://agent/...` links preserved in returned history exchanges (also gated by the peer's negotiated `Hello.agentRefs` in `ios/gateway/history.rs`).

### 4.2 Additive `RefView` schema

```json
{
  "kind": "agent",
  "id": "codex:0195a1b2-3c4d-7e8f",
  "state": "working",
  "resolvedId": "codex:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b",
  "agentKind": "codex",
  "title": "Fix login test"
}
```

Ambiguous example:

```json
{
  "kind": "agent",
  "id": "claude:abcd",
  "state": "gone",
  "agentKind": "claude",
  "ambiguous": true
}
```

Fields on `RefView`:
- `kind: String` — `"todo"` or `"agent"`.
- `id: String` — for `"agent"`, normalized `"<kind>:<id_or_prefix>"` as written in the link.
- `state: String` — `"working" | "waiting" | "idle" | "ended" | "gone"` for `"agent"`.
- `project: Option<String>` — `None` (omitted) for `"agent"`.
- `resolvedId: Option<String>` — canonical `"<kind>:<full_session_id>"` when uniquely resolved; omitted when `None`.
- `agentKind: Option<String>` — normalized lowercase kind (`"claude"`, `"codex"`, …); omitted on `"todo"`.
- `title: Option<String>` — live latest title clipped to `SESSION_TITLE_MAX_CHARS` (120 chars, single line); omitted when `None`.
- `ambiguous: bool` — `true` on fail-closed prefix collision; omitted when `false`.

`RequestView.refs` and `SessionExchange.refs` share the existing cap `MAX_MESSAGE_REFS = 32`.

### 4.3 Capability matrix (strict non-leakage invariant)

| `Hello.messageRefs` | `Hello.agentRefs` | `todo-ref` in text | `agent-ref` in text | `refs` sidecar |
|---|---|---|---|---|
| `false` | `false` | Flattened | Flattened | Empty (omitted) |
| `true` | `false` | Preserved | **Flattened** | Only `kind == "todo"` |
| `true` | `true` | Preserved | Preserved | Both `"todo"` and `"agent"` |
| `false` | `true` | Flattened | Preserved | Only `kind == "agent"` |

Non-Markdown requests/history (`is_markdown == false`) always flatten both `todo-ref` and `agent-ref` and send an empty `refs` sidecar. Truncation (`fit_view`, `light_view`, `clip_whole`) never cuts inside either a `todo-ref` or an `agent-ref`, and `prune_request_refs` drops any `RefView` whose link was clipped away.

---

## 5. IM & Legacy Plain-Text Flattening

An `askhuman://agent/...` link **never** reaches an IM channel (Feishu, DingTalk, Slack, Telegram) or a peer lacking `Hello.agentRefs`.

Plain-text form:
- Live title known: `[<AgentLabel>] <latest title>` (e.g. `[Antigravity] 修复 iOS 代理树竖线断口`, `[Codex] Fix login test`, `[Claude Code] Review PR`).
- No live title known, author `[label]` non-empty: `[<AgentLabel>] <author label>`.
- Both empty: `[<AgentLabel>]`.
- No raw `askhuman://` URL and no opaque ID suffix.

Applied in:
- `src-tauri/src/channels/conversation.rs` (`message_text_for_im`, `question_text_for_im`)
- `src-tauri/src/confirm/choice_cards.rs` (IM confirmation card body/summary)
- `src-tauri/src/ios/views.rs` (non-Markdown asks)
- `src-tauri/src/ios/history_view.rs` (`exchange_of` and `keep_refs_for`)
- `src-tauri/src/ios/message_refs.rs` (`flatten_agent_refs` / `flatten_request_for`, using `RefView.title` before dropping agent sidecars)

---

## 6. Desktop IPC & Live Update Contracts (Stage 2 Track 2)

### 6.1 Tauri commands

Registered in `src-tauri/src/app/invoke.rs` (`Group::Integration`) and typed in `src/lib/ipc.ts` / `src/lib/types.ts`:

1. **`agent_ref_states(ids: string[], hostId?: string | null): Promise<AgentRefStateEntry[]>`**
   - `ids`: deduplicated normalized `"<kind>:<id_or_prefix>"` keys (capped at `200`).
   - `hostId`: `null` / `undefined` / `"local"` resolves local sessions via daemon (`session_edit::Op::ResolveAgentRefs`, falling back to local disk read when daemon is stopped); a paired remote Mac `hostId` resolves against that peer's live `AgentView` snapshot in the daemon.
   - Returns:
     ```ts
     export type AgentRefState = "working" | "waiting" | "idle" | "ended" | "gone";
     export interface AgentRefStateEntry {
       id: string;
       resolvedId: string | null;
       agentKind: AgentKind | null;
       title: string | null;
       state: AgentRefState;
       ambiguous: boolean;
     }
     ```
   - For remote Mac Multiplex popups, the frontend merges `agent_ref_states(ids, hostId)` over the origin's pinned `RequestView.refs` sidecar (preferring live `agent_ref_states` when not `gone`, and falling back to the pinned `RefView` when `agent_ref_states` returns `gone` or the peer is offline).

2. **`agent_mention_list(hostId?: string | null): Promise<AgentMentionItem[]>`**
   - One-shot read-only list of sessions on `"local"` or a paired remote `hostId` for Popup `@` mention (works in both persistent `PopupInboxView` and classic `PopupView`, without opening a persistent `DesktopV7` stream).
   - Returns:
     ```ts
     export interface AgentMentionItem {
       kind: AgentKind;
       sessionId: string;
       shortId: string;
       ref: string;
       title: string | null;
       state: Exclude<AgentRefState, "gone">;
       parentSessionId: string | null;
       supervisorSessionId: string | null;
       spawnLabel: string | null;
       cwd: string | null;
       lastActivity: number;
     }
     ```

### 6.2 Event-driven live updates (zero polling)

- `src-tauri/src/app/agent_refs_watch.rs` watches `config_dir()/agents.json` and `state_dir()/session-titles.json` using OS file-system events (`daemon::config_watch::spawn_file`), with independent stream tracking and a `40 ms` secondary coalesce window, and emits `"agent-refs-updated"` in both `popup_inbox` and `gui_host` (plus standalone popup/history).
- Desktop `watchAgentRefs` (Track 2) refreshes on `"agent-refs-updated"`, `"agents-updated"`, `"history-titles-updated"`, and popup inbox request lifecycle events — zero polling.

### 6.3 Desktop `@` mention grouping rules (Track 2)

When typing `@` in a Popup reply box (extending the existing `todoMention` flow):
- Unified dropdown groups items cleanly:
  1. **Current session's children** (sessions whose `supervisorSessionId` or `parentSessionId` equals the asking session, active before ended, newest activity first).
  2. **Other sessions on the same host** (active working/waiting/idle first, then ended, newest activity first; excluding the asking session itself unless explicitly matched by query).
  3. **Project todos** (existing queue order).
- Selecting an Agent session inserts its `ref` (`[label](askhuman://agent/<kind>:<shortId>)`), pointer-only, identical to selecting a todo.

---

## 7. Shared Mobile WebMarkdown JS Options Contract (Stage 2 Tracks 3 & 4)

Shared renderer: `ios/AskHuman/Resources/WebMarkdown/render.js` (synced to Android via `node scripts/sync-mobile-web.mjs`).

### 7.1 `AH.render(source, options)` additions

```ts
interface AgentRefRenderEntry {
  agentKind: "claude" | "codex" | "cursor" | "grok" | "pi" | "antigravity" | "dsh";
  title?: string | null;
  state: "working" | "waiting" | "idle" | "ended" | "gone";
  resolvedId?: string | null;
  ambiguous?: boolean;
}

// options.agentRefs: Record<string, AgentRefRenderEntry>
// Keyed by normalized "<kind>:<id_or_prefix>" (same as RefView.id).
```

### 7.2 `options.strings` additions (with English defaults in `DEFAULT_STRINGS`)

- `agentWorking`: `"Working"`
- `agentWaiting`: `"Waiting for your reply"`
- `agentIdle`: `"Idle"`
- `agentEnded`: `"Ended"`
- `agentGone`: `"Session not found"`
- `agentAmbiguous`: `"Ambiguous session reference"`

### 7.3 DOM & interaction contract

- Helper `AH._agentRefTarget(href)` returns `{ kind, id, key }` or `null`, verified by a Node test against `ios/Fixtures/wire-v1/agent_refs.json`.
- Valid `askhuman://agent/<kind>:<id>` links render with:
  - Classes: `md-agent-ref`, `is-<state>` (default `is-gone` if missing from `options.agentRefs`), and `is-ambiguous` when `entry.ambiguous === true`.
  - Attributes: `data-agent-ref="<kind>:<id>"`, `data-agent-kind="<kind>"`, optional `data-agent-resolved="<resolvedId>"`, `title` tooltip from `strings`.
  - Inline Agent logo SVG (non-text, `aria-hidden="true"`) + tiny status dot (`aria-hidden="true"`) + label text (`entry.title` when non-empty and `!entry.ambiguous`, else author `[label]`, else short ID fallback).
- Tapping a chip is intercepted by the native WebView link policy (`askhuman://` is NEVER handed to the OS browser). Native iOS/Android checks `state !== "gone" && !ambiguous && resolvedId != null` and navigates to `AgentDetailScreen(macId, resolvedId)`.

---

## 8. CLI & MCP Contract

- `agents list`, `agents read`, `agents spawn` (when `sessionId` is present), and `agents inbox` (`items` and `notices`) include a ready-to-paste `ref` field in JSON (CLI `--json` & MCP `agents` tool) and a visible `Ref:` / inline ref in CLI text output.
- All session-target subcommands (`read`, `wait`, `send`, `adopt`, `detach`, `close`, `history --session`) accept `[label](askhuman://agent/<kind>:<id>)`, bare `askhuman://agent/<kind>:<id>`, or bare targets transparently via `agent_refs::target_of_reference`.
- `--agent-help`, `agents help`, `agents <subcommand> --help`, and MCP `agents` help instruct Agents to paste `ref` verbatim when mentioning sessions to humans.

---

## 9. Security Boundaries

- An `askhuman://agent/...` link is **never** handed to the OS (`open` / Safari / Android Intent) and **never** reaches an IM channel or an incapable peer.
- Strict target validation (`4..=128` ASCII `[A-Za-z0-9_.-]`, no `..`, allowlisted 7 kinds) prevents URL/path injection.
- Prefix resolution is **fail-closed** (`ambiguous: true` on 2+ candidates); never guesses or jumps to an unintended session.
- `RefView` sidecars carry only opaque session keys, status words, and display titles — never local filesystem paths or transcripts.
- `agent_ref_states` and `agent_mention_list` are read-only and never touch Keychain (`load_without_secrets` / daemon snapshot only).
