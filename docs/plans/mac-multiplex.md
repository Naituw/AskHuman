# 实施计划：Mac Multiplex（多 Mac 桌面互联与中控）

> 关联规格：[`docs/specs/mac-multiplex.md`](../specs/mac-multiplex.md)（决策编号 MX1–MX12）
> 取代关系：取代 2026-10-27 搁置的 [`docs/plans/mac-mesh.md`](mac-mesh.md)
> 执行模式：**Codex Lead**（Lead 负责架构把关、阶段拆分、独立交叉评审与门禁验收；Codex Workers 承担重度编码与专项审查；**未经用户审定本规格与计划，不写任何产品代码**）
> 工作区要求：开工前按 [`docs/agent-worktree-setup.md`](../agent-worktree-setup.md) 经 AskHuman 一次性确认执行位置（主工作树 vs 独立 Dev Worktree，例如 `HumanInLoop-multiplex` / `feat/mac-multiplex`；iOS 渠道不可预设，故不挂渠道预设）。

---

## 1. 代码落点总览

```text
src-tauri/src/
  ios/
    wire.rs                     增量（PROTO 保持 1）：DeviceKind、Hello 协商字段、peer.activity /
                                peer.* / transcript.get|page、popupKind、cancelReason、全局静音模式
    envelope.rs                 通用下行帧解析（支持 Mac 客户端解压与 asset.chunk 二进制 blob）
    crypto.rs                   derive_multiplex_keys（ah1-mesh 域分离，5×32B 互惠密钥 + 6 位 SAS）
    store.rs                    既有 state.json（仅手机，零变更）；新增独立 multiplex_state.json
                                （Mac 信任记录、hosts、durable invites/joins、终结 ticket 防重放集、
                                peer_outbox、Origin 持久终态结果环、remote_drafts 索引），杜绝降级提权
    multiplex/                  纯逻辑层（不依赖 Daemon，100% 单元测试覆盖）
      mod.rs
      invite.rs                 ahmac1. 邀请码编解码、broker+account 指纹 bf 校验、分子话题保留消息窗
      view.rs                   无损无原附件字节 Mac 视图、双限判定（解压 ≤512 KiB 且压缩 ≤128 KiB）
                                与有界分块传输 request.body.get / request.body.chunk
      presence.rs               加密 peer.activity 外推、过期失效与逐请求在席抑制判定
    gateway/
      mod.rs                    同体 Actor：双订阅（u/{self} + d/{self} + s/+ + p/{ticket}）与分流
      mac_pairing.rs            持久化异步配对状态机（Waiting/Requested/Approved/Contested/…）
      peer_host.rs              Host 侧 Mac 支持（无损视图、Mac 协商压缩、peer.activity 接收、
                                批准卡 phone-only 受众强制过滤、Watch 去 fg 门禁、transcript.get）
      peer_client.rs            Peer Client 状态机（对标 Swift PhoneEngine：每 Origin 独立
                                hello/epoch/rev/resync、请求/留言/确认/附件/上传/待办/Agents/
                                Watch/Transcript/插话/新建任务/Away 与幂等发件箱）
      requests.rs               增量：手机路径零回归 + Mac 压缩直推 + 批准卡前置立即推策略
      agents.rs · watch.rs      增量：Follow 推送纳入在席抑制；Mac Watch 按在线+hello 放行
      hostapi.rs                Host 回调扩展（远端镜像、远端 Agents/Watch/Away、批准卡异步决定）
  channels/
    ios.rs · confirm.rs         纯 Mac（零手机）启用适配；批准卡 phone-only 投递；Mac 赢家标识
  daemon/
    request.rs                  InteractionEntry::Remote(Arc<RemoteEntry>) + 独立 (hostId, reqId)
                                索引表；registry-owned 多面批准卡构造器（不改旧 create_internal_confirm）
    runtime/
      ios_multiplex.rs          RemoteBridge（远端镜像 ↔ Popup/Console/Tray/Capsule 桥接与隔离）
      inbox.rs                  远端入队、提交路由、ACK 匹配、跨 Mac Cancel All、换新前镜像恢复
      mod.rs                    闲退守卫（不进 active_count/begin_drain）；Mac 赢家→popup 活跃槽映射；
                                IM 无头兜底纳入在线接收对端
      subs.rs                   Console 专属多 Mac Agents 聚合投影（严禁回流 agents_snapshot_for_gui）
      away_ops.rs · away.rs     Origin 侧全局静音模式（含未来会话）与跨 Mac Away 扇出聚合
      live_update.rs            SQLite 元数据中的独立版本化 multiplex_checkpoint 落盘与恢复对账
  ipc/mod.rs                    Desktop IPC PROTOCOL_VERSION 6 → 7（携带 target_host / hostId /
                                Mac 配对与控制消息），同步更新 overview.md 与 daemon-graceful-drain.md
  commands.rs                   桌面命令按 hostId 路由（弹窗提交/待办/附件、Watch/Transcript/插话/
                                新建任务/Skills、全局 Away、Mac 邀请/加入/批准/暂停/重命名/撤销）
  app/
    popup_inbox.rs              以不透明 UI 键承载 (hostId, originRequestId)，显式 thisDesktopWon
    attachment_owner.rs         远端附件按 (window, uiKey, idx) 解析→asset.get→私有只读临时文件
    popup_draft.rs              接收方独立远端草稿存储（hostId + trustedSession + originFingerprint）
    gui_host.rs · tray_menu.rs  托盘菜单纳入稳定 hostId 签名与 ID（各 Mac 状态/暂停开关/Away）
    away_capsule.rs             跨 Mac 等待中聚合（携带 (hostId, requestId)），欢迎回来保本机输入
  cli/ios_cmd.rs                增量 channel ios mac invite|join|approve|pause|resume|rename，devices 类型列

src/
  lib/types.ts · lib/ipc.ts     Host 身份类型、Mac 设备与邀请状态、多 Mac Console/Away/NewTask 协议
  views/PopupInboxView.vue · views/popup/*
                                统一 UI 键、按 (hostId, project) 分组、Mac 徽标与顶部筛选、会话页按
                                (hostId, project, agentKind, sessionId) + (originSequence, reqId) 排序、
                                共享顶部目标 Mac 高亮条、wireIndex 提交、远端附件只读预览与路径门禁、
                                远端待办防双拼、跨 Mac 全部取消与部分失败提示
  views/AgentsView.vue · views/console/*
                                hosts[hostId] 状态切片、默认「全部 Mac」聚合（Mac → 项目 → 会话）、
                                顶部筛选器、Watch 代次防串帧、远端 Transcript 分页、远端 InteractSlot
                                等 ACK 清草稿、仅本机挂载 DiffBar、跨 Mac AwayBanner/AwayMenu
  views/NewTaskView.vue · views/newtask/*
                                顶部目标 Mac 选择器、切机重置目录并保留任务文本、按 hostId 隔离偏好与回执
  views/settings/IosChannelCard.vue · useIosChannel.ts · useSearch.ts
                                升级为「多设备互联（iOS & Mac）」，保留 channel-ios/#start/手机清单/指南；
                                Daemon 持有 Mac 24h 邀请态（关页不取消）；手机/Mac 双栏设备列表

ios/Fixtures/multiplex-v1/      Rust 专用密钥向量、邀请码与 Mac 增量消息夹具（wire-v1 零改动）
```

