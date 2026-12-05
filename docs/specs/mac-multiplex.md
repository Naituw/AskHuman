# 需求与架构规格：Mac Multiplex（多 Mac 桌面互联与中控）

> 状态：2026-12-05 起草，**同日评审通过**，进入 P0 预研门（P0 门禁通过前不写产品代码）
> 取代关系：本规格重新设计并取代 2026-10-27 搁置的 [`docs/specs/mac-mesh.md`](mac-mesh.md)（旧方案只做极简问答、无会话页/留言、无在席感知、带三方自动圈子引荐；旧文档保留作历史参考）。
> 关联计划：[`docs/plans/mac-multiplex.md`](../plans/mac-multiplex.md)
> 前置与关联规格：[`docs/specs/ios-channel.md`](ios-channel.md)、[`docs/specs/ios-alert-timing.md`](ios-alert-timing.md)、[`docs/specs/ios-traffic-reduction.md`](ios-traffic-reduction.md)、[`docs/specs/ios-setup-experience.md`](ios-setup-experience.md)、[`docs/specs/request-page.md`](request-page.md)、[`docs/specs/agent-notes.md`](agent-notes.md)、[`docs/specs/away-completion-guidance.md`](away-completion-guidance.md)、[`docs/specs/task-skills.md`](task-skills.md)、[`docs/specs/daemon-live-update.md`](daemon-live-update.md)
> 平台：macOS 首期完整验证；Windows / Linux 共享 Rust Daemon 与前端路径，首期不做实机验证（系统级空闲读取在非 macOS 返回未知，自然退回保守行为）。

---

## 1. 背景与目标

用户在多台 Mac（例如家里 Mac、公司 Mac、开发机）上并行运行 Agent，iOS 端已经能够同时连接多台 Mac 并统一处理消息。当用户坐在任意一台 Mac 前工作时，同样需要在这台 Mac 上无缝处理其他所有已配对 Mac 的消息并远程操控其 Agent。

**一句话架构**：每台 Mac 的 Daemon 复用现有 iOS 渠道的 MQTT Broker 与端到端加密基础设施（**零新服务器、零 iOS App 改动、零推送中继改动**），在同一个 Gateway Actor 内同时运行 **Host 角色（既有 `IosGateway`）** 与 **Peer Client 角色（新增 Rust `PeerClientEngine`，对标 iOS Swift `PhoneEngine`）**，将所有已配对 Mac 聚合成一台完整的**多 Mac 桌面中控**。

**核心目标**：

1. **统一作答窗口**：本机与各远端 Mac 的提问、权限/Stop 确认、Agent 留言（`--async`）与离开汇报进入同一个合并作答窗口，完整保留会话页合页规则、附件只读预览、消息附注、快捷回复/离开指令、请求待办选择器、稍后答与草稿恢复。
2. **多 Mac 桌面中控**：Agents 控制台、实时 Watch、插话、新建任务（含工作区 / 模型 / Skills）与全局离开/静音模式在 v1 一步到位支持多台 Mac。
3. **无感渠道联动与在席保护**：所有在线且未暂停的 Mac 统一正常弹窗；在任意 Mac 作答让提问方的 IM 活跃槽回落桌面；通过加密通道同步 Mac 活跃状态，实现「只要人正在任意一台接收弹窗的 Mac 前工作，就暂缓向手机推送」。
4. **轻量安全的异步配对**：v1 采用两两配对 + 异步 24 小时一次性邀请码 + 6 位安全码人工核对（邀请方本机与已配对手机同时弹批准卡），无三方自动引荐的信任集中风险，且数据结构向 v2 可选引荐/手机撮合平滑兼容。
5. **零回退底线**：现有 iOS 手机协议（`PROTO = 1`）、压缩策略、设置向导、本地单 Mac 弹窗/控制台/待办/历史与 Daemon 即时换新不得产生任何回退。

---

## 2. 已确认决策（2026-12-05 四轮 AskHuman 定案）

