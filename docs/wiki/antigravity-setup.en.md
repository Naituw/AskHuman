# Antigravity integration

[简体中文](./antigravity-setup.md) | English

AskHuman integrates with Antigravity on macOS, Linux, and Windows using **one Antigravity plugin** for the interaction rules and lifecycle hooks (shared by the Antigravity app and the `agy` CLI), paired with an `askhuman_mcp` entry in global `~/.gemini/config/mcp_config.json` in MCP mode (which bypasses `[Plugin Policy]` gating during `agy` cold starts so MCP tools are ready on Turn 1).
Open **Settings → Agents → Antigravity** and select one of three mutually exclusive modes:

| Mode | Result |
| --- | --- |
| **MCP** (recommended) | Installs the plugin (rules and hooks) and registers `askhuman_mcp` in global `~/.gemini/config/mcp_config.json`. Works in the app and in `agy`. |
| **CLI** | Installs the plugin (rules telling the agent to call the AskHuman CLI, plus hooks) and removes `askhuman_mcp` / legacy `askhuman` from global `mcp_config.json`. The app's default sandbox may block command-line calls, and `agy`'s `run_command` moves blocking calls to background tasks after 10s, so it is not the recommended mode. |
| **None** | Removes the plugin AskHuman manages, removes `askhuman_mcp` (and legacy `askhuman`) from global `mcp_config.json`, and cleans up the shared rule that earlier versions left behind. |

You can use the same modes from the CLI:

```bash
AskHuman agents mode antigravity mcp
AskHuman agents mode antigravity cli
AskHuman agents mode antigravity none
AskHuman agents mode antigravity
AskHuman agents update antigravity
```

## The plugin

The plugin directory is:

```text
~/.gemini/config/plugins/askhuman/
```

It holds `plugin.json`, `rules/AGENTS.md` (the interaction rules), `hooks.json` (when lifecycle tracking is on), and AskHuman's ownership marker `.askhuman-managed`. The MCP server declaration lives in global `~/.gemini/config/mcp_config.json` rather than inside the plugin directory.
Antigravity hot-loads a plugin placed there with no registration, and `agy plugin list` shows it.

- **Lifecycle tracking**: the hooks report Antigravity sessions to AskHuman. They appear in the Agent console with a "working / idle" state and a title (the first user request). You can switch this off on its own in Settings.
- **Switching the plugin off inside Antigravity**: Antigravity records that in its own configuration. Turning the plugin off stops its rules and hooks while the global `askhuman_mcp` entry in `~/.gemini/config/mcp_config.json` remains independent (switch modes in AskHuman to remove the MCP entry). AskHuman only reads that switch and shows "the plugin is switched off in Antigravity" in Settings, `AskHuman agents` and `AskHuman doctor`; it never changes Antigravity's configuration.
- **Only AskHuman's own files**: plugin files are rewritten only when their content changes, and a file you edited counts as a conflict and stays as it is. Global `mcp_config.json` uses minimal JSONC edits so unrelated servers, comments, and formatting stay intact. Rewriting files does not restart a running MCP server or interrupt a pending question, but a changed `mcp_config.json` only reaches a server that starts afterwards, so restart Antigravity for that.

## First-use permission (MCP mode, app and `agy`)

MCP tools default to "ask" in Antigravity:

- **Antigravity app**: the first AskHuman call shows a native prompt—choose "Always allow", or add `askhuman_mcp/*` under **Settings → Permissions → MCP tools** (stored by the app as `mcp(askhuman_mcp/*)` in `~/.gemini/config/config.json`).
- **`agy` CLI**: run `/permissions` interactively, or add `"mcp(askhuman_mcp/*)"` to `permissions.allow` in `~/.gemini/antigravity-cli/settings.json` (precedence is `Deny > Ask > Allow`, and `toolPermission: "strict"` still prompts).

AskHuman reads both stores read-only (never writes them) and reminds you in Settings, `AskHuman agents`, and `AskHuman doctor` until a grant is seen.

## CLI mode and the rules

The rules tell the agent to invoke AskHuman directly:

```bash
AskHuman "Please confirm the next step"
```

AskHuman automatically identifies the Antigravity family from host-injected environment markers (`ANTIGRAVITY_CONVERSATION_ID` / `ANTIGRAVITY_AGENT`), with `agy` process-tree fallback for metadata commands such as `todo`, `away`, and `--show-last`, so no extra prefix flag is needed (the CLI still accepts `--caller-agent antigravity` for backward compatibility with older generated rules). If another agent runs inside a terminal that inherited Antigravity variables, the other agent's markers still take precedence.