---

## 2. 分阶段实施路线与门禁（P0 → P7）

每阶段严格执行：**编码实现 → 阶段自动化测试 + 零回退检查 → 独立 Codex 评审（只读审查边界、并发与回归）→ 修复收口 → 分阶段本地提交**。所有长编译/测试前先跑 `node scripts/machine-health.mjs`。

### P0：预研门与契约锁定（不写产品代码）

- **产出**：`docs/investigations/mac-multiplex-p0.md`
- **核对清单**：
  1. **分子话题保留消息实测（EMQX / 本地 Broker）**：扩展 `LoopbackBroker` 完整支持 `p/{ticketId}/{req|res|done}/{claimId}`（`claim_id` 绑定 `(claimant_mac_id, claimant_ek)`）保留消息的发布、单过滤器 `p/{ticketId}/+/+` 订阅补收、覆盖与空载荷清除；并经用户授权用 `#[ignore]` 测试在真实 Broker（TLS 8883 + WSS 8084）验证子话题保留消息与容量限制。
  2. **Desktop IPC v7 完整消息表**：逐条列出新增/带 `target_host` 的消息与恢复连接版本门禁，确保旧 Daemon 绝不会误把远端操作当本机执行。
  3. **Live-Update Checkpoint 与兼容排空门禁设计**：确认复用 SQLite 既有元数据表存独立版本化 `multiplex_checkpoint`（不升 `SCHEMA_VERSION` 除非确需新表），并明确继任者能力检测与「在途远端表单阻止提前兼容排空、不阻止显式 `daemon stop`」的分离契约。
  4. **手机零破坏核验**：确认 `ios/Fixtures/wire-v1/` 与 Swift `AHProtocol` 解码器对新增可选字段与 Mac 专用消息类型的容忍度（`swift test --package-path ios/Packages/AskHumanKit`）。
  5. **测试台蓝图**：定稿 `TestMultiplex`（多台双角色 `IosGateway` Actor + 真实手机测试替身共用 `LoopbackBroker` 与虚拟时钟）以及双 Daemon + `ios/Tools/local-broker` 集成驱动。
