# Silent Sessions and Parent-Tree Attachment

[简体中文](./silent-sessions.md) | English

Use silent sessions from any external orchestrator, automation script, or Agent (`codex app-server`, Claude Code, Cursor, Grok, Pi, DeepSeek Harness, Antigravity) to **completely prevent non-interactive child sessions from popping up or disturbing the human**, while optionally nesting the child under its parent session in the AskHuman desktop and iOS Agents consoles for live progress visibility.

---

## 1. Environment Variables

| Variable | Value | Required | Purpose |
| --- | --- | --- | --- |
| `ASKHUMAN_SILENT` | `1` / `true` / `yes` / `on` (case-insensitive, surrounding whitespace trimmed) | Required for silent mode | Suppresses every human-facing AskHuman surface for the current session while keeping lifecycle reporting intact |
| `ASKHUMAN_PARENT_SESSION_ID` | Parent session's `session_id` in AskHuman (≤ 128 Unicode scalar chars, no control characters) | Optional | Paired with `ASKHUMAN_SILENT=1`, attaches this session as a read-only nested child under the specified active parent |
| `ASKHUMAN_SUB_LABEL` | Short label text (e.g. `worker`, `review`; control and bidi characters stripped, truncated to 64 chars) | Optional | Displayed as a badge in the desktop sidebar and as a chip on the iOS session row |

> None of these three names contains `KEY`, `SECRET`, or `TOKEN`, so Codex's default `shell_environment_policy` preserves them.

---

## 2. Behavior Under `ASKHUMAN_SILENT=1`

| Surface | Behavior |
| --- | --- |
| **Protocol injection (`SessionStart` hook)** | Skips injecting the AskHuman interaction protocol and compaction-recovery reminder (the Pi extension still appends its own compaction recovery reminder); writes a per-`(agent, session_id)` silent marker under `state/silent-sessions/` (14-day TTL) |
| **MCP server (`AskHuman mcp`)** | When the MCP process environment has `ASKHUMAN_SILENT=1`, `tools/list` is empty (0 tokens). If the host strips the env from the MCP subprocess, call-time guards still check the `state/silent-sessions/` marker whenever a session binding can be resolved (Codex `_meta` session ID or a recorded hook binding) and return a do-not-retry error |
| **CLI (`AskHuman`)** | `ask`, `--whats-next`, `--no-reply`, `--show-last`, `todo` (all non-help subcommands), and all 12 collaboration subcommands (`agents list/read/wait/send/spawn/inbox/reply/adopt/detach/close/history/dock`) are refused immediately (do-not-retry notice on stderr, **exit 2**; when Agent notes are disabled, `--no-reply` fails argument parsing with **exit 1** before reaching the silent guard). `agents title` skips silently (exit 0) |
| **`Stop` confirmation** | Suppresses the confirmation card and stop-drain interjections (emits `{}` on non-Antigravity hosts, or empty stdout on Antigravity), while **retaining `TurnEnd` reporting** so the sidebar transitions cleanly from `working` back to `idle` |
| **`PermissionRequest` / `AskUserQuestion` / failure confirmation** | Silently skipped — no approval or failure card is shown; control returns to the host or parent Agent |
| **Lifecycle reporting (`__agent-hook`)** | **Retained** (without interjection polling, Cursor foreground handback rewrites, or title sync), keeping the child session observable on desktop and iOS |

### Precedence and Safety Boundaries

- **Highest precedence**: Takes priority over `AskHuman agents delegated codex on` and does not depend on `agentCollaboration.enabled`.
- **Read-only tree attachment, zero privilege escalation**: Attaching via `ASKHUMAN_PARENT_SESSION_ID` records `parentSessionId` + `silent = true` with `supervisorSessionId = None`. It never routes into a supervisor inbox, never blocks a parent's `Stop`, never escalates to the human if the parent exits, and is rejected by `agents adopt`.
- **Interactive resume**: If you later resume a persisted thread in a normal interactive TUI (without `ASKHUMAN_SILENT`), a non-`compact` `SessionStart` clears the silent marker and restores normal AskHuman interaction.

---

## 3. Recipes

### Recipe A: `codex app-server` child session + live parent-tree observability (recommended hybrid mode)

Keep Codex hooks enabled so the child nests under its parent session with live status and activity timeline, while disabling AskHuman MCP (no MCP subprocess, 0 tokens, no dual control plane):

```bash
ASKHUMAN_SILENT=1 \
ASKHUMAN_PARENT_SESSION_ID="<parent-session-id>" \
ASKHUMAN_SUB_LABEL="worker" \
codex app-server --stdio \
  -c 'mcp_servers.askhuman={command="false",enabled=false}'
```