CLI mode does not install a timeout Hook. Waiting depends on the command tool exposed by the selected Antigravity client: in `agy`, `run_command` caps synchronous waiting at 10 seconds and transitions longer blocking `AskHuman` calls to background tasks, delivering the reply via a completion notification (an asynchronous yield or background-task transition is not a human answer). The generated prompt tells the agent to wait for the host's completion notification rather than polling, and to inspect the task log or—when provided by the host—`manage_task Action=status` only if completion output is truncated or missing; it does not assume that IDE or extension tools share the same names, task IDs, parameters, or timeout controls. Use MCP mode for synchronous foreground waits without extra backgrounding turns.

## MCP mode

The `askhuman_mcp` entry in global `~/.gemini/config/mcp_config.json` (or `<gemini_root>/config/mcp_config.json` for extra `GEMINI_HOME` profiles):

```json
{
  "mcpServers": {
    "askhuman_mcp": {
      "command": "/absolute/path/to/AskHuman",
      "args": ["mcp"],
      "timeoutSeconds": 86400,
      "tools": {
        "ask": {
          "eager": true,
          "background": "off"
        },
        "show_last": {
          "eager": true
        }
      }
    }
  }
}
```

Keeping the server key `askhuman_mcp` preserves 100% compatibility with existing `mcp(askhuman_mcp/*)` permission grants, sidecar rules, and tool names (`mcp_askhuman_mcp_*`). Registering it in global `mcp_config.json` avoids `[Plugin Policy]` startup gating in `agy`, so the MCP server connects immediately on cold starts and is ready for Turn 1. `timeoutSeconds` is a configuration budget for the AskHuman server and also applies to connection and tool-list operations. It does not mean AskHuman has verified a real 24-hour human wait. Marking `ask` with `eager: true` and `background: "off"` and `show_last` with `eager: true` registers the two high-frequency tools upfront for direct synchronous foreground calls while keeping less-frequent tools lazy-loaded.

Both the plugin directory and global `mcp_config.json` refuse to overwrite symlinks (and Windows reparse points; on Unix, hard links and files owned by another user are also refused; an already-matching declarative symlinked `mcp_config.json` is treated as an idempotent no-op and left untouched); otherwise AskHuman reports a conflict and leaves them as they are. See [`antigravity_plugin.rs`](../../src-tauri/src/integrations/antigravity_plugin.rs) (plugin directory) and [`mcp_config.rs`](../../src-tauri/src/integrations/mcp_config.rs) (global MCP config) for the ownership and link-rejection contract.

## Sessions and history

AskHuman tells sessions apart by the **root conversation ID** the Antigravity host provides:

- In MCP mode every tool call carries the conversation the host injects, so `show_last` and history are scoped to the conversation, and a sub-agent belongs to its root.
- In CLI mode the conversation ID in the environment is only a candidate: `ask` and `--whats-next` pass it to the daemon, which trusts it only when a lifecycle hook has registered that conversation as live. `AskHuman --show-last` always refuses a project-wide fallback in CLI mode, so ask the human to confirm the earlier exchange again.
- A task with sub-agents shows one row, for the root conversation: AskHuman recognises the sub-agents from the parent's transcript and folds their activity into the root, and Stop confirmation and interjection apply to the root too.

## Stop confirmation, interjection and Watch