- **门禁**：若发现任一底层硬伤（例如真实 Broker 禁用保留消息），立刻暂停并通过 AskHuman 上报证据与备选方案，不擅自变通。

### P1：双角色 Gateway 内核与持久化两两配对（Rust，无 UI）

- **交付**：
  - `ios/multiplex/invite.rs`（`ahmac1.` 编解码、`bf` 指纹、`claim_id` 派生、分子话题 `p/{ticket}/{req|res|done}/{claim_id}` 保留消息时间窗与 `MAX_ACTIVE_INVITES = 4`）、`crypto.rs` 互惠 5×32B 密钥派生与 `ios/Fixtures/multiplex-v1/crypto.json`。
  - 独立 `multiplex_state.json`（Mac 信任记录、hosts、持久化 `invites`/`joins`、终结 `ticket_id` 防重放表与钥匙串/回退存储），完全隔离既有 `state.json` 的 `phones`。
  - `gateway/mod.rs` 单连接双订阅（`u/{self}` + `d/{self}` + `s/+` + 活跃邀请子话题）及断线恢复；`envelope.rs` 下行通用帧与二进制 blob 解码。
  - `gateway/mac_pairing.rs` 完整异步配对状态机（支持两台零手机干净 Mac 自举启动与保活、严格交替上下线完成 `peer.done`、离线竞争 `contested`、保留消息清理、撤销与 `unpair`）。
- **测试门禁**：
  - `TestMultiplex` 回环测试：两台零手机干净 Mac 关闭设置页后严格交替上下线完成配对；任一阶段重启任一端 Daemon 恢复；离线双请求竞争 `contested`；Broker/账号指纹不一致拒发；过期 / 拒绝 / 重放已终结票据 / 撤销断钥；**新→旧版保存 `state.json`→重升级**断言 Mac 绝不变成 phone；日志零秘密断言；
  - **既有 `ios::` 全量单测与 `wire-v1` 夹具测试 100% 通过**。

### P2：Host/Peer 内容引擎、无损分块视图与加密在席抑制（Rust，无 UI）

