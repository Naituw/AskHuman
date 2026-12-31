<p align="center">
  <img src="assets/banner.jpg" alt="AskHuman" width="800">
</p>

<p align="center"><a href="./README.md">English</a> | 简体中文</p>

# AskHuman

**让 Agent 更好地提问，让你更好地回答。**

AskHuman 是你与 Agent 之间的 human-in-the-loop 界面。Agent 需要你做决定、批准操作，或要领取下一个任务时，会调用 `AskHuman`：请求送达桌面上的 AskHuman 窗口，你的回复直接回到 Agent。不在电脑前时，也可以在 iPhone、Android 设备或聊天软件里回答。

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/hero-zh-dark.webp">
    <img src="assets/hero-zh-light.webp" alt="AskHuman 窗口：侧栏里是来自六个 Agent 的待答请求；打开的这条是 Agent 的消息（含图表和两处附注）和带推荐答案的提问" width="900">
  </picture>
</p>

## 亮点

- **丰富的消息渲染。** Markdown、表格、代码高亮、Mermaid 图表、本地图片和网页实时预览，直接在窗口里渲染，而不是终端里的一段纯文本。
- **结构化作答。** 一张表单可以放多个问题。选项会标出 Agent 的推荐答案并支持快捷键，快捷回复和自由输入始终可用。
- **附注与标注。** 在消息、Markdown / 代码附件，或渲染后的 HTML 页面里选中任意内容写下附注；在图片上画带编号的框、箭头和标记点。附注连同所指的内容一起回到 Agent。
- **附件。** 回复里可以附上图片、文件或文件夹；Agent 发来的附件（代码、Diff、Markdown、HTML）直接在问题旁边预览。

## 随处作答

同一个请求会送达你开启的各个渠道。你可以在手机 App、钉钉、飞书、Telegram 或 Slack 里作答，先回答的为准。你还可以查看 Agent 的进展、给运行中的会话发消息、新建任务。

**多设备互联**可以把多台 macOS、Windows 和 Linux 设备上的提问汇总到同一个收件箱。已配对设备之间的消息采用端到端加密。iPhone 和 Android 均可在同一 Wi-Fi 或私有网络下使用免 Broker 的**直连模式**，也可使用 MQTT Broker 跨网连接（前台同局域网自动协商加密直连加速，切网或退入后台无缝回退 Broker）；多台电脑之间的**关联设备**需要使用 MQTT Broker。

<p align="center">
  <img src="assets/overview.webp" alt="AskHuman 连接 Agent 与人：Agent 的一次命令调用，送达 AskHuman 窗口与各聊天软件" width="900">
</p>

## 支持的 Agent

Cursor · Claude Code · Codex · Grok · Pi · Antigravity · DeepSeek Harness

## 安装

```bash
npm i -g askhuman
AskHuman setup                                # 接入你的 Agent（约两分钟）
AskHuman "能用了吗？" -o! "能用" -o "不能用"  # 试问一句
```

`AskHuman setup` 会接入你的 Agent，可选地配置在手机或聊天软件里作答，并在改动任何文件之前先列出会改哪些文件。想添加 Agent 或渠道时可以随时再运行一次；已经打开的 Agent 会话需要重启，才会加载新的指令。

支持 macOS、Windows（x64）和 Linux（x64）。也可以从 [GitHub Releases](https://github.com/Naituw/AskHuman/releases) 下载对应平台的压缩包，把 `AskHuman` 放进 `PATH`。Linux 上的窗口依赖 WebKitGTK（例如 `libwebkit2gtk-4.1`）。在没有图形桌面的 Linux 服务器或 WSL 上，可以运行 `AskHuman setup --text` 完成设置。要远程启动交互式 Agent 任务，请安装 `tmux`。

Nix 用户（`x86_64-linux` 与 `aarch64-darwin`）可直接运行 `nix run 'git+https://github.com/Naituw/AskHuman.git?lfs=1' -- setup` 或用 `nix profile install 'git+https://github.com/Naituw/AskHuman.git?lfs=1'` 安装。Flake、Overlay、Home Manager 与开发环境配置见 [Nix 指南](packaging/nix/README.md)。

## 文档

- [设置](docs/wiki/settings.md) · [环境变量](docs/wiki/environment-variables.md)
- iPhone App：[接入](docs/wiki/ios-setup.md) · [使用说明](docs/wiki/ios-usage.md) · [下载](https://naituw.github.io/AskHuman/)
- [Android App 接入](docs/wiki/android-setup.md)
- 聊天软件：[钉钉](docs/wiki/dingtalk-setup.md) · [飞书](docs/wiki/feishu-setup.md) · [Telegram](docs/wiki/telegram-setup.md) · [Slack](docs/wiki/slack-setup.md)
- Agent：[Antigravity](docs/wiki/antigravity-setup.md) · [DeepSeek Harness](docs/wiki/deepseek-harness-setup.md)

## 进阶

Agent 通过命令行调用 AskHuman，你也可以直接用。`-o` 添加选项（`-o!` 标记推荐答案），`-q` 添加问题，`-f` 附带文件：

```bash
AskHuman "要部署到生产环境吗？" -o! "部署" -o "取消"
AskHuman -q "要跑测试吗？" -o "跑" -o "跳过" -f ./report.png
AskHuman --settings   # 设置
AskHuman --history    # 回复历史
```

`AskHuman --help` 列出全部选项；`--agent-help` 与 `--scripting-help` 分别说明面向 Agent 和面向脚本的用法。

要在代码里调用，安装 npm 包（`npm i askhuman`），再运行它解析出的二进制：

```js
import { getBinaryPath } from "askhuman";
import { spawnSync } from "node:child_process";

const args = ["继续吗？", "-o", "继续", "-o", "停止"];
const r = spawnSync(getBinaryPath(), args, { encoding: "utf8" });
// r.status：0 = 已作答或已取消，3 = 没有可用渠道，1 = 出错
// r.stdout：回答内容
```

## 参与开发

从源码构建需要 Node.js（含 pnpm）和 Rust 1.89 及以上。Windows 上用 `.\scripts\install-windows.cmd` 代替 `install.sh`。

```bash
pnpm install
./scripts/install.sh            # 构建并安装到 ~/.local/bin
./scripts/install-git-hooks.sh  # 检查提交信息与注释
pnpm test
```

提交遵循 Conventional Commits，代码注释使用英文。开发约定与架构说明见 [AGENTS.md](AGENTS.md) 和 [docs/architecture-invariants.md](docs/architecture-invariants.md)。

## 许可证

[MIT](LICENSE) © Naituw