| 编号 | 决策项 | 结论 |
|---|---|---|
| MX1 | v1 功能范围 | **一步到位做多 Mac 桌面中控**：统一作答窗口（提问 + 权限/Stop 确认 + 留言/离开汇报与会话页 + 附件预览 + 附注 + 快捷回复 + 请求待办）+ Agents 控制台 / 实时 Watch / 插话 / 新建任务（含 Skills）+ 全局离开/静音模式 |
| MX2 | 传输与协议基础 | 复用现有多设备互联的 MQTT Broker（支持 EMQX / Mosquitto / flespi / 自建）与 `wire-v1` 端到端加密；MQTT `PROTO` 保持 **1**，**不改 iOS App、不改推送中继**；内容按在线对端两两加密逐台投递，不用群密钥广播 |
| MX3 | 配对与信任拓扑 | **v1 两两配对 + 异步邀请码 + 手机/本机代批**：共用同一 Broker 账号（连接串导入导出）；Mac A 生成 24h 一次性邀请码 `ahmac1.…`（不含 Broker 密码、带 Broker+账号指纹）→ Mac B 粘贴并显示 6 位安全码 → Mac A 本机与已配对手机同时弹批准卡（立即推手机）→ 一次批准派生双向 4 把独立方向密钥。v1 **不做**三方圈子自动引荐（2 台=1 次、3 台=3 次、4 台=6 次；v2 可在同一两两密钥之上叠加可选引荐或手机撮合） |
| MX4 | 提问内容同步 | **复用压缩轻视图直推（无摘要占位卡）**：为 Mac 对端定义无损、无原附件字节的视图，经 Mac 协商的 DEFLATE 压缩后在**解压体 `≤ 512 KiB` 且压缩后 `≤ 128 KiB`** 时直接随 `request.new` 完整下发，点开即看即答、天然支持会话页与附注定位；超限或重连快照自动经有界分块传输（不经 `fit_view` 截断）补齐完整正文；所有原附件按需经 `asset.get` 拉取。现有手机路径字节级不变 |
| MX5 | 弹窗行为 | **所有在线、未暂停接收的 Mac 统一正常弹窗**（与本机弹窗体验一致，就像切到 IM 渠道时本机仍会弹窗一样）；不做「主控 Mac 接管」；休眠唤醒后的批量快照合并为一次到达提醒 |
| MX6 | 与 IM 活跃槽联动 | 对端 Mac 属于桌面投递面，不受 `channels.autoActivation` 与活跃槽限制；在任意已配对 Mac 上作答，提问方（若开启自动激活）把活跃槽置回 `popup` 使 IM 静默；提问方本地无弹窗但存在在线接收对端时，不触发「全发 IM」兜底 |
| MX7 | 在席感知与手机推送抑制 | 推送始终仅由**原始提问方 Mac** 发起。Mac 之间经**两两加密通道**同步 `peer.activity`（绝不在明文 Broker presence 里暴露键鼠活动）。当提问方 `alertAfterSecs > 0` 时，针对**某一道具体请求**，只要存在**任意一台**同时满足「已配对 + 在线且同步完成 + 未暂停接收本机 + **实际接纳了该条请求并回传 `request.ack`**（未因待答上限丢弃）+ 新鲜键鼠空闲 `< alertAfterSecs`」的对端 Mac，提问方就暂缓对该题的普通手机推送；当所有此类 Mac 与本机均空闲满 `D`（或对端断开/暂停/超时）后，照常由提问方推手机；`alertAfterSecs == 0` 仍立即推；无合格对端时既有手机 3 秒无 ACK 兜底与 Follow 逻辑完全不变；配对批准卡始终立即推 |
| MX8 | 「暂停接收」作用域 | 在 Mac B 上对 Mac A（或全部远端 Mac）点「暂停接收」，**仅暂停被动弹窗推送与对 Mac A 的手机在席抑制**；用户在 Mac B 主动打开 Agents 控制台、实时 Watch、插话、新建任务或操作离开模式时，仍可直接操作 Mac A（彻底断开请撤销配对或关闭互联） |
| MX9 | 渠道管理与切换入口 | 将现有「iOS App」渠道升级为统一的**「多设备互联（iOS & Mac）」**设置卡片（保留原锚点 `channel-ios`、`#start` 路由、手机设置清单与 `AskHuman channel ios --agent-guide`），设备列表分「手机」「Mac」两栏；**托盘菜单**直接展示各台 Mac 在线/离线状态，支持一键暂停/恢复单台或全部远端 Mac 的被动接收，以及跨 Mac 开关离开模式 |
| MX10 | 桌面多 Mac UI 组织 | **Popup 统一作答窗口**：混排、按「Mac + 项目」分组、行带 Mac 标签、侧栏支持按 Mac 筛选；权限/Stop 确认顶部共享通知条高亮「此操作将在『X』上执行」。**Agents 控制台**：默认「全部 Mac」聚合视图（边栏 `Mac → 项目 → 会话`）+ 顶部 Mac 筛选/切换器；**新建任务**：顶部可选目标 Mac，动态加载该 Mac 的工作区 / Agent / 模型 / Skills；**离开模式**：支持单台或全部 Mac 切换 |
| MX11 | Daemon 保活 | 存在已配对 Mac 对端**或存在未终结的 Mac 邀请/加入任务**且互联渠道启用时，Daemon 自动拉起 Gateway 并**不因空闲退出**（与 Cursor Desktop 独立保活先例一致，不改写用户的 `general.daemonLifecycle` 设置值；不计入 `active_count()`，不阻塞显式 `daemon stop`；兼容排空与换新就绪判定单独检查在途远端表单与未确认提交） |
| MX12 | 协同与门禁方式 | 以 Codex Lead 模式与 Codex 协作推进；先审定本规格与计划再开工；每阶段设自动化与零回退门禁（覆盖 iOS 手机、本地弹窗、会话页、控制台、托盘与 Daemon 换新） |

---

## 3. 总体架构与权威边界

```
┌───────────────────────── Mac A（提问方 + 中控）─────────────────────────┐
│ Agent / CLI ──► Daemon                                                  │
│   ├── 本机 RequestRegistry（Owned Asks / Confirms / Notes）             │
│   ├── RemoteMirrorRegistry（来自对端 Mac 的远端请求 / 留言镜像）         │
│   ├── ConsoleProjection（本机 Agents + 对端 Agents 聚合，永不回流 Host） │
│   ├── Popup Host / GUI Host / Tray / Away Capsule（携带稳定 hostId）    │
│   └── IosGateway Actor（单连接、单 ClientID、单 Store、单 Outbox）      │
│         ├── Host 状态机（订阅 u/{A}）：服务已配对手机 + 已配对 Mac       │
│         └── PeerClientEngine（订阅 d/{A}）：对接各台已配对远端 Mac       │
└───────────────────────────────┬─────────────────────────────────────────┘
                                │ MQTT（同一 Broker 账号；每对独立 E2EE；
                                │       话题 s/+ 仅明文在线/离线与 epoch）
┌───────────────────────────────┴─────────────────────────────────────────┐
│                      Mac B（提问方 + 中控）                              │
│   IosGateway Actor（Host: u/{B}  +  PeerClientEngine: d/{B}）           │
└─────────────────────────────────────────────────────────────────────────┘
```

### 核心不变量（全系统必须遵守）

1. **单一权威源（Single Source of Truth）**：
   - 每条请求、权限/Stop 确认、留言回复、待办出队、Agent 会话控制、新任务启动、离开状态与历史记录的**唯一权威永远在原始提问方（Origin Mac）**。
   - 接收方 Mac 仅持有镜像视图、本地草稿、已下载的只读临时附件与未确认发件箱；任何提交都经 `clientMsgId` 幂等发往 Origin，以 Origin 的 ACK 或权威 `request.resolved` 为终态裁决。