Recommended JSON-RPC (`thread/start`) parameters:

```json
{
  "id": 1,
  "method": "thread/start",
  "params": {
    "cwd": "/path/to/repo",
    "approvalPolicy": "never",
    "ephemeral": true,
    "developerInstructions": "You are a non-interactive child session managed by a parent agent. Do not invoke AskHuman; return questions or results directly to the parent."
  }
}
```

- **Why `mcp_servers.askhuman={command="false",enabled=false}`**: Do not pass only `-c mcp_servers.askhuman.enabled=false` — on machines without `[mcp_servers.askhuman]` in `config.toml` (for example CLI mode), Codex fails startup with `invalid transport in mcp_servers.askhuman`. Including the placeholder `command="false"` starts cleanly whether or not AskHuman MCP is configured, while leaving the user's other MCP servers untouched.
- **Choosing `ephemeral`**:
  - `true`: Live sidebar status and activity timeline only; leaves no history file under `~/.codex/sessions`.
  - `false`: Persisted thread; clicking the child in the sidebar also shows recent transcript events loaded by the console reader (bounded to 2 MiB / 2,000 events) and supports `thread/resume`.

### Recipe B: `codex app-server` completely hidden (no sidebar entry)

Add `--disable hooks` to Recipe A (no `ASKHUMAN_PARENT_SESSION_ID` needed):

```bash
ASKHUMAN_SILENT=1 \
codex app-server --stdio \
  --disable hooks \
  -c 'mcp_servers.askhuman={command="false",enabled=false}'
```

### Recipe C: Running any other Agent CLI or automation script silently

```bash
# Silent only (not nested under a parent)
ASKHUMAN_SILENT=1 <agent-command> ...

# Silent and nested under a parent session for observability
ASKHUMAN_SILENT=1 \
ASKHUMAN_PARENT_SESSION_ID="<parent-session-id>" \
ASKHUMAN_SUB_LABEL="review" \
<agent-command> ...
```

---

## 4. Capability Probing (`AskHuman --capabilities`)

Before launching child Agents, external orchestrators or wrappers can probe whether the installed AskHuman supports silent sessions using the lightweight read-only command `AskHuman --capabilities` (in-memory JSON, no daemon connection, no Keychain access, millisecond latency, and not blocked by `ASKHUMAN_SILENT=1`):

```bash
AskHuman --capabilities
```

When supported, it exits `0` and prints JSON:

```json
{
  "version": "0.23.1",
  "features": {
    "silentSession": {
      "env": "ASKHUMAN_SILENT",
      "parentSessionIdEnv": "ASKHUMAN_PARENT_SESSION_ID",
      "subLabelEnv": "ASKHUMAN_SUB_LABEL",
      "retainsLifecycle": true
    }
  }
}
```

> Always pass the `--`-prefixed `--capabilities` flag: older AskHuman builds immediately reject unknown `--` flags with `exit 1` and **never open a popup or contact the daemon**.

### Recommended Fallback Strategy

1. `AskHuman` is not on `PATH`: AskHuman is not installed; no special handling needed.
2. Run `AskHuman --capabilities`. If it exits `0` and `features.silentSession` is truthy: use **Recipe A (hybrid observability mode)** — keep hooks enabled, set `ASKHUMAN_SILENT=1` (plus optional `ASKHUMAN_PARENT_SESSION_ID` / `ASKHUMAN_SUB_LABEL`), and disable AskHuman MCP.
3. Otherwise (older AskHuman versions predating silent mode): fall back to **Recipe B (fully hidden mode)** — pass `--disable hooks` and disable AskHuman MCP to prevent hook and MCP popups (note that older builds lack the CLI silent guard and cannot block direct shell invocations of `AskHuman`, so keep the prompt instruction not to invoke it).

---

## 5. Edge Cases

- **Missing parent ID / cycle**: The daemon ignores the tree attachment (or the desktop sidebar falls back to displaying the session at the top level) without affecting `ASKHUMAN_SILENT=1` suppression. Cross-project children on the same host can remain nested under their parent with their own working directory shown.
- **Setting `ASKHUMAN_PARENT_SESSION_ID` without `ASKHUMAN_SILENT=1`**: Does not trigger silent tree attachment (preventing interference with `agents spawn` `PendingSpawn` lineage binding and preventing bypass of collaboration authorization).
- **Obtaining the parent session ID**: A parent session can read its own host variable (such as `CODEX_THREAD_ID` for Codex or `CLAUDE_CODE_SESSION_ID` for Claude Code), or an external orchestrator can record the ID at launch or query `AskHuman agents list --json`.
