# DeepSeek Harness integration

[简体中文](./deepseek-harness-setup.md) | English

AskHuman integrates with DeepSeek Harness (`dsh`) through **one dsh plugin** plus a block of interaction rules: the hosts that use the same dsh home share the plugin (what was tested is listed under "Platform and client scope" below). Session tracking, interjections, permission approvals, the ask-question takeover, messages from the console and new tasks all go through the plugin, which stays connected to AskHuman through a bridge process that AskHuman starts.
DeepSeek Harness is currently a preview (`@deepseek-ai/dsh`).
Open **Settings → Agents → DeepSeek Harness** and pick one of three mutually exclusive modes:

| Mode | Behavior |
| --- | --- |
| **CLI** (recommended) | Installs the plugin and the interaction rules (the agent calls the AskHuman command line) and raises the per-call timeout cap of the bash tool to 24 hours. |
| **MCP** | Installs the plugin and the interaction rules, and adds an `askhuman` server to dsh's MCP client (tool-call timeout 24 hours). |
| **Not integrated** | Removes every artifact AskHuman manages. |

CLI is recommended because the session is attributed exactly: the command line runs in the session's own environment and carries the session's identity, so AskHuman can pin a question to that session. In MCP mode dsh does not pass the host environment to an MCP server, so before each call to an AskHuman MCP tool the plugin registers the session with AskHuman over a side channel; that attributes it just as well, with one more link in the chain.

You can also switch from the command line:

```bash
AskHuman agents mode dsh cli
AskHuman agents mode dsh mcp
AskHuman agents mode dsh none
AskHuman agents mode dsh
AskHuman agents update dsh
```

## What AskHuman writes

Everything lives in the dsh home (`~/.dsh` by default), and AskHuman only changes its own part:

| File | Content |
| --- | --- |
| `AGENTS.md` | A managed block with the interaction rules; everything outside the block is left untouched. |
| `askhuman/plugin.mjs` | The plugin AskHuman generates; rewritten only when its content changes. |
| `cordis.patch.yml` | A managed block in the machine-local patch file: the plugin reference; CLI mode adds the 24-hour timeout cap of the bash tool, MCP mode adds the `askhuman` MCP client row. |

The patch file is yours: nothing outside the block is changed. If its top level is not a block-style list, it uses YAML document markers, or it already has rows with the ids `askhuman-plugin`, `askhuman-mcp` or `bash-sandbox` outside the block, AskHuman reports a conflict and leaves the file as it is instead of merging.

## What the plugin does

| Capability | Default | Notes |
| --- | --- | --- |
| Lifecycle tracking | On | Sessions appear in the Agent console with "working / idle" and a title; it can be turned off separately in Settings. |
| Permission approvals | On | dsh permission requests are answered through AskHuman (popup, phone or IM); while AskHuman is not connected or cannot answer, dsh asks as usual. A plugin earlier in its chain may decide first. |
| Ask-question takeover | On | When the model uses dsh's built-in question tool, the question is answered in the AskHuman popup or IM instead; dismissing the card tells the model and lets it ask again. Questions dsh shows with a countdown, and its own approval prompts, stay in dsh. |
| Confirm on completion or error | On | Asks whether to continue or end when a turn completes naturally, and shows a handling card when a turn finally errors; can be turned off in Settings. |
| Sub-agent guard | On | dsh sub-agents do not call AskHuman: they are told they are sub-agents, and their calls are blocked. |
| Context recovery | On | After a session is compacted, the next request reminds the model of the interaction rules again. |
| Interjections | With lifecycle | A message sent from the console, the phone or IM to a "working" session is delivered at its next tool call: that one call is held back and the model reads your words in the reason. |
| Session titles | On | When the Agent names a conversation (`AskHuman agents title`, or `set_session_title` over MCP), a connected host writes the title into dsh's own session list: it shows at once and survives a restart. With no connected host the title shows in AskHuman and the terminal only. Turn off "Show the title in the Agent's own interface" under Settings → Agents → Behavior → Session titles to stop it. |