- **Confirm on finish**: enabled by default; toggle it in Settings → Agents → Antigravity or with `AskHuman agents stop antigravity on|off`. When the agent finishes a turn on its own, AskHuman raises a confirmation card: continue (optionally with a follow-up instruction) or end. An error, a cancellation or 24 hours without an answer all count as end. A task with sub-agents is asked once, after the whole task has finished; a sub-agent never raises a card of its own. It works in the app and in `agy`, and changing the switch rewrites the plugin files (the rules file is regenerated with it).
- **Interjection**: for a working conversation (app and `agy`), a message sent from the Mac console, the tray, the phone or IM `/msg` reaches the agent before its next model call; while the agent is running one long tool call it waits for that call to finish. A message to an idle or finished app conversation goes through an AskHuman sidecar into the original conversation. An `agy` conversation that runs in a Rex terminal takes messages too: while idle, AskHuman types the message into `agy`'s input box and presses Enter, exactly as you would; it does not send while the box holds a half-written draft of yours (`agy` has no way to put a draft aside, so it is never overwritten). While `agy` waits for a background command or timer, a queued interjection is not read until they end, so a message from the console's input box, the phone or IM is typed into the terminal in that state as well, and falls back to the interjection queue only when it cannot be typed (the Mac's interjection window, which replaces the whole queue, always uses the queue). An `agy` conversation outside Rex has no such path.
- **Watch**: the phone and the Mac console show the conversation's replies and tool steps live. Some models carry "thinking" text, which is shown as a labelled block.

## Creating tasks

Antigravity also appears in the new-task entry points (the phone, IM `/new`, the Mac New Task window). There are two routes, and "Default launch method" in **Settings → Agents → Antigravity** only chooses which is tried first; when it cannot be used, the other one is taken:

- **App** (macOS only): the task is created in the Antigravity app and sent automatically. The app has no public way to open a conversation in a folder of our choosing, so AskHuman uses the app's own **sidecar** mechanism: one small helper per folder, registered under `~/.gemini/config/sidecars/` with names starting `askhuman-`, which the app shows as projects of their own. You first have to **allow "AskHuman manages Antigravity sidecars" once** in Settings; until then AskHuman refuses clearly and creates nothing in secret.
- **agy (terminal)**: opens the system terminal and runs `agy -i <task>`. `agy` reports its working directory only for folders you trusted; in an untrusted folder the session still shows up, but without its folder.

Permissions:

- **Agent default** (App route): the task can only do what the folder's sidecar allows — AskHuman's own tools plus the rules you add for that folder in Settings; everything else is refused automatically. Grants you already made inside Antigravity are not touched.
- **YOLO**: on the App route AskHuman creates a wide-grant sidecar for the folder whose name carries "YOLO" (commands, file reads and writes, network and MCP are no longer asked about), marked "wide grant" in Settings and removable with one click; on the `agy` route it adds `--dangerously-skip-permissions`.

Manage sidecars from the sidecar list in Settings (connection state, rules, remove), or from the command line:

```bash
AskHuman agents sidecars
AskHuman agents sidecars remove <id>
AskHuman agents sidecars remove --all
```

At most 20 are kept. Conversations already created inside Antigravity belong to Antigravity, and AskHuman does not delete them for you. The model list in the entry points is the list of `agy models` (without `agy` it is just the three aliases Flash Lite / Flash / Pro).

## Platform and client scope

- The Antigravity plugin, lifecycle hooks, MCP server, and `agy` terminal task launch are supported on macOS, Linux, and Windows (on Windows, the plugin lives in `%USERPROFILE%\.gemini\config\plugins\askhuman\`, hooks execute through `cmd /s /c`, and binary discovery falls back to the official `%LOCALAPPDATA%\agy\bin\agy.exe` path when `PATH` has not been refreshed yet).
- The host contract (hook payloads, MCP metadata, plugin loading) was observed on macOS (Antigravity app 2.32.1 and `agy` 1.5.9) and Windows 11 (`agy` 1.6.0). Linux shares the implementation but has not been tested. This documentation does not claim hosted CI, IDE, or extension acceptance.
- The plugin does not guarantee that every Antigravity client reads the rules, exposes a command tool, or supports MCP. Check the behavior in the app or `agy` you actually use.

## Unsupported capabilities

Antigravity currently has no AskHuman integration for:

- native permission interception
- context recovery hooks
- Fork
- App task creation on Windows and Linux (sidecars and the App route are macOS only; Windows and Linux default to the `agy` terminal route)

## Switching modes safely, and migration

When switching modes or upgrading, AskHuman first validates plugin ownership and global `mcp_config.json`, then publishes global `~/.gemini/config/mcp_config.json` (`askhuman_mcp` in MCP mode while retiring legacy `askhuman`, or removing both in CLI/None) **before** updating the plugin and retiring any legacy plugin-embedded `plugins/askhuman/mcp_config.json`, and finally cleans up any earlier standalone rule `~/.gemini/config/rules/askhuman-antigravity.md`. This ensures there is never a gap without MCP during upgrades; if you hand-edited an old plugin `mcp_config.json` or standalone rule, AskHuman keeps it and reports a conflict. Several files are not one atomic transaction.

If a mode switch reports an interrupted or incomplete update, inspect the reported state and retry the explicit target mode:

```bash
AskHuman agents mode antigravity mcp
AskHuman agents mode antigravity cli
AskHuman agents mode antigravity none
```

AskHuman refuses to overwrite a file that is a link, was edited outside AskHuman, or no longer matches the instance ledger's content or owner. See [`antigravity_plugin.rs`](../../src-tauri/src/integrations/antigravity_plugin.rs) for the ownership and staged-publication contract, and [Architecture Invariants](../architecture-invariants.md) for Antigravity runtime invariants (session titles, unified messaging, and collaboration).