- **交付**：
  - `ios/multiplex/view.rs`：从原始未截断视图构造无损 Mac 视图 + Mac 协商 DEFLATE + 双限门槛（解压 `≤ 512 KiB` 且压缩 `≤ 128 KiB`）+ 超限有界分块传输 `request.body.get` / `request.body.chunk`（不经 `fit_view` 截断）+ `popupKind` + `wireIndex` + `cancelReason`。
  - Origin 持久终态结果环（500 条 / 7 天）与 `hello.heldRequestIds` 重连结果补发（跨 Origin 重启仍能区分 `caller_disconnected` / `user_cancelled` / `answered_elsewhere`）。
  - `ios/multiplex/presence.rs` + `peer_host.rs`：加密 `peer.activity` 收发、本地时钟外推与 90s TTL、逐请求准入的在席抑制（零合格对端时保持既有手机 3s 无 ACK 兜底零回归）、`request.seen` 联动。
  - `gateway/peer_client.rs`：完整 Rust 版多 Mac 客户端状态机——收件箱（提问/留言/离开汇报/权限/Stop、epoch/rev/resync、提交发件箱幂等重发）、大正文分块拉取、附件 `asset.get` 分块拉取与回复 `upload.*`、请求待办 `todo.list/op`、Agents 快照/增量、Watch 订阅、Transcript 分页（`transcript.get/page`）、插话、新建任务（`task.options/skills/create/status`）、Away/Mute 读写。
  - `gateway/watch.rs` 解除 Mac 对端对 `fg == 1` 与 `receivePaused` 的阻断；`peer_host.rs` 强制批准卡仅对 `state.json` 手机受众暴露与可表决，并在前置立即推手机。
- **测试门禁**：
  - 解压上限与压缩上限双侧边界测试（含 600 KiB 高压缩比文本走分块不超 512 KiB 解压限制）、Phone 请求正文保持未压缩回归（`tests_reduction.rs`）；
  - **纯手机零对端回归门禁**：Origin 本机正在打字 + 前台手机 3s 无 ACK 时照常触发兜底推送；
  - 双角色多 Mac + 手机同连回环：在席抑制（含 `D=0`、暂停、休眠、stale epoch、第 31 条超限请求不抑制推送与 IM 兜底、批准卡立即推）、明文 presence 零空闲字段断言；
  - 接收方休眠 + Origin 重启后重连准确识别三种取消/终态原因；
  - 暂停接收 A 后仍可在 A 上开启 Watch / Transcript / Interject / New Task。

### P3：Daemon 远端注册表、批准卡、活跃槽、换新恢复与 IPC v7

- **交付**：
  - `daemon/request.rs`：`InteractionEntry::Remote(Arc<RemoteEntry>)` 与 `(hostId, originRequestId)` 独立表（完全隔离本机 waiter 计数、去重表、历史写入、本机待办出队、`ask-received` hook）；新增 registry-owned 多面批准卡构造器（保持旧 `create_internal_confirm` 单面契约不变）。
  - `daemon/runtime/ios_multiplex.rs` + `inbox.rs` + `mod.rs`：远端请求/留言入队与提交路由、Mac 赢家→`popup` 活跃槽映射（Coordinator 保留 Gateway ID 以正常打断 Origin 本机弹窗）、IM 无头兜底修正、Daemon 闲退保活（不入 `active_count` / `begin_drain`）。
  - `daemon/runtime/subs.rs`：Console 专属多 Mac Agents 投影（严禁污染 `agents_snapshot_for_gui`）；`away_ops.rs`：Origin 全局静音模式 + 跨 Mac Away 扇出。
  - `daemon/runtime/live_update.rs`：独立版本化 `multiplex_checkpoint` 持久化、继任者能力检测、恢复对账与「不兼容继任者下有在途远端表单时阻止提前排空、但不阻止显式 `daemon stop`」门禁。
  - `ipc/mod.rs`：`PROTOCOL_VERSION` 6 → 7 + 恢复连接兼容门禁；`commands.rs` 接入目标 Mac 路由。