2. **禁止二次转发与回流（No Re-export / No Loops）**：
   - 接收方收到的远端请求**绝不**转发给本机 IM、手机或第三台 Mac。
   - 接收方聚合到的远端 `AgentView` 只进入面向本机 GUI/托盘的 **Console 投影**，**绝不**写入 `agents_snapshot_for_gui` 或 `ios_agents::agent_views`（避免 Mac B 把 Mac A 的 Agent 列表再导出给手机或 Mac A）。
   - 远端请求不写入接收方的本机回复历史、不触发接收方 `ask-received` hook、不进入接收方重复提问收敛表、不占用本机 CLI waiter 计数。
3. **Host 身份贯穿 Daemon ↔ UI 全边界**：
   - 本机与每台已配对 Mac 各自拥有稳定不可变的 `hostId`（本机固定逻辑标识 `local` 或自身 `macId`；跨进程/UI 显式携带 `hostId` 与展示名 `hostName`）。
   - 所有弹窗索引（请求键、预览所有者、草稿键、会话页分组键、终态事件）、控制台索引（会话选中、Watch 焦点、Transcript、插话、新建任务目标、回执）与托盘/胶囊动作 ID 一律绑定 `hostId`，杜绝同名项目、相同 `requestId` 或相同 `sessionId` 跨机碰撞。
4. **单连接同体 Actor 与冷启动自举**：
   - 每台 Mac 保持**唯一一条** MQTT 连接（Client ID `mac-{id}`）与一份遗嘱/Presence（`ah/{user}/s/{macId}`）；`IosGateway` Actor 内并列运行 Host 状态机与 `PeerClientEngine`，共用 `BrokerTransport`、令牌桶 `Outbox`、`Store` 与 250 ms tick。
   - 满足以下任一条件即启动 Gateway：存在已配对手机、存在已配对 Mac、**或存在未终结的 Mac 邀请/加入任务**（确保两台零手机的全新 Mac 关掉设置页后仍能正常完成首次异步配对）。

---

## 4. 配对、密钥与安全设计

### 4.1 前提：同一 Broker 账号

两台 Mac 通过现有「复制连接串 / 导入连接串」使用同一个 MQTT Broker 与同一个账号。**邀请码绝不含 Broker 密码**，只带 Broker + 账号指纹 `bf`，加入方本地比对 `bf` 不一致时直接拦截并提示先导入同一连接串，不发任何网络消息。

### 4.2 邀请码格式与互惠密钥派生

```text
ahmac1.<base64url(JSON)>
{
  "v": 1,
  "m": "<inviter_mac_id>",
  "mn": "<inviter_mac_name>",
  "t": "<ticket_id>",
  "ts": "<32B ticket_secret base64url>",
  "ek": "<32B inviter_ephemeral_x25519_pub base64url>",
  "x": <expires_unix_secs>,
  "bf": "<base64url(SHA-256('ah1-mesh-bf' 00 host 00 port 00 username)[0..8])>"
}
```

- **互惠密钥派生（一次握手建双向独立通道）**：
  - 双方按有序身份 `(H = inviter, O = joiner)` 与临时密钥对完成 X25519 协商得 `dh`；
  - `info = "ah1-mesh" || 0x00 || H || 0x00 || O || 0x00 || ticket_id || 0x00 || eH || 0x00 || eO`（与手机配对的 `ah1-pair` 域分离）；
  - `HKDF-SHA256(salt = ts, ikm = dh, info, len = 160)` 输出 5 × 32 字节：
    - `[0]` H 作 Host 发给 O（`m2p`），`[1]` O 作 Peer 发给 H（`p2m`）；
    - `[2]` O 作 Host 发给 H（`m2p`），`[3]` H 作 Peer 发给 O（`p2m`）；
    - `[4]` 安全码密钥：`HMAC-SHA256(k_sas, "ah1-sas")` 前 4 字节 big-endian `mod 1_000_000` 得 6 位数字 SAS。
- **密钥与信任隔离存储（防降级提权）**：
  - 沿用系统钥匙串（不可用时回退 `0600` 权限的 `keys.json`），Host 角色键存 `ios_mesh_peer_account(peer_id)`，Peer Client 角色键存 `ios_mesh_host_account(host_id)`，待完成邀请/加入临时秘密存 `ios_mesh_ticket_account(ticket_id)`。
  - **绝不把 Mac 对端写入既有 `state.json` 的 `phones` 数组**：Mac 信任记录、邀请/加入状态、已终结 `ticket_id` 与对端偏好存入独立的 `multiplex_state.json`。这样即使降级到旧版 Daemon 并发生 `state.json` 覆写再升级回来，Mac 记录也绝不可能因丢失 `kind` 字段而被误判为 `phone` 并进入「仅限手机的配对批准受众」。

### 4.3 异步两两配对状态机（分子话题保留消息 + 持久化）

与手机配对（内存中短命 5 分钟票据、关设置页即取消）不同，Mac 邀请是 **Daemon 持有的持久化状态机**（24 小时 TTL，关闭设置窗口或重启 Daemon 均不丢，且挂起邀请/加入期间保持 Gateway 启动与 Daemon 保活）。为同时满足「离线竞争检测」与「双方严格交替上下线也能完成确认」，按 `(ticket_id, phase, claimant_id)` 拆分保留消息子话题：