In CLI mode, once the bash tool's timeout cap is 24 hours, dsh blocks an AskHuman call whose timeout is too small and tells the model to retry with `timeoutMs: 86400000`. The dsh shell sandbox only lets a command write inside the workspace, so the plugin grants every session one more writable directory: the folder where AskHuman keeps the full text for `--show-last`. That is the whole grant the command line needs to ask and to run `--show-last` in the sandbox. Operations such as `AskHuman todo add/done`, which write to AskHuman's state directory, are outside the grant and are handled by dsh's own sandbox permission prompt when needed.

## Sessions

- **Agent console**: dsh sessions show up in the Agent console and the phone app; the activity of a sub-agent is attributed to the session that started it. The plugin mirrors the conversation into a transcript AskHuman can read, kept under `state/dsh/transcripts` in AskHuman's state directory; the title, history and details come from it.
- **Messages from the console**: to a "working" session they are delivered as an interjection (above); to an "idle" or finished session AskHuman asks a connected host to put the message into the session (a finished session is resumed). The host that owns the session comes first, then other hosts that use the same dsh home. Attachments are named by file path in the message text. When no host is available the message is not sent and the reason is shown.
- **Connected hosts**: Settings lists every connected DeepSeek Harness with what it can do (send messages, create tasks, list models, rename a session); when one thing is missing only that one feature is switched off.

## Creating tasks

The Mac "New task" window, the phone's "New task" and the IM `/new` command work as for the other agents. DeepSeek Harness has two routes; **Settings → Agents → DeepSeek Harness → Default runtime** chooses which one is tried first:

- **Prefer a running DeepSeek Harness** (default): a connected host creates the task itself and it shows up in its own window. When the folder is not a dsh project yet, AskHuman registers it as one first.
- **Prefer dsh web (terminal)**: AskHuman opens the system terminal running `dsh web` and creates the task there once it is up; you also see it live in dsh's own window.

This only decides which one is tried first: when it cannot be used, the other one is taken. Once a task is being created it is not moved to the other route; a problem is reported instead of being worked around. A retried create request gets the same session back, so a task is never created twice.

Permissions: "Agent default" leaves the preset to the host; YOLO starts the task in dsh's full-access preset (`danger-full-access`). The model list comes from the model catalog of a connected host; with no host connected (for example when you only use the terminal route) there is only "Default" until a host connects.

## A custom dsh home

AskHuman does not read the `DSH_HOME` environment variable to decide where to install. If you run dsh with another home, enroll it as an extra config directory and AskHuman installs and manages the plugin there just as it does for `~/.dsh`:

```bash
AskHuman agents profile add dsh <dir>
AskHuman agents profile list
```

## Capability probing, not version pinning

When the plugin starts it probes what dsh offers (permission and question hooks, session resume, task creation, the model catalog, sandbox grants and so on). When one thing is missing only that one feature is switched off and the rest keeps working, and Settings and `AskHuman doctor` say what is missing. AskHuman does not tie features to a dsh version: if a newer version probes as capable, the feature stays on.

## Platform and client scope

- The host contract (plugin hooks, events, session resume, the MCP client, sandbox grants) was observed and verified on macOS with `dsh web` from DeepSeek Harness 0.2.2-rc.5.
- The Desktop App, `dsh headless`, Linux and Windows use the same implementation but have not been exercised; this page does not claim they passed acceptance.
- The plugin does not guarantee that every dsh host offers every capability; check the behavior in the host you actually use.

## Unsupported capabilities

- Messaging a session while no host is online: at least one host with the plugin loaded is required.
- Taking over the questions dsh shows with a countdown and its own approval prompts: they stay in dsh.

## Switching modes safely and migration

When you switch modes, AskHuman only rewrites its own managed block and plugin file; your own content (the other rows of the patch file, the text outside the block in `AGENTS.md`) is left alone, and a conflicting patch row stops the change with a reported reason. Several files are not one atomic transaction.

If a switch reports an interrupted or incomplete update, check the state given in the error and retry the target mode explicitly:

```bash
AskHuman agents mode dsh cli
AskHuman agents mode dsh mcp
AskHuman agents mode dsh none
```

For the behavior contract see the [DeepSeek Harness integration spec](../specs/deepseek-harness-integration.md).
