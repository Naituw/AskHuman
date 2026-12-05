# 独立弹窗模式软下线（`channels.popup.windowMode`）

> 状态：2026-12-05 用户确认采用方案 A（一步软迁 + 延迟删底层），第一阶段已实施；第二阶段底层清理登记在 [`docs/PROGRESS.md`](../PROGRESS.md)。
> 关联：[多请求统一作答窗口](popup-request-inbox.md)（D19–D20）、[弹窗预热](popup-prewarm.md)、[即时换新](daemon-live-update.md)。

## 1. 背景与决策

合并窗口（共享 Popup Host / `PopupInboxView`）已成为长期默认路径，留言、会话页、稍后回答与小窗等新能力均只建在合并窗口上。继续维护独立的冷热 Helper 进程池、多窗焦点仲裁与双套前端挂载路径成本高、收益低。

2026-12-05 经用户拍板，分两阶段下线独立窗口模式：

| 阶段 | 范围 | 协议与兼容契约 |
|---|---|---|
| **第一阶段（本版，面向用户软着陆）** | 所有新弹窗请求与预热一律走合并窗口；对普通用户隐藏设置开关与搜索项；仅对旧配置仍含 `windowMode = "independent"` 的用户在设置页显示一次性迁移提示（点「知道了」清除旧字段） | **不升 `PROTOCOL_VERSION`**（保持 6）；保留 `config.json` 对 `"windowMode": "independent"` 的容忍解析；保留已在途旧独立窗的恢复与收尾通路 |
| **第二阶段（隔 1–2 个版本后）** | 删除剩余后端/前端独立窗代码（`popup/independent` 恢复点、`handle_gui` / `serve_gui` / `serve_confirm_gui`、`popup_focus`、`app/mod.rs` 独立弹窗路径、`App.vue` 独立 `PopupView` 挂载路由） | 历史 IPC 变体（`ClientMsg::GuiHello` / `ClientMsg::GuiWarmReady` 等）在后续需要升 `PROTOCOL_VERSION` 时一并清理，不为此单独升协议号 |

## 2. 第一阶段行为契约

### 2.1 配置与持久化（`src-tauri/src/config.rs`）

- `PopupChannelConfig.window_mode` 继续接受 `"merged"`、`"independent"` 与缺省值（默认 `Merged`），旧 `config.json` 不报错。
- 序列化采用 `skip_serializing_if = "PopupWindowMode::is_merged"`：
  - 未点「知道了」前修改其他设置时，`"windowMode": "independent"` 保持原样写回，不会把迁移提示静默吞掉。
  - 点击「知道了」将 `windowMode` 重置为 `"merged"` 并保存后，`config.json` 中不再写出 `"windowMode"` 字段，提示永久消失。

### 2.2 Daemon 派发、预热与换新安全（`src-tauri/src/daemon/runtime/`）

- **新请求派发**：`dispatch_interaction_popup` 先检查 `inbox::retained_popup(&entry)`（若为热更新前已在途的旧独立窗口则保持原窗口），否则**一律**路由到 `dispatch_inbox_popup`（合并 Popup Host），忽略 `channels.popup.window_mode`。
- **弹窗预热**：所有预热入口一律预热合并 Popup Host（`prewarm_inbox`），不再启动独立热实例（`--popup --warm`），移除独立 `warm_pool` / `spawn_gui_helper` / `spawn_warm_helper`。
- **旧独立热实例连接**：保留 `ClientMsg::GuiWarmReady` 与 `ClientOperation::WarmPopup` 路由（不破坏 IPC 兼容）；收到来自旧二进制的待命热连接时直接关闭连接，让旧热进程随 EOF 干净退出，释放 WebView 内存。
- **在途旧独立窗恢复**：保留 `popup/independent` 恢复点、`inbox::retained_popup`、`inbox::reconnect_popup`、`handle_gui` / `serve_gui` / `serve_confirm_gui` 与 `popup_focus`，确保热更新时正在作答的旧独立窗可继续提交答案或取消，不丢草稿。
- **配置热重载**：`on_config_changed` 不再因 `window_mode` 变化回收正在运行的合并 Popup Host（点击「知道了」清掉旧字段时无感、不重启宿主）。

### 2.3 设置界面与搜索（`src/views/settings/`）

- 删除「通用 → 弹窗行为」中的「提问窗口模式」分段开关（合并窗口 / 独立窗口）及对应说明文案。
- 删除设置搜索中的 `windowMode` 索引项。
- **一次性迁移提示**：仅当 `config.channels.popup.windowMode === 'independent'` 时，在「通用 → 弹窗行为」卡片顶部显示一条轻量提示条（信息态，无警告感）：
  - 中文：`独立窗口模式已下线，新的提问统一在合并窗口中打开，已打开的提问与草稿不受影响。` + 按钮 `知道了`
  - 英文：`Independent window mode has been retired. New questions now open in the merged window; any open questions and drafts stay intact.` + 按钮 `Got it`
- 点击「知道了」/「Got it」将 `config.channels.popup.windowMode` 设为 `"merged"` 并调用 `persist()`，提示条立即消失且不再重现。
- 对 `windowMode` 缺省或为 `"merged"` 的用户，不显示任何占位、提示或多余分割线。