- **测试门禁**：
  - 完整 Daemon 级测试：多 Mac + 本机 + 手机并发抢答、活跃槽切换、隔离不变量逐项断言、批准卡双面表决与第三方 Mac 不可见、Daemon 即时换新（含在途草稿与未确认提交 + Origin 离线 + 旧版本兼容排空 + 显式停止）。
  - `cargo test` + `cargo clippy --all-targets -- -D warnings` 全绿。

### P4：统一多 Mac 作答窗口（Popup Inbox）、会话页与只读附件预览

- **交付**：
  - `app/popup_inbox.rs`、`app/popup_draft.rs`、`app/attachment_owner.rs`、`attachment_preview.rs`、`commands.rs`：统一不透明 UI 键、显式 `thisDesktopWon`、远端草稿独立存储、远端附件按需拉取至私有只读临时目录与自动清理、macOS 原生菜单与 Markdown 本地链接/图片路径隔离。
  - `PopupInboxView.vue` 与 `src/views/popup/*`：`(hostId, project)` 分组、Mac 徽标与侧栏 Mac 筛选条、会话页 `(hostId, project, agentKind, sessionId)` + `(originSequence, reqId)` 排序、共享顶部 `PopupFrame` 目标 Mac 警告条（覆盖 Stop 与权限）、`wireIndex` 提交、远端待办绑定（防双拼）、跨 Mac Cancel All（冻结集合 + 部分失败反馈 + 非阻塞串行队列）、唤醒快照批量合并提醒。
- **测试门禁**：
  - Vitest 覆盖同路径/同 ID/含冒号会话 ID 跨机碰撞、晚到早序号留言、离开汇报、128 KiB 自动补齐、远程 ACK/失败/重试、远端待办、只读附件门禁、筛选与小窗/Cancel All 交互；
  - 扩展现有 Chromium 弹窗回归脚本（`scripts/development/popup-request-page-verify-browser.mjs`）验证焦点、布局与远端表单行为；
  - **用户阶段 Gate（建议）**：演示双 Dev Instance 真实弹窗窗口（含会话页、权限卡、远端附件预览），确认核心作答体验后再推进 P5–P6。

### P5：多 Mac Agents 控制台、Watch、插话、新建任务与全局离开模式

- **交付**：
  - `AgentsView.vue` 与 `src/views/console/*`：`hosts[hostId]` 切片、默认「全部 Mac」聚合视图（`Mac → 项目 → 会话`）+ 顶部筛选/切换器、离线/断连/暂停三态呈现、Watch 代次防串帧、远端 `TranscriptPane` 分页、`InteractSlot` 等 `interject.ack` 清草稿、仅本机挂载 `DiffBar`。
  - `NewTaskView.vue` / `NewTaskForm.vue` / `useTaskSkills.ts`：顶部目标 Mac 选择器、切机动态加载目标 Mac 工作区/Agent/模型/Skills 并保留已输入文本、按 `hostId` 隔离权限记忆与启动回执、按返回 `(hostId, agentKey)` 精准跳转。
  - `AwayBanner.vue` / `AwayMenu.vue`：作用域切换（本机 / 全部在线 Mac / 逐台 Mac）与部分失败混合态显示。
- **测试门禁**：
  - Vitest 覆盖同 session/workspace 快速切机并发回包、不同 Mac Skills 目录隔离、离线/丢失回执保护、全局 Away/Mute 混合结果；`vue-tsc --noEmit` + `pnpm build` 全绿。

### P6：统一设置页、托盘菜单、桌面胶囊与 CLI

