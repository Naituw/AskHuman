<p align="center">
  <img src="assets/banner.jpg" alt="AskHuman" width="800">
</p>

<p align="center">English | <a href="./README.zh-CN.md">简体中文</a></p>

# AskHuman

**A better way for Agents to ask — and for you to answer.**

AskHuman is a human-in-the-loop interface for your Agents. When an Agent needs a decision, an approval or its next task, it calls `AskHuman`: the request arrives in AskHuman on your desktop, and your reply goes straight back to the Agent. Away from your desk, you can answer on your iPhone, Android device or a chat app.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/hero-en-dark.webp">
    <img src="assets/hero-en-light.webp" alt="The AskHuman window: requests from six Agents waiting in the sidebar; the open one is an Agent's message with a chart and two annotations, followed by a question with a recommended answer" width="900">
  </picture>
</p>

## Highlights

- **Rich messages.** Markdown, tables, syntax-highlighted code, Mermaid diagrams, local images and live HTML previews are rendered in the window instead of arriving as plain text in a terminal.
- **Structured answers.** One form can hold several questions. Options show the Agent's recommended answer and have keyboard shortcuts, and quick replies and free text are always available.
- **Annotations.** Select any passage — in the message, in a Markdown or code attachment, or in a rendered HTML page — and attach a note. Mark up images with numbered boxes, arrows and pins. The notes go back to the Agent together with what they refer to.
- **Attachments.** Add images, files or folders to your reply. The Agent's own attachments (code, diffs, Markdown, HTML) open in a preview beside the question.

## Answer from anywhere

AskHuman sends each request to the channels you enable. You can answer in the mobile app, Telegram, Slack, DingTalk or Feishu. The first answer wins. You can also check on your Agents, message a running session or start a new task.

**Multi-Device Interconnect** brings questions from your macOS, Windows and Linux devices into one inbox. Paired devices exchange end-to-end encrypted messages. Both iPhone and Android can connect in **Direct mode** over Wi-Fi or a private network without a broker, or use an MQTT broker across networks (upgrading foreground LAN traffic to encrypted direct acceleration and falling back to the broker when moving off LAN); linking computers together requires an MQTT broker.

<p align="center">
  <img src="assets/overview.webp" alt="AskHuman connects Agents and people: a command call from the Agent reaches the AskHuman window and chat apps" width="900">
</p>

## Supported Agents

Cursor · Claude Code · Codex · Grok · Pi · Antigravity · DeepSeek Harness

## Install

```bash
npm i -g askhuman
AskHuman setup                                # connect your Agents (about two minutes)
AskHuman "Is it working?" -o! "Yes" -o "No"   # try it
```

`AskHuman setup` connects your Agents, optionally sets up answering from your phone or a chat app, and lists the files it will change before it changes them. Run it again whenever you want to add an Agent or a channel, and restart Agent sessions that were already open.

AskHuman runs on macOS, Windows (x64) and Linux (x64). If you prefer a plain download, take the archive for your platform from [GitHub Releases](https://github.com/Naituw/AskHuman/releases) and put `AskHuman` on your `PATH`. On Linux the window needs WebKitGTK (for example `libwebkit2gtk-4.1`). For a headless Linux server or WSL without a desktop, run `AskHuman setup --text` and install `tmux` to launch interactive Agent tasks remotely.

On Nix (`x86_64-linux` and `aarch64-darwin`), run `nix run 'git+https://github.com/Naituw/AskHuman.git?lfs=1' -- setup` or install with `nix profile install 'git+https://github.com/Naituw/AskHuman.git?lfs=1'`. See the [Nix guide](packaging/nix/README.md) for flakes, overlays, Home Manager, and dev shells.

## Documentation

- [Settings](docs/wiki/settings.en.md) · [Environment variables](docs/wiki/environment-variables.en.md)
- iPhone app: [Setup](docs/wiki/ios-setup.en.md) · [Using the app](docs/wiki/ios-usage.en.md) · [Download](https://naituw.github.io/AskHuman/)
- [Android app setup](docs/wiki/android-setup.en.md)
- Chat apps: [Telegram](docs/wiki/telegram-setup.en.md) · [Slack](docs/wiki/slack-setup.en.md) · [DingTalk](docs/wiki/dingtalk-setup.en.md) · [Feishu / Lark](docs/wiki/feishu-setup.en.md)
- Agents: [Antigravity](docs/wiki/antigravity-setup.en.md) · [DeepSeek Harness](docs/wiki/deepseek-harness-setup.en.md)

## Advanced

Agents call AskHuman as a command, and so can you. `-o` adds an option (`-o!` marks the recommended one), `-q` adds a question and `-f` attaches a file:

```bash
AskHuman "Deploy to production?" -o! "Deploy" -o "Cancel"
AskHuman -q "Run the tests?" -o "Run" -o "Skip" -f ./report.png
AskHuman --settings   # settings
AskHuman --history    # reply history
```

`AskHuman --help` lists every option; `--agent-help` and `--scripting-help` describe the interfaces for Agents and for scripts.

To call it from code, install the package (`npm i askhuman`) and run the binary it resolves:

```js
import { getBinaryPath } from "askhuman";
import { spawnSync } from "node:child_process";

const args = ["Continue?", "-o", "Yes", "-o", "No"];
const r = spawnSync(getBinaryPath(), args, { encoding: "utf8" });
// r.status: 0 = answered or cancelled, 3 = no channel available, 1 = error
// r.stdout: the answer
```

## Contributing

Building from source needs Node.js with pnpm and Rust 1.89 or later. On Windows, use `.\scripts\install-windows.cmd` in place of `install.sh`.

```bash
pnpm install
./scripts/install.sh            # build and install to ~/.local/bin
./scripts/install-git-hooks.sh  # check commit messages and comments
pnpm test
```

Commits follow Conventional Commits and code comments are in English. Conventions and architecture notes are in [AGENTS.md](AGENTS.md) and [docs/architecture-invariants.md](docs/architecture-invariants.md).

## License

[MIT](LICENSE) © Naituw