1. **生成邀请（H）**：H 生成 `ticket_id`、临时密钥对与 `ts`，持久化 `InviteRecord(Waiting)` 并订阅单条通配过滤器 `ah/{user}/p/{ticket_id}/+/+`（单机并发未决邀请上限 `MAX_ACTIVE_INVITES = 4`，连同 `u/{self}`、`d/{self}`、`s/+` 与至多 1 条手机配对票据共 `≤ 8` 条订阅，安全落在 EMQX Serverless 单连接 10 订阅限额内）；打印/展示 `ahmac1.…` 邀请码（不写日志、CLI 支持 stdin 读入不留 shell 历史）。
2. **发起加入（O）**：O 本地校验版本、未过期、且 `bf` 一致，持久化 `JoinRecord(Joining)`，算出双向密钥、6 位 SAS 与确定性尝试标识 `claim_id = base64url(SHA-256("ah1-claim" 00 claimant_mac_id 00 claimant_ek)[0..8])`（跨重试与重启复用），订阅 `ah/{user}/p/{ticket_id}/res/{claim_id}`，并向 `ah/{user}/p/{ticket_id}/req/{claim_id}` 发布**保留消息** `peer.request`（`kid = KID_TICKET`）。不同加入者或同一 Mac 换新临时公钥的尝试各自占独立叶子，互不覆盖，接收方严格校检叶子与认证正文中 `(claimant_mac_id, claimant_ek)` 绑定一致。若 H 离线，O 明确显示「对方目前离线，上线后将收到请求」。
3. **竞争保护与批准卡（H）**：
   - H 收到首个 `peer.request` 后锁定 `(claim_id, claimant_mac_id, claimant_ek)`；若同一 `ticket_id` 下出现任意第二个不同 `claim_id`（即使 H 离线期间同 Mac 或不同 Mac 先后发布也能完整收齐），立即标 `Contested`、作废该邀请并向所有请求者的 `/res/{claim_id}` 发布 `peer.reject{reason:"contested"}`。
   - H 通过专用、受 `RequestRegistry` 管理的**多面批准卡构造器**创建一张带稳定 ID（绑定 `ticket_id`）和 `ConfirmCoordinator` 的批准卡，声明候选面为 **H 本机弹窗 + H 所有已配对手机**：
     - 标题「批准新 Mac 加入」，正文含新 Mac 名称、6 位 SAS 与风险说明（「允许后它可回答你的提问、审批权限并远程操作你的 Agent」），选项「允许 / 拒绝」；
     - **受众隔离**：对手机的快照、增量、`request.get`、`confirm.decide` 均严格强制**仅限手机（`state.json` 的 `phones`）**，第三方已配对 Mac 既看不到也不能审批此卡；
     - **立即推送**：在手机通知过滤之前应用显式批准卡策略，每部可推手机立即发一条推送（不等 Mac 空闲 `D`）；
     - H 本机或任一已配对手机率先表决，其余面自动撤销（无头且无手机时可在设置页或 CLI 批准）。
4. **回执与激活（H ↔ O，兼容严格交替上线）**：
   - 批准后 H 写入 `PendingConfirm` 状态的对端记录，在 `ah/{user}/p/{ticket_id}/res/{claim_id}` 发布**保留消息** `peer.accept`；拒绝则发 `peer.reject{reason:"denied"}`。两种回执均使用与对应加入者协商出的 `inviter_host_m2p`（`KID_PAIR`）加密，只有请求使用共享票据密钥。
   - O 收到 `peer.accept` 后落盘双向密钥并激活记录，在 `ah/{user}/p/{ticket_id}/done/{claim_id}` 发布**经新通道密钥加密的保留消息** `peer.done`（同时发空载荷清除自己的 `/req/{claim_id}`），并立即进入正常 `hello` 同步——即使此时 H 离线，H 下次上线仍能收到 `/done/{claim_id}`。
   - H 收到合法加密 `peer.done`（或首次有效 `hello`）后激活记录，发空载荷清除 `/res/{claim_id}` 与 `/done/{claim_id}` 并在本地留存已终结 `ticket_id` 防重放。
   - **配对话题时间戳窗口**：`p/{ticket_id}/+/+` 允许 `ts ∈ [ticket_created - 15m, min(ticket_expires, now) + 15m]`，以容纳跨小时异步保留消息；正常通道严格保持 ±15 分钟防重放窗口；收到空载荷保留清理帧时在信封解码前直接按清理消费。
5. **撤销与解除**：
   - 任一方撤销某对端时，删除双方向记录、密钥、发件箱与该对端全部本地镜像，并向对方发送 `unpair`；对方收到后清理两侧状态。本地先持久撤销信任；通知所需密钥不可用时仍完成本地撤销并记录错误。成功封装的通知按原 Broker 与账号保存最多 24 小时（每机最多 32 条），对端在线时重发。对于这种显式携带期限的 Mac 解除通知，接收方按该期限校验；重新批准配对会换用新的一组双向密钥。解除只影响这一对 Mac，不影响其他已配对 Mac。
   - 对端上限 `MAX_MAC_PEERS = 8`；每台远端 Mac 待答条目上限 `MAX_PENDING_PER_PEER = 30`（超出丢弃并记状态告警）。

---

## 5. 线协议增量与兼容性（`wire-v1`，`PROTO = 1`）

### 5.1 零破坏原则

- **MQTT `PROTO` 保持 `1`**；既有 `ios/Fixtures/wire-v1/` 夹具与 Swift 解码零改动；所有新增字段均带 `#[serde(default, skip_serializing_if = "Option::is_none")]`。
- **手机回归铁律**：面向 `kind = phone` 的消息格式、压缩白名单（`tests_reduction.rs` 要求手机请求正文不压缩）、推送逻辑、流 revision 递增规则**一字节不变**。
- 新增 Mac 专属测试夹具放 `ios/Fixtures/multiplex-v1/`（仅 Rust 校验）。

### 5.2 话题与帧解析

- 不新增 MQTT 话题族：每台 Mac 同时订阅 `ah/{user}/u/{self}`（Host 入站）、`ah/{user}/d/{self}`（Peer Client 入站）、`ah/{user}/s/+`（Presence 扇出）与各活跃邀请/加入的 §4.3 过滤器（邀请方 `ah/{user}/p/{ticketId}/+/+`，加入方 `ah/{user}/p/{ticketId}/res/{claimId}`）。
- **帧解析分离**：Host 入站沿用既有上行解析；Peer Client 下行接入通用帧解析（支持协商后的 DEFLATE 解压与 `asset.chunk` 二进制 blob 帧）；Broker 断线重连后一次性恢复双订阅与所有活跃 `p/{ticketId}` 订阅。