- **交付**：
  - `IosChannelCard.vue` / `useIosChannel.ts` / `SettingsView.vue` / `useSearch.ts`：升级为「多设备互联（iOS & Mac）」，手机/Mac 双栏设备表、Daemon 持有 24h 邀请/加入/待批准 UI（关页不取消）、保留原 `channel-ios` / `#start` / 手机引导清单 / `--agent-guide` 零破坏。
  - `gui_host.rs` / `tray_menu.rs` / `away_capsule.rs`：带稳定 `hostId` 签名与 ID 的托盘多 Mac 状态/暂停开关/跨 Mac Away 菜单；桌面胶囊跨 Mac 等待定位 + 本机欢迎回来。
  - `cli/ios_cmd.rs`：`channel ios mac invite|join|approve|pause|resume|rename`，`devices` 类型列，`revoke` 兼容 Mac；邀请码 stdin 读入不留日志。
- **测试门禁**：
  - Vitest 覆盖纯手机 / 纯 Mac / 混合三种配置、设置搜索、深链路由、关页重开保留邀请；Rust 托盘模型测试覆盖改名/离线/部分失败；CLI 端到端冒烟（隔离 `ASKHUMAN_HOME`）。

### P7：16 项高风险回归矩阵、双机实测与文档收尾

- **16 项必须全绿的核心回归矩阵**（后端 8 项 + 前端/原生 8 项）：
  1. **双角色 + 真实手机夹具同连回环**：单连接/单 Will、双向通信、`wire-v1` 手机夹具解码、手机请求保持未压缩、流量不重计。
  2. **异步邀请全阶段重启、交替上线与安全对抗**：两台零手机干净 Mac 关设置页后严格交替上线完成配对；每阶段重启双方 Daemon；离线双请求竞争 `contested`；错 Broker 账号拒发；过期/拒绝/已终结票据重放；**新→旧版保存 `state.json`→重升级**断言 Mac 永不变 phone；手机与本机并发审批、第三方 Mac 不可见不可批；旧单面 IM 内部确认不变。
  3. **纯 Mac（零手机）+ IM 活跃槽 + 多端抢答 + 第 31 条超限**：Mac A/B/本机/手机并发作答，Origin 仅落一条历史与终态，其余表单关闭，仅 Mac 赢家把活跃槽置回 `popup`；无头 Origin + 满额 30 条活跃对端时，第 31 条正确走兜底而不被丢弃抑制。
  4. **在席抑制全边界 + 纯手机零回归**：双对端空闲跨 `D`、`D=0`、暂停、休眠、stale epoch、第 31 条不抑制手机推送、纯手机零对端时本机打字不抑制前台手机 3s 无 ACK 兜底、批准卡立即推、明文 presence 零空闲值断言。
  5. **会话页、跨机 ID 碰撞与休眠后草稿判定**：A 与 B 拥有相同项目路径、请求 ID、序号 `0/1/2`、含冒号 `sessionId`、相同问题指纹；穿插晚到早序号留言、提问后留言、异步离开汇报、旧版离开汇报、无项目 Stop 与权限确认；接收方休眠 + Origin 重启后准确区分调用方断连/人工取消/被抢答的草稿保留策略。
  6. **双限大文本分块（512 KiB 解压 / 128 KiB 压缩）+ 远端待办 + 附注**：覆盖 `128 KiB ± 1` 与 600 KiB 高压缩比文本分块拉取、无损正文与附注锚点一致、权限过滤非连续 `wireIndex` 提交、远端待办提交前已被删时报错保编辑、丢 ACK 重试只生效一次。
  7. **暂停作用域 + 控制台/新建任务/离开模式并发切机**：暂停 A 被动接收后主动 Watch/Interject/New Task（A 独有 Skill）正常；A→B 快速切换丢弃晚到帧与旧目录；重试不双启任务；B 离线时全局 Away/Mute 显式报混合态。
  8. **Daemon 即时换新与排空**：本机与远端草稿打开、答案已发未收 ACK 时触发换新；覆盖 Origin 离线、换新失败回退、不兼容新版本排空、显式 `daemon stop`；无伪造终态 ACK、无丢草稿、无双答、无误取消 Origin。
  9. **远端只读附件与路径安全**：同名不同内容文件 + 远端 Markdown 含接收方本机路径链接；加载中切页、预览中撤销/关窗、PDF Quick Look 与图片临时文件清理；断言零接收方路径探测、零原文件打开/拖出，且本机拖出与历史预览零回归。
  10. **侧栏筛选 / 小窗 / 唤醒重放 / 到达气泡**：编辑附注期间收起小窗、切 Mac 筛选、实时与快照补发到达、暂停 B——不抢焦点、未读数与合并提示准确、已看过反馈准确。
  11. **跨 Mac 全部取消（Cancel All）**：冻结目标集合、新到达不被误杀、单个慢/离线 Mac 失败显式提示且不卡死本机操作。
  12. **托盘与桌面胶囊**：打开托盘菜单期间对端改名/掉线、单台/全部暂停与 Away/Mute、点击胶囊「查看等待中」精准跳转 `(hostId, requestId)`。
  13. **设置与向导零回退**：纯手机 / 纯 Mac / 混合配置、`channel-ios` 与 `#start` 路由、设置搜索、`AskHuman channel ios --agent-guide`、关设置窗保留 24h 邀请。
  14. **双 Daemon + 本地 Broker 全链路 E2E**：两台独立 `ASKHUMAN_HOME` + `ios/Tools/local-broker` 完整走通配对 → 提问/留言/权限/附件 → Watch/插话/建任务 → Away → 撤销。
  15. **真实 Broker E2E（需用户授权）**：沿用 `AH_E2E_REAL_FROM` 机制在真实 EMQX/Broker 跑通保留消息与双向收发，验证实测延迟分段与月流量口径。
  16. **本机全套既有回归**：`cargo test`、`cargo clippy --all-targets -- -D warnings`、Vitest 全量、`vue-tsc --noEmit`、`pnpm build`、`swift test --package-path ios/Packages/AskHumanKit`（确认 iOS 套件零破坏）。
