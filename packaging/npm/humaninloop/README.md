# askhuman

English | [简体中文](https://github.com/Naituw/AskHuman/blob/main/README.zh-CN.md)

**A better way for Agents to ask — and for you to answer.**

AskHuman is a human-in-the-loop interface for your Agents. When an Agent needs a decision, an approval or its next task, it calls `AskHuman`: the request arrives in AskHuman on your desktop, and your reply goes straight back to the Agent. Away from your desk, the same request can be answered from your iPhone or a chat app (Telegram, Slack, DingTalk, Feishu).

<p align="center">
  <img src="https://media.githubusercontent.com/media/Naituw/AskHuman/main/assets/hero-en-light.webp" alt="The AskHuman window: requests from six Agents waiting in the sidebar; the open one is an Agent's message with a chart and two annotations, followed by a question with a recommended answer" width="800">
</p>

This package ships the single `AskHuman` executable through per-platform subpackages: installing fetches only the binary for your platform. Features, setup guides and documentation are in the [project README](https://github.com/Naituw/AskHuman#readme).

## Standalone use

```bash
npm i -g askhuman
AskHuman setup                                # connect your Agents (--text: terminal version)
AskHuman "Is it working?" -o! "Yes" -o "No"   # try it
```

`AskHuman setup` takes about two minutes. It connects your Agents (Cursor, Claude Code, Codex, Grok, Pi, Antigravity, DeepSeek Harness) and, if you want, answering from your iPhone or a chat app. It lists the files it will change before changing them, and you can run it again at any time.

## As a dependency (programmatic use)

```bash
npm i askhuman
```

```js
import { getBinaryPath, isAvailable } from "askhuman";
import { spawnSync } from "node:child_process";

if (!isAvailable()) {
  // Binary not in place: skip the confirmation step rather than block the flow
} else {
  const args = ["Continue?", "-o", "Continue", "-o", "Stop"];
  const r = spawnSync(getBinaryPath(), args, { encoding: "utf8" });
  if (r.status === 3) {
    // No usable channel in this environment: degrade gracefully
  } else if (r.status === 0) {
    // Answered or cancelled: parse the result blocks in r.stdout
    console.log(r.stdout);
  }
}
```

`getBinaryPath()` resolution order: env var `ASKHUMAN_BINARY` (legacy `HUMANINLOOP_BINARY` still works) → platform subpackage → system `PATH`.

## Exit code contract

| Exit code | Meaning |
|---|---|
| `0` | Got an answer, or the user cancelled (reported in `[status]`) |
| `3` | No usable channel (the window can't open and no remote channel is configured) — downstream should degrade |
| `1` | Other error |

stdout contains only the result blocks (`[selected_options]`, `[user_input]`, `[files]`, `[user_annotations]`, `[status]`); all logs and errors go to stderr.

## Platforms and system dependencies

macOS (Apple silicon and Intel), Windows (x64) and Linux (x64).

> On Linux the window needs system WebKitGTK (e.g. `libwebkit2gtk-4.1`). If it is missing and a remote channel is configured (iPhone app, Telegram, Slack, DingTalk or Feishu), AskHuman uses that channel automatically; if none is available, it signals degradation with exit code `3`.

More in the project repo: <https://github.com/Naituw/AskHuman>