### 5.3 关键增量清单

| 类别 | 线协议增量（均为可选字段或 Mac 专用类型） | 说明 |
|---|---|---|
| 设备与信任隔离 | Mac 信任记录独立存于 `multiplex_state.json`（不写入既有 `state.json` 的 `phones`） | 防止降级→保存→重升级把 Mac 误判为 `phone` 并进入批准卡受众 |
| 握手能力 | `Hello` 增可选 `deviceKind?: "mac"`, `receivePaused?: bool`, `macRequestDeflate?: bool`, `macFullView?: bool`, `heldRequestIds?: string[]` | 仅当对端声明 `deviceKind == "mac"` 且协商对应能力时启用 Mac 专属协议；`heldRequestIds` 供重连对账时请求 Origin 补发离线期间已终结条目的确切结果原因 |
| 在席活动 | 新增 Mac 专用消息 `peer.activity`（走加密 `u/{origin}`）：`{ active: bool, idleSecs: u64, seq: u64 }` | **绝不**放在明文 `Presence`（`s/+`）里；仅在「活跃 ↔ 空闲」状态变化、恢复接收以及活跃期间每 60s 心跳时发送，接收方本地随时间递增 `idleSecs`，超过 90s 无心跳/断线/暂停/epoch 变化即自动失效 |
| 无损 Mac 视图与分块正文 | 面向声明 `macFullView` 的 Mac 对端，从原始未截断请求构造**无损无原附件字节的 Mac 视图**（保留完整正文、全部问题与选项、注释/附注与快捷回复标记、留言/离开汇报标记、合法 `sequence`、`agentKey`、权限过滤后的原始 `wireIndex`、新增可选 `popupKind?: "ask" \| "confirm" \| "stop" \| "note"`）。**同时满足解压体 `≤ 512 KiB`（`MAX_PLAIN_BYTES`）且 DEFLATE 压缩后 `≤ 128 KiB`** 时随 `request.new` 直推；任一条件超出则下发元信息，由接收方自动经 Mac 专用有界分块传输 `request.body.get` / `request.body.chunk`（复用二进制 blob 帧，不走 `fit_view` 截断）补齐完整正文 | 避免 `light_view()` 清空问题、`fit_view()` 截断破坏附注锚点，以及高压缩比大文本突破 512 KiB 解压上限 |
| 配对握手 | `peer.request` / `peer.accept` / `peer.reject` / `peer.done`（走 `p/{ticketId}/{req\|res\|done}/{claimId}`，邀请方单过滤器 `p/{ticketId}/+/+`） | 独立尝试叶子支持离线同/异 Mac 竞争检测与严格交替上下线，受控在 10 订阅限额内，不影响手机 `pair.*` |
| 远端完整 Transcript | 新增 Mac 专用分页请求/响应 `transcript.get` / `transcript.page`（按 `(agentKey, cursor, limit)` 分页） | 现有 `history.session.get` 返回的是 AskHuman 问答往来，桌面 `TranscriptPane` 查看远端会话完整文字记录需要独立分页入口 |
| 全局静音（含未来会话） | `AwayOp` 与 `away.set` 增可选 `muteAll?: bool`（或 `mode: "off" \| "away" \| "mute"`），向旧手机继续投影兼容的 `away.state` | 现有 `away.set` 只管全局 Away、`away.session.set` 管单会话 Mute；为满足「跨 Mac 全局静音且覆盖后续新会话」在 Origin 侧补齐 |
| 取消原因与持久结果查回 | `request.resolved` 增可选 `cancelReason?: "caller_disconnected" \| "user_cancelled" \| "daemon_stop"`；Origin 持久化最近终态结果环（如 500 条 / 7 天），重连快照对 `hello.heldRequestIds` 中已缺席的请求附带 `resolvedOutcomes`（或按 `request.outcome.get` 查回） | 即使接收方休眠错过实时 `request.resolved` 甚至 Origin 重启，重连后仍能准确区分调用方断连（保留草稿）与人工取消/抢答（清空草稿） |
| 暂停与 Watch 解耦 | 提问方 `watch.rs` 对 `kind = mac` 的存活判定改为「在线 + 已 hello」，**不要求** `fg == 1` 且不受 `receivePaused` 阻断 | 满足 MX8：暂停被动弹窗后，用户仍可在 Agents 控制台主动开启 Watch |

Mac 握手在加密的 `hello` 中携带双方的 `peerEpoch` 和 `originEpoch`。后续上下行携带本次握手的 `macSession`（hello nonce），使旧连接上滞留的帧无法进入新会话。Origin 本地 MQTT 短暂断连会清空在席样本和收件回执，保留对端会话。Origin 遇到失效会话时在认证下行返回 `hello_required`。连续三次握手无应答后，客户端冷却 30 秒再发起握手。暂停和恢复接收使用同一 nonce 的 `hello`，由 `receiveRev` 区分接收状态，已有控制台订阅和传输继续。每次切换 Watch，客户端递增 `generation`，Origin 在帧与关闭消息中回传该值。

正文的两个内联上限均按序列化后的 `RequestView` 计算。Mac 解码器另为消息 ID、revision 和 nonce 保留最多 1 KiB 的封装开销。分块的 `offset` 按字节计，每块携带完整正文的 `totalBytes` 和 `sha256`。接收方从已连续收齐的偏移量续传，验证总长度与哈希后才向本地提交视图。每条分块正文最多 10 MiB，所有 Origin 的在途正文按声明总长度共同预留 32 MiB。附件传输以附件 ID 和所请求的 variant 区分，Mac 回包的 `requestedVariant` 与实际返回的 `variant` 分别表示请求和结果。

缺席但未收到终态的请求会保留在独立的对账集合中，直到查得结果或超过 7 天。持久发件箱按 Origin 的入队序号逐条重发，包括 `todo.op`。上一条收到对应终态回执后才发送下一条。

---

## 6. 渠道路由、在席抑制与生命周期

### 6.1 投递与抢答（提问方）