- **装机与真机验收**：
  - `./scripts/install.sh` 装机并在用户两台真实 Mac（如家里 Mac + 公司 Mac）实测：邀请/加入/手机批准、跨 Mac 会话页作答与附件预览、在席抑制手机推送、Agents 控制台 Watch/建任务、托盘一键暂停与跨 Mac 离开模式。
- **文档同步**：更新 `docs/overview-ios.md`（Mac Multiplex 实现地图）、`docs/overview.md`（仅 IPC v7 历史与多设备互联指针）、`docs/overview-popup-ui.md`（多 Mac 弹窗边界）、`docs/specs/daemon-graceful-drain.md`（IPC v7 过渡说明）、`docs/specs/mac-mesh.md`（顶部标注已被 `mac-multiplex.md` 取代）、`docs/wiki/` 中英文档与 `docs/PROGRESS.md`。

---

## 3. Codex Lead 协作与评审纪律

1. **严格边界**：每个阶段由 Lead 明确划定文件范围与验收单再委派 Codex Worker 实现；同一阶段的代码改动必须由**独立的只读 Codex 评审线程**从架构不变量、并发竞态、安全边界与零回退四个切面审查通过后才允许提交。
2. **禁止变通补丁（`AGENTS.md`）**：遇到状态同步、窗口焦点、托盘菜单或 Broker 时序缺陷，必须追根因并设计结构性修复；严禁轮询重试掩盖或私探框架实现。
3. **不越权操作**：不触碰其它会话的未提交改动；不自动 `git push`；不启动计费 Cursor Agent 任务；涉及真实 Broker 探针或真实 Agent 启动测试前必先经 AskHuman 获批。
4. **提交规范**：遵循 Conventional Commits（分阶段干净提交，正式对外发布前按需带 `Release-Note: skip` 尾注，待用户决定发布范围）。
