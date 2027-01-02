# Environment Variables

[简体中文](./environment-variables.md) | English

| Variable | Purpose | Legacy alias |
| --- | --- | --- |
| `ASKHUMAN_ENV_SOURCE_NAME` | Custom "source name": the popup title and channel message headers change from the default `the Loop` to your value (e.g. `Question from Agent`) | — |
| `ASKHUMAN_BINARY` | Absolute path to a binary that program integrations (the npm package) should prefer, handy for custom / test builds | `HUMANINLOOP_BINARY` |
| `ASKHUMAN_FEISHU_DEBUG` | When set to a non-empty value other than `0`, writes Feishu long-connection diagnostics to `~/.askhuman/feishu-debug.log` | `HUMANINLOOP_FEISHU_DEBUG` |
| `ASKHUMAN_SILENT` | When set to `1`, `true`, `yes`, or `on`, silences all human-facing AskHuman interactions for the session (no protocol injection, hidden/refused MCP and CLI, suppressed Stop/PermissionRequest/AskUserQuestion/failure cards; overrides the Codex delegated-run preference) while keeping lifecycle reporting intact | — |
| `ASKHUMAN_PARENT_SESSION_ID` | When paired with `ASKHUMAN_SILENT=1`, attaches the silent session as a read-only nested child under the specified parent session in Desktop and iOS (without granting inbox supervision) | — |
| `ASKHUMAN_SUB_LABEL` | Optional short label paired with `ASKHUMAN_PARENT_SESSION_ID`, shown on the Desktop sidebar and iOS session row | — |

> The legacy variable names in parentheses are still recognized for a smooth migration.

## Using with `codex app-server` (non-interactive child + parent tree observability)

To launch a parent-controlled `codex app-server` child session (with `turn/steer` support) that stays observable under the parent session in Desktop/iOS without disturbing the human, keep Codex hooks enabled, disable AskHuman MCP, and pass `ASKHUMAN_SILENT=1`:

```bash
ASKHUMAN_SILENT=1 \
ASKHUMAN_PARENT_SESSION_ID="<parent-session-id>" \
ASKHUMAN_SUB_LABEL="worker" \
codex app-server --stdio \
  -c 'mcp_servers.askhuman={command="false",enabled=false}'
```

- Passing `{command="false",enabled=false}` instead of only `enabled=false` passes Codex config validation even when `[mcp_servers.askhuman]` is absent from `config.toml`, and avoids spawning the AskHuman MCP process.
- To hide the session from lifecycle reporting and the sidebar completely as well, add `--disable hooks`.
- External orchestrators can probe `AskHuman --capabilities` (in-memory JSON; older builds exit 1 without popping up) and check `features.silentSession` before enabling hybrid mode, falling back to `--disable hooks` otherwise. See [silent-sessions.en.md](./silent-sessions.en.md) for full details.