1. **普通请求（提问 / 权限 / Stop / 留言 / 离开汇报）**：
   - 并行投递给本机弹窗 + 所有已配对手机 + 所有「在线 + 已同步 + `!receivePaused`」的已配对 Mac + 按现有 `select_im_delivery_candidates` 选出的 IM。
   - **IM 无头兜底修正（逐请求准入）**：当本机无弹窗时，仅当存在至少一台「已同步完成 + `!receivePaused` + **该条请求未因待答上限（30 条）被丢弃**」的对端 Mac 已回传该条请求的 `request.ack`，且在席样本新鲜、有效空闲时长小于当前阈值，才视为存在可用桌面出口而不触发「全发 IM」兜底；仍在同步中或已满额的对端不阻塞兜底。
2. **首答胜出与活跃槽联动（关键细节）**：
   - 对端 Mac 提交答案/确认时，Origin `Coordinator::try_submit` 保留 Gateway 渠道标识（如 `ios`），**绝不**在入口处冒充 `source_channel_id = "popup"`——否则 Origin 本机的弹窗会被误判为赢家而不被取消关闭！
   - 终态结果附带已认证的赢家设备类型 `winner_device_kind = mac` 与来源名称（对端 Mac 名称，写进回复历史与回执）。
   - 在 `finish_request_bookkeeping`（提问与确认两条路径）中：当开启 `autoActivation` 且赢家为 `mac` 时，把活跃槽置回 `popup`（触发既有切槽流程让 IM 静默）。
   - 对端 Mac 永远不进 `Watch` IM 活跃槽并集，也不影响 `autoEndWatch`。

### 6.2 在席感知与手机推送抑制（MX7）

Origin Mac 计算是否对一部手机发送推送（**不覆盖**配对批准卡；**零合格对端时既有手机 3 秒无 ACK 兜底与 Follow 逻辑保持原样不回归**）：

- 取 Origin 当前生效阈值 `D`（含离开模式覆盖）。
- 若 `D == 0`：保持立即推送，不做在席抑制。
- 若 `D > 0`：针对**某条具体请求 `R`**，判定集合 `ActivePeers(R)` 为所有满足以下 5 条件的对端 Mac：
  1. 已配对且状态 `Active`；
  2. 当前在线且已完成 `hello` 同步（同一 `epoch`）；
  3. `!receivePaused`（即确实会弹出本机请求）；
  4. **该对端实际接纳了请求 `R` 用于展示并回传 `request.ack`**。首次下发只预留 30 个待答名额中的一个。等待在席对端收件的初始窗口最多 3 秒，窗口结束后只有已确认收件的对端能继续抑制推送；
  5. 最近收到的加密 `peer.activity` 未过期（≤ 90 秒），且经本地时钟外推后的空闲时长 `effective_idle < D`。
- **普通待通知队列**：只要 Origin 本机空闲 `< D` **或** `ActivePeers(R)` 非空，即认为「人正在一台能看到该请求的电脑前」，暂缓推送手机；当最后一个合格对端变为 `idle ≥ D`、暂停接收、断线或过期时，立刻重新评估并按既有一题一推规则补发推送。
- **3 秒无 ACK 兜底与 Follow 提醒**：**仅当** `ActivePeers(R)`（或对 Follow 为存在活跃且未暂停的已同步对端）**非空**时才施加对端在席抑制；当没有任何合格远端 Mac 时，完全不引入 Origin 本机键鼠空闲去压制前台手机的 3 秒无 ACK 兜底，确保纯手机用户零回归。
- **已看过联动**：对端 Mac 在弹窗实际查看某请求后发送 `request.seen`，Origin 视同该题已打开，手机不再为其推送。

### 6.3 Daemon 保活、优雅排空与即时换新

- **保活**：在运行态空闲退出判定中加入 `!(interconnect_enabled && (has_paired_mac_peers || has_pending_mac_pairing))`；**不**计入 `active_count()`，**不**阻塞显式 `daemon stop`。
- **即时换新（Live Update）与兼容排空门禁**：
  - 现有 `live_update.rs` 仅恢复本机 owned 请求与 Host 发件箱；Popup Host 重连时若 Daemon 注册表缺失某个 ID，会回传合成的 `system` 终态 ACK 导致前端清空草稿。
  - **对策**：
    1. 换新前检查继任者是否声明支持 `multiplex_checkpoint` 能力版本；
    2. 继任者支持时：在 SQLite 元数据中写入独立版本化的 `multiplex_checkpoint`（含远端镜像索引、远端草稿绑定、待确认发件箱 `clientMsgId` 队列），新 Daemon 在接纳保留的 Popup Host **之前**先恢复镜像与发件箱，随后通过 `hello.heldRequestIds` 与 Origin 重连对账（已终结的按确切原因处理草稿，仍待答的重放未确认提交）；
    3. 继任者**不支持**该 checkpoint 版本时：启用**独立的换新就绪门禁**（等待已打开的远端表单关闭且未确认发件箱清空后再完成兼容排空，避免 `active_count() == 0` 提前退出导致用户唯一草稿丢失）；
    4. **显式 `daemon stop`**：不等待远端表单，仅在本地卸载远端镜像并立即退出，**绝不**向 Origin 发送取消。

---

## 7. 桌面端多 Mac 中控交互规格

### 7.1 统一作答窗口（Popup Inbox）

- **身份与分组**：
  - Daemon 为每条远端条目生成不透明稳定 UI 键（映射 `(hostId, originRequestId)`）并作为所有原生/前端交互、预览所有者、草稿、标题更新与终态事件的唯一键。
  - 侧栏分组键为 `(hostId, originProjectKey)`（展示名与项目路径分离），每行带 Mac 名称徽标（本机轻标或不贴冗余标签，远端必显 Mac 名；折叠小窗行同样带 Mac 徽标）。
  - 侧栏顶部（当存在远端 Mac 待答条目时）显示轻量 **Mac 筛选条**（`全部` / `本机` / 各台有待答的 Mac）；筛选只影响可见列表，**不**把被隐藏的其他 Mac 条目当成队列为空而误触发小窗/关窗，整窗「全部取消」明确冻结并展示跨 Mac 目标数量。
