# 环境变量

简体中文 | [English](./environment-variables.en.md)

| 变量 | 作用 | 兼容旧名 |
| --- | --- | --- |
| `ASKHUMAN_ENV_SOURCE_NAME` | 自定义「来源名」：弹窗标题与各渠道消息头由默认的 `the Loop` 改为指定名称（如 `Question from Agent`） | — |
| `ASKHUMAN_BINARY` | 程序集成（npm 包）时优先使用的二进制绝对路径，便于自定义 / 测试 | `HUMANINLOOP_BINARY` |
| `ASKHUMAN_FEISHU_DEBUG` | 设为非空且非 `0` 时，写飞书长连接诊断日志到 `~/.askhuman/feishu-debug.log` | `HUMANINLOOP_FEISHU_DEBUG` |
| `ASKHUMAN_SILENT` | 设为 `1` / `true` / `yes` / `on` 时，静默当前会话的所有人类交互（不注入协议、隐藏并拦截 MCP/CLI、跳过 Stop/PermissionRequest/AskUserQuestion/失败确认弹窗，优先级高于 Codex 委派运行开关），同时保留生命周期上报 | — |
| `ASKHUMAN_PARENT_SESSION_ID` | 与 `ASKHUMAN_SILENT=1` 搭配使用时，将静默会话作为只读子节点缩进挂载到指定的活跃父会话下方（不自动授予监督收件箱权限） | — |
| `ASKHUMAN_SUB_LABEL` | 搭配 `ASKHUMAN_PARENT_SESSION_ID` 使用的可选短标签（展示在桌面端侧边栏与 iOS 卡片上） | — |

> 括号中的旧变量名仍被识别，方便平滑迁移。

## 与 `codex app-server` 配合使用（非交互子会话 + 父子树观测）

如果需要用 `codex app-server` 启动受父 Agent 控制的非交互子会话（支持 `turn/steer` 等控制），建议保留 Codex hooks 以便在 AskHuman 桌面端/iOS 的父会话下实时观测进度，同时关闭 AskHuman MCP 并开启 `ASKHUMAN_SILENT=1`：

```bash
ASKHUMAN_SILENT=1 \
ASKHUMAN_PARENT_SESSION_ID="<parent-session-id>" \
ASKHUMAN_SUB_LABEL="worker" \
codex app-server --stdio \
  -c 'mcp_servers.askhuman={command="false",enabled=false}'
```

- 传 `{command="false",enabled=false}`（而非仅 `enabled=false`）可在目标环境未配置 `[mcp_servers.askhuman]` 时同样通过 Codex 配置校验，并避免拉起 AskHuman MCP 进程。
- 若希望连侧边栏生命周期上报也完全隐藏，额外加上 `--disable hooks` 即可。
- 外部编排器可先执行 `AskHuman --capabilities`（纯内存 JSON，老版本自动 `exit 1` 不弹窗），根据 `features.silentSession` 决定启用混合模式还是降级为 `--disable hooks`。详细用法见 [silent-sessions.md](./silent-sessions.md)。