- **会话页（Session Page）完整对齐**：
  - 分组键严格限定为 `(hostId, originProjectKey, agentKind, nativeSessionId)`（解析 wire `agentKey` 时按首个冒号拆分，兼容含冒号的 `sessionId`；缺失可信会话身份则独立成行）。
  - 同一会话页内按 Origin 的 `(originSequence, originRequestId)` 排序（兼容晚到的早序号留言插回提问前、合法值 `0`、提问后新留言另起一行、离开汇报独立计数与琥珀卡）。
  - 权限确认与 Stop 确认（无论其线类型是 `confirm` 还是带 `popupKind = "stop"` 的 `ask`）保持独立行，在共享顶部通知槽（`PopupFrame`）醒目显示 **「此操作将在『家里 Mac』上执行」**；提交权限选项时使用 Origin 下发的原始 `wireIndex`。
- **发送、取消、待办与草稿**：
  - 一张会话页天然只属于单一 Origin，沿用「先留言、后提问、遇拒即停并保留未发项与编辑器」的提交语义；前端按 `(hostId, requestId, clientMsgId)` 匹配 ACK，等待 Origin 权威裁决后再播放完成动画（显式传递 `thisDesktopWon` 标志，不再硬编码判断 `winner == "popup"`）。
  - 跨 Mac 整窗取消（Cancel All）冻结目标快照、并发派发、逐 Mac 展示部分失败，不阻塞慢速对端之外的本机操作。
  - **请求待办选择器**：绑定 Origin 的 `todo.list.get` / `todo.op`；提交远端答案时只传选中的 `todoIds` 与用户原始输入文本，由 Origin 统一解析并出队，避免桌面端与 Origin 重复拼装待办正文。
  - **草稿保留**：Origin 因调用方异常断开（`cancelReason == "caller_disconnected"`）撤回请求时，接收方写入自有远端草稿存储（键 `(hostId, trustedSessionKey, originFingerprint)`），同会话重发时自动认领回填；人工取消或被抢答不留草稿。
  - **大消息自动拉取（`> 128 KiB`）与唤醒补发**：超大请求自动在原会话页内加载完整正文（加载/失败态禁止提交）；休眠醒来的快照补发合并为一次到达提醒，不反复弹气泡也不误唤醒已收起的小窗。
- **远端附件只读预览与路径隔离**：
  - 远端条目隐藏「聚焦终端 / 打开项目目录 / 在访达中显示 / 本地 Git 信息 / 权限本地 Diff 探测」（含悬停、右键与快捷键入口）。
  - 远端附件不走 `attachments_exist` 与本地拖出；列表先展示内联缩略图或类型图标，点选时由 Rust 按 `(window, uiRequestKey, index)` 解析 `(hostId, originRequestId, assetId)`，经 `asset.get` 拉取并校验后落入私有只读临时目录（带原后缀），复检所有者与代次后送入现有右侧预览面板与原生 Quick Look，切换/终态/关窗自动清理。
  - 远端 Markdown（弹窗、Watch、Transcript）中的本地文件路径链接与本地图片路径**严格禁止**触碰接收方本机文件系统，避免误打开接收方同名文件。

### 7.2 Agents 控制台、新建任务与离开模式

- **状态模型**：`hosts[hostId] = { name, connection, receivePaused, capabilities, epoch, agentsByKey, away, recentProjects }`。
- **Agents 控制台（`AgentsView`）**：
  - 默认 **「全部 Mac」** 聚合视图，边栏按 `Mac → 项目 → 会话` 分组，顶部提供 Mac 筛选/切换器（保留既有运行中/空闲筛选独立工作）。
  - 清晰区分「对端离线」「本机 Broker 断连」「在线但已暂停弹窗（控制台仍可主动操作）」三种状态；离线 Mac 保留最近已知列表灰显只读、保留用户未发草稿、禁用远端写操作。
  - 选中 `(hostId, agentKey)` 切换 Watch 时立刻关闭旧 Watch、带代次丢弃晚到帧；远端 `InteractSlot` 等待 `interject.ack` 后再清空草稿（附件上传到目标 Mac）；远端 `TranscriptPane` 走 `transcript.get` 分页；`DiffBar` 仅对本机项目挂载。
- **新建任务（内嵌 `NewTaskPane` & 独立 `NewTaskView`）**：
  - 表单顶部新增**目标 Mac 选择器**（从某台 Mac 的项目 `+` 点入时自动预选该 `(hostId, workspace)`）。
  - 切换目标 Mac 时重置工作区、待办、Agent 就绪态、路线、权限、模型/推理档位与 Skills 目录（全部向目标 Mac 动态拉取 `task.options` / `task.skills`），**保留用户已输入的任务文本**；按 `hostId` 隔离权限偏好与启动回执，启动成功后按返回的 `(hostId, agentKey)` 精准跳转。
- **全局离开 / 静音模式（`AwayBanner` / `AwayMenu` / 托盘 / 桌面胶囊）**：
  - 菜单与横幅显式标明作用域：**本机** / **全部在线 Mac** / **逐台 Mac 独立开关**。
  - 「全部 Mac」操作并发扇出并回报每台结果，有离线/失败设备时呈现混合状态，绝不伪报全部成功。
  - 桌面胶囊聚合本机与未暂停接收对端的待答状态，「查看等待中」携带 `(hostId, requestId)` 精准定位，而「欢迎回来」自动检测仍只绑定当前正在操作的那台 Mac 的本地输入。

### 7.3 设置页、托盘菜单与 CLI

- **设置页**：将「通信渠道」下的「iOS App」卡片升级为**「多设备互联（iOS & Mac）」**（保留 `channel-ios` 锚点、`#start` 深链、手机引导清单——仅由 Broker + App + 活跃手机数驱动，配对 Mac 不会误勾掉手机步骤；纯 Mac 用户无需手机即可直接邀请/加入；设置搜索同时命中 iOS 与 Mac/互联/邀请/暂停等中英关键词）。
  - 设备列表分「手机」「Mac」两栏；Mac 行显示名称（可本地重命名）、在线/离线/已暂停状态、最后在线、**暂停接收弹窗**开关、撤销按钮。
  - 「添加 Mac」提供「生成邀请码（24h / 复制 / 倒计时 / 取消）」与「加入另一台 Mac（粘贴邀请码 / 展示 6 位安全码与状态）」，以及「待批准请求」列表。
- **托盘菜单（`gui_host.rs` / `tray_menu.rs`）**：
  - 签名与菜单项 ID 纳入稳定 `hostId`、在线态与暂停态（防止打开菜单期间改名或重连导致点击误命中）。
  - 顶部或二级分组直接提供：各台 Mac 状态一览、单台/全部「暂停接收远端弹窗」开关、以及跨 Mac 离开模式快捷开关；「待答」子菜单列出本机与远端条目（带 Mac 名）并点击精准聚焦。
- **CLI（`cli/ios_cmd.rs`）**：保留全部既有 `channel ios …` 命令与 `--agent-guide`，增量提供 `channel ios mac invite | join - | approve <id> [--deny] | pause|resume <name> | rename <name> <alias>`（邀请码经 stdin 读入）；`channel ios devices` 增加类型列，`channel ios revoke` 同时支持撤销 Mac。

---

## 8. 桌面 IPC 与存储变更

- **桌面 IPC `PROTOCOL_VERSION`：`6 → 7`**（原因：按 `docs/overview.md` 规则，新增带 `target_host` 的任务启动、插话、Watch、Away 与远端弹窗操作若被旧 Daemon 静默忽略并在本机执行，属于不可兼容误读，必须升号；同步更新 `docs/overview.md` IPC 历史与 `docs/specs/daemon-graceful-drain.md`，并在恢复连接上单独校检兼容门禁）。
- **MQTT 线协议 `PROTO`：保持 `1`**。
- **配置增量**：无需新增复杂配置树，仅复用 `channels.ios`（Broker 配置共用）；每台对端 Mac 的别名、暂停态、邀请/加入记录、待发队列存入 iOS 渠道私有状态与钥匙串。

---

## 9. 风险、已知边界与非目标（v2 演进）

| 项目 | 处理 / 边界 |
|---|---|
| 信任边界（对端 Mac = 手机全权） | 6 位 SAS 人工核对 + 明确批准；权限/Stop 确认顶部高亮目标 Mac 名；单对撤销立即断钥，不连坐其他 Mac |
| N 台 Mac 两两配对次数 | v1 为 $N(N-1)/2$（2 台=1 次，3 台=3 次，4 台=6 次）；v2 可在同一套两两密钥之上叠加「可选一键引荐」或「iPhone 一键撮合」 |
| 保留消息在不同 Broker 上的差异 | 计划 P0 在真实 EMQX / 本地 Mosquitto 上实测保留消息的覆盖、晚订阅补收与空载荷清除 |
| 非 macOS 平台空闲检测 | `idle.rs` 在 Windows/Linux 返回未知，自动退回保守推送（不误抑制手机） |
| **v1 非目标** | 三方自动圈子引荐；iPhone 端撮合 UI；主「历史」窗口跨 Mac 聚合（远端记录留在 Origin 历史）；跨不同 Broker 账号互联；经第三台 Mac 跳板中继；LAN 直连加速；远端项目 Git Diff/Stage；Windows/Linux 实机验收 |

---

## 10. 验收标准

1. **配对与安全**：两台不同时在线的 Mac 用 `ahmac1.` 完成异步配对，重启任一端 Daemon 不丢状态；Broker/账号指纹不一致直接拦截；安全码不一致可拒绝；竞争请求触发 `contested` 作废；批准卡仅出现在邀请方本机与已配对手机（立即推手机），第三方 Mac 不可见不可批；撤销后旧密钥与通道彻底失效；日志与命令输出无任何密钥或邀请码。
2. **统一作答窗口与会话页**：Mac A 的提问、权限确认、Stop 确认（含无项目 Stop）、Agent 留言与离开汇报实时出现在 Mac B 合并作答窗口，按 `(hostId, project)` 与 `(hostId, session)` 精准合页排序；两台 Mac 存在完全相同的项目路径、请求 ID、序号与含冒号会话 ID 时零碰撞；权限/Stop 顶部高亮目标 Mac 名且按 `wireIndex` 提交；超过 128 KiB 压缩阈值自动 `request.get` 补齐；远端附件只读预览且绝不触碰接收方本机文件；首答胜出裁决唯一、失败保留草稿、跨 Mac 全部取消行为清晰。
3. **在席抑制与渠道联动**：Mac B 活跃且未暂停时抑制 Mac A 推手机，Mac B 暂停/空闲/断线后 Mac A 正常推手机；`alertAfterSecs = 0` 仍立即推；Broker 明文 presence 不含任何空闲值；在 Mac B 作答使 Mac A 的 IM 活跃槽回落 `popup`。
4. **多 Mac 控制台、新建任务与离开模式**：默认「全部 Mac」视图展示所有在线 Mac 会话且无二次回流；暂停 Mac A 弹窗后仍可在控制台 Watch / 插话 / 建任务（带目标 Mac 专属 Skills）；切换会话/目标 Mac 时丢弃晚到帧与旧目录；全局离开/静音扇出并准确展示部分离线状态；托盘与桌面胶囊精准路由。
5. **零回退与可靠性**：既有 iOS 手机全套回归（含 `wire-v1` 夹具、手机请求未压缩契约、设置向导与 `--agent-guide`）、本地单 Mac 弹窗/控制台/历史/待办测试与 Daemon 优雅换新（含在途远端草稿与未确认提交）全部通过。
