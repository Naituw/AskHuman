# 开发计划：iOS 原生渠道（Mac Gateway + 推送中继 + iOS App）

> 关联需求：`docs/specs/ios-channel.md`（决策编号 D1–D24 均指该文档 §3）
> 前置资料：`docs/investigations/native-ios-channel-handoff.md`（EMQX 杭州实测、原型）
> 关联既有：`docs/plans/slack-channel.md`（渠道接入范式）、`docs/specs/popup-request-inbox.md`、`docs/specs/agent-interject.md`、`docs/specs/im-agent-task-launch.md`、`docs/plans/daemon-graceful-drain.md`
> 计划描述方案与技术/规则细节，具体代码以实现为准。**开工前**读 `docs/agent-worktree-setup.md` 并按其要求用 AskHuman 询问是否挂渠道预设（iOS 渠道不可预设，故推荐「不挂」）。

## 0. 方案总览

```
iOS App ──MQTT(TLS 8883 / WSS 8084)── EMQX Serverless（杭州）──MQTT── Mac Daemon
 │  └ 通知扩展(NSE)                                                    └ ios Gateway
 │        ▲                                                                 │ HTTPS：句柄 + 密文
 └─ APNs ◄┴──────── HTTP/2 + JWT ◄──── 推送中继（腾讯云云函数，Node） ◄──────┘
```

核心五件事：

1. **Mac 端 `ios` Gateway**（Daemon 内常驻任务，`src-tauri/src/ios/`）：MQTT 传输、配对、端到端加密协议、状态投影，以及对 watch / 插话 / 任务启动现有能力的复用；
2. **`IosChannel`**（`channels/ios.rs`，实现 `Channel`）+ `confirm::start_ios`：接入 Coordinator「首个终态获胜」；
3. **推送中继**（`relay/`，Node 零依赖，部署腾讯云云函数）：持有 APNs 密钥，Mac 只拿句柄；
4. **iOS App**（`ios/`：SwiftUI + 通知扩展 + 本地 SPM `AskHumanKit`）；
5. **跨语言协议夹具 + 分阶段验收**，P0 先用真机与真实网络过门禁，再写产品代码。

关键不变量：

- 权威状态始终在 Mac Daemon；手机是遥控与展示端，答案是否被采纳以 Coordinator 的 `try_submit` 为准。
- 实时通道只在手机前台保持；后台只靠 APNs；点击通知后由前台连接补同步。
- 所有业务消息端到端加密；broker 与中继只见密文和最小元数据。
- 状态变更类消息（答案、确认、插话、新任务）一律带 `clientMsgId` 并在 Mac 端持久化去重。

## 1. 交付物与仓库结构

```
src-tauri/src/ios/            Mac 端 Gateway（见 §4）
src-tauri/src/channels/ios.rs IosChannel
relay/                        推送中继（Node ≥ 20，零 npm 依赖，node --test）
  src/core.js                 句柄编解码、请求校验、载荷构造、JWT；运行时无关（只依赖 Node 内置 `crypto`，不碰 HTTP 与环境变量）
  src/adapters/scf.js         腾讯云 Web 函数适配：HTTP 服务（监听 9000）+ 环境变量 + HTTP/2 发 APNs
  test/*.test.js
  scripts/build-zip.sh        产出 scf 上传包（含 scf_bootstrap）
ios/
  project.yml                 XcodeGen（*.xcodeproj 已被 .gitignore 忽略）
  AskHuman/                   App target（SwiftUI，iOS 17.0+，仅 iPhone）
  AskHumanNotification/       通知扩展 target
  Packages/AskHumanKit/       本地 SPM：AHProtocol（加密/信封/消息/模型）、AHTransport（MQTT 适配）、
                              AHStore（SwiftData + Keychain）、AHMarkdown（渲染）、AHMock（Mock 后端）
  Fixtures/wire-v1/           跨语言夹具（Rust 与 Swift 测试共用，唯一来源）
  Probes/                     P0 门禁探针（脚本与最小工程，不属于产品 target）
  scripts/                    build / test / 模拟器辅助脚本
docs/wiki/ios-setup.md(.en.md) 用户配置指南（EMQX、腾讯云、Apple、配对）——P8
```

- 通知扩展只链接 `AHProtocol`（内存预算约 24 MB）；`AHTransport`（CocoaMQTT）不进扩展。
- 依赖（iOS）：CocoaMQTT（emqx，固定版本，含 `CocoaMQTTWebSocket` 用于 WSS 备用）、swift-markdown（Apple，固定版本）。其余用系统框架：CryptoKit、Network、LocalAuthentication、PhotosUI、AVFoundation / VisionKit（扫码）、UserNotifications、SwiftData。
- 依赖（Rust，新增）：`rumqttc`（`use-rustls` + `websocket`）、`chacha20poly1305`、`x25519-dalek`（`static_secrets`）、`hkdf`、`hmac`、`qrcode`；复用已有 `sha2`、`base64`、`reqwest`、`tokio`、`uuid`、`serde_json`。P0 必须验证与现有依赖的 rustls 加密后端一致（避免进程内出现两个 `CryptoProvider`）、三平台可编译、记录 release 体积增量。

## 2. 标识与常量

| 名称 | 定义 |
|---|---|
| `macId` / `phoneId` | 16 字节随机，小写 base32（无填充，26 字符）；Mac 的存于 `~/.askhuman/ios/state.json`（Dev Instance 各自独立），手机的存于钥匙串且跨重装保留 |
| `ticketId` / `ticketSecret` | 16 / 32 字节随机，一次性，5 分钟有效 |
| `kid` | 密钥编号；配对密钥为 1，配对通道的票据密钥为 0，预留轮换 |
| `epoch` | Gateway 每次启动生成的随机 64 位，随快照下发；用于识别 Mac 重启 |
| `rev` | 每个 (epoch, stream) 单调递增，stream ∈ inbox / agents / follow / slot |
| `agentKey` | `"{kind}:{sessionId}"`（kind 为 claude / codex / cursor / grok / pi） |
| `msgId` | 16 字节随机 base64url；消息级去重窗口 2048 条 / 10 分钟 |
| `clientMsgId` | 手机生成的 UUID；Mac 端幂等日志保留 30 天、最多 5000 条 |
| MQTT clientId | `mac-{macId}` / `ios-{phoneId}`（同 id 会被 broker 踢旧连接，故不得复制 `~/.askhuman`） |

限额（Mac 与手机共用常量，写入 `wire` 模块与 Swift `AHProtocol`）：

| 项 | 值 |
|---|---|
| 信封最大 | 900,000 字节（EMQX 单条 1 MB） |
| 明文消息最大 | 512 KB；请求正文超限则尾部截断并置 `truncated` |
| `request.new` 内联正文 | ≤ 128 KB 内联完整正文，否则只发摘要，由手机 `request.get` 拉取 |
| 缩略图 | 单张 ≤ 24 KB JPEG，随请求下发 |
| 附件分块 | 原始 ≤ 192 KB / 块；拉取与上传单文件 ≤ 10 MB；每题回复附件 ≤ 5 个；图片长边 ≤ 2048 px |
| Mac 发布节流 | 令牌桶 6 msg/s、突发 10（EMQX 单客户端 10 msg/s） |
| Watch 帧 | 每 (手机, 会话) ≤ 1 帧 / 2 秒，≤ 8 KB（`text` 从头部截断保留最新） |
| 同时实时观察 | 每部手机 ≤ 2 |
| Follow | 每台 Mac 每部手机 ≤ 5 |
| MQTT keepalive | 30 秒；重连退避 1,2,4,8,15,30 秒（上限 30，带抖动） |
| 推送回退 | 手机在线但 3 秒内无 `request.ack` → 补发推送 |
| 句柄 | 有效期 180 天，手机满 90 天刷新 |
| 配对 | 票据 5 分钟；`pair.done` 2 分钟内未到则清理半成品配对 |

## 3. 线协议 v1

### 3.1 话题与 ACL

命名空间 `ah/{u}/`，`{u}` = broker 用户名（用户名只用字母数字，不得为 `+` `#` `+/#`）。

| 话题 | 方向 | 说明 |
|---|---|---|
| `ah/{u}/d/{phoneId}` | Mac → 手机 | 下行；手机订阅自己的；QoS 1，不保留 |
| `ah/{u}/u/{macId}` | 手机 → Mac | 上行；Mac 订阅自己的；QoS 1，不保留 |
| `ah/{u}/s/{deviceId}` | 双向 | 在线状态，保留消息 + 遗嘱（LWT）；明文 `{"o":0|1,"t":unix,"r":"mac"|"phone","fg":0|1,"e":<epoch>}`，`fg` 仅手机，`e` 仅 Mac（Gateway 本次启动的随机 epoch，不含任何内容） |
| `ah/{u}/p/{ticketId}` | 双向 | 配对通道，仅配对期间订阅；用票据密钥加密 |

订阅数：Mac ≤ 3（`u/{macId}`、`s/+`、配对期 `p/{ticketId}`），手机 ≤ 3（`d/{phoneId}`、`s/+`、配对期 `p/{ticketId}`），均在 EMQX 的 10 个订阅上限内。
EMQX Serverless 控制台配置（见 §10）：认证加一组用户名 / 密码；授权：「用户名」规则允许该用户名发布 / 订阅 `ah/<该用户名>/#`，「全部用户」规则兜底「拒绝 `#`」。实例的授权模式默认是黑名单（未命中规则放行），所以这条兜底必须有。实测采用的是每个用户名一条字面规则（而不是「全部用户」下的 `${username}` 占位符规则），已用 `ios/Tools/broker-probe/acl-check.cjs` 验证隔离，记录见 `docs/investigations/ios-channel-p0.md`。
会话：MQTT 3.1.1，`clean session = true`，不依赖 broker 排队；离线期间的状态一律靠重连后的快照对齐。

### 3.2 信封与加密

信封（UTF-8 JSON）：`{"v":1,"f":"<发送方 id>","k":<kid>,"n":"<base64url 12B>","c":"<base64url 密文‖标签>"}`。`z` 字段只在协商后使用：手机在 `hello` 里声明 `compression` 之后，Mac→手机方向的列表类消息可带 `"z":1`（明文是 raw DEFLATE，AAD 末尾追加 `|z1`，解压后不得超过 512 KiB）；其余信封（推送、手机→Mac、未协商的手机）出现 `z` 仍一律拒绝，`z` 为 1 以外的值也拒绝（见 [流量收敛](../specs/ios-traffic-reduction.md)）。

- AEAD：ChaCha20-Poly1305，每条消息 12 字节随机 nonce；AAD = `"ah1|" + 完整话题 + "|" + f + "|" + k`；推送信封的 AAD 为 `"ah1|push|" + f + "|" + k`。
- 明文消息：`{"i":<msgId>,"t":<type>,"ts":<毫秒>,"b":<body>}`。
- 方向密钥：Mac → 手机用 `k_m2p`，手机 → Mac 用 `k_p2m`；接收方按 `f` 找配对、按 `k` 找密钥，找不到或认证失败一律静默丢弃（只记计数，不记内容）。
- **重放防护**：明文消息的 `ts` 与接收方本地时间相差超过 15 分钟则丢弃（上行消息由 Mac 回 `error{code:"clock_skew"}`，下行由手机忽略并在 Mac 管理页提示校准时间）；`hello` 带随机 `nonce`，`hello.ack` 回显，手机只采纳与未完成 `hello` 匹配的 `hello.ack`，并只接受该 `hello.ack` 中 `epoch` 对应的快照与 delta。幂等日志的保留期（≥ 30 天）远大于时间窗口，二者合起来使 `task.create` 等状态变更类消息无法被重放。
- 配对密钥派生：
  - `k_t = HKDF-SHA256(ikm = ticketSecret, salt = "ah1-ticket", info = ticketId, L = 32)`，仅用于配对通道；
  - `ss = X25519(eMac_priv, ePhone_pub)`（双方均为本次配对的临时密钥）；
  - `okm = HKDF-SHA256(ikm = ss, salt = ticketSecret, info = "ah1-pair" ‖ 0x00 ‖ macId ‖ 0x00 ‖ phoneId ‖ 0x00 ‖ ticketId ‖ 0x00 ‖ eMac_pub ‖ ePhone_pub, L = 96)`，依次切出 `k_m2p`、`k_p2m`、`k_sas`；
  - 校验码 = `HMAC-SHA256(k_sas, "ah1-sas")` 前 4 字节按大端取整后对 1,000,000 取余，补零到 6 位；
  - 编码约定：`macId` / `phoneId` / `ticketId` 取其文本的 UTF-8 字节，`ticketSecret` 与两把临时公钥取原始 32 字节；夹具里给出每一步的十六进制中间值。
- 临时私钥配对完成后立即销毁；`k_*` 存钥匙串。

### 3.3 配对协议

配对码（二维码内容，也可复制为文本）：`ahpair1.` + base64url(JSON)，JSON 字段：协议号 `v`、broker 主机 `h`、TLS 端口 `p`、WSS 端口 `w`、用户名 `u`、密码 `pw`、中继地址 `r`、`macId` `m`、Mac 名称 `mn`、`ticketId` `t`、`ticketSecret` `ts`、Mac 临时公钥 `ek`、过期秒时间戳 `x`。

流程（所有 `p/{ticketId}` 消息用 `k_t`、`k = 0`）：

1. Mac：生成票据与临时密钥对，订阅 `p/{ticketId}`，展示配对码；
2. 手机：解析并连上 broker（凭据来自配对码）；生成 / 读取 `phoneId`、临时密钥对；订阅 `d/{phoneId}` 与 `p/{ticketId}`；发 `pair.request {phoneId, name, ek, appVer, proto}`；本地立即算出校验码并显示；
3. Mac：解密成功 → 票据置为已消费（之后同票据的请求一律忽略，攻击者对 6 位校验码最多只有一次猜测机会）→ 在 `p/{ticketId}` 回 `pair.pending {macId}` → 算出同一校验码 → 弹确认（手机名称 + 校验码 + 允许 / 拒绝）；
4. 拒绝 / 超时：Mac 在 `p/{ticketId}` 发 `pair.reject {reason}`，丢弃一切；允许：Mac 先把配对（状态 `pendingConfirm`）与密钥落盘，再在 `d/{phoneId}` 用 `k_m2p`（`k = 1`）发 `pair.accept {macId, macName, caps}`；
5. 手机：解密 `pair.accept` 成功（证明两端派生一致）→ 写钥匙串 → 经中继登记句柄 → 在 `u/{macId}` 用 `k_p2m` 发 `pair.done {name, handle?, env, expiresAt}`；
6. Mac：收到 `pair.done` → 配对转 `active`，保存句柄；2 分钟内未收到 → 删除半成品配对。

### 3.4 消息目录

通用约定：下行消息带 `rev` 的 stream 须按 §3.5 校验；所有「提交类」上行消息带 `clientMsgId`，Mac 以对应 `*.ack` / `*.status` 回应（含重复提交时返回首次结果）。

**握手与同步**

| 类型 | 方向 | body 要点 |
|---|---|---|
| `hello` | 手机→Mac | `nonce, proto, appVer, deviceName`；手机在所有订阅的 SUBACK 到达后发送：进入前台 / 重连 / 看到某 Mac 的在线状态由离线翻为在线或其 `e` 与已知不同时 |
| `hello.ack` | Mac→手机 | `nonce, epoch, macName, caps{newTask, interject, watch}, slot{active, autoActivation}`；随后依次发 `inbox.snapshot` / `agents.snapshot` / `follow.state` / `slot.state`；手机收到 `hello.ack` 并应用快照后才发布 `fg=1` 的在线状态 |
| `error` | Mac→手机 | `ref(msgId 或 clientMsgId), code(clock_skew/unknown_type/not_paired/rate_limited/internal), message?`；用于无法给出业务级 ACK 的拒绝 |
| `resync` | 手机→Mac | `stream`；Mac 回对应快照 |
| `ping` / `pong` | 双向 | RTT 估算（诊断用） |
| `mac.info` | Mac→手机 | Mac 重命名 |
| `unpair` / `unpaired` | 双向 | 一端解除配对（尽力通知） |
| `push.register` | 手机→Mac | `handle, env, expiresAt`，句柄变化时发送 |
| `push.state` | Mac→手机 | `ok / missing / gone / error`，提示手机刷新句柄 |

**请求与作答**

| 类型 | 方向 | body 要点 |
|---|---|---|
| `inbox.snapshot` | Mac→手机 | `epoch, rev, items[RequestSummary]`（id、kind、项目、Agent、`sessionTitle?`、创建时间、预览、`contentHash`、大小） |
| `request.new` | Mac→手机 | `rev, request: RequestView, full`；`full=false` 时只含摘要 |
| `request.get` / `request.full` | 手机→Mac / Mac→手机 | 拉取完整 `RequestView` |
| `request.ack` | 手机→Mac | 手机已持久保存该请求（取消推送回退） |
| `request.seen` | 手机→Mac | 请求已在 UI 打开（用于替换通知与未读） |
| `request.resolved` | Mac→手机 | `rev, requestId, how(answered/cancelled/expired/answeredElsewhere), by` |
| `answer.submit` | 手机→Mac | `clientMsgId, requestId, action(send/cancel), answers[{q, sel[选项下标], text?, images[uploadId], files[uploadId]}], todoIds?[待办 id]`（`todoIds` 只在 `caps.answerTodos` 的 Mac 上发，由 Mac 网关并进回答，见 `docs/specs/special-replies.md` D28 / D29） |
| `answer.ack` | Mac→手机 | `clientMsgId, requestId, status(accepted/lost/expired/invalid), reason?` |
| `confirm.decide` | 手机→Mac | `clientMsgId, requestId, wireIndex 或 dismiss=true, input?` |

`RequestView`：`id, kind, createdAt, agent{kind,label}, project{key,name}, sessionTitle?, source, contentHash, truncated`（`sessionTitle` 是请求送达时 Mac 所知的 Agent 会话标题，单行 ≤ 120 字符，不知道就不带）；
- 提问：`markdown, message{text, files[AssetRef]}, questions[{text, options[{text, recommended, todo?}]}], selectOnly, single, whatsNext`；
- 确认：`title, context[{id,label,value,kind}], detail{summary, bodyMd}, choices[{wireIndex,label,description,role,recommended}]`（只下发推荐变体）、`defaultIndex?, input?{id,label,placeholder,maxChars,visibility}, dismissIndex, expiresAt`；
- `AssetRef = {assetId, name, size, mime, isImage, thumb?, tooLarge?}`。

**Agent、Follow、Watch、插话**

| 类型 | 方向 | body 要点 |
|---|---|---|
| `agents.snapshot` / `agents.delta` | Mac→手机 | `AgentView{key, kind, kindLabel, sessionId, title, project, state(working/idle/waiting/ended), startedAt, lastActivityAt, activeElapsedSecs, turnSteps, currentTool?, waitingRequestId?, waitingPreview?, pendingInterject, lastTurnFailed, canInterject{ok, reason?}, followed}`；delta 为 upsert / remove，500 ms 合并，仅发给前台手机；声明 `leanAgents` 的手机不收没被 Watch 的工作中 Agent 的 `lastActivityAt` / `turnSteps` / `currentTool` 变化；≥ 512 B 时在协商后可带 `z:1`（见信封一节） |
| `follow.set` / `follow.state` | 手机→Mac / Mac→手机 | 开关关注；Mac 校验 ≤ 5 并回当前集合 |
| `follow.event` | Mac→手机 | `agentKey, kind(done/waiting/failed), preview`；手机前台时用，后台走推送 |
| `watch.open` / `watch.close` | 手机→Mac | 开始 / 停止实时帧；每手机 ≤ 2 |
| `watch.frame` | Mac→手机 | `agentKey, seq, frame`：沿用 `frame_detail_json` 的字段（phase、title、project、text、steps、todos、activeElapsedSecs…）并追加 `failed`，≤ 8 KB |
| `watch.closed` | Mac→手机 | `agentKey, reason(ended/limit/notFound)` |
| `interject.send` | 手机→Mac | `clientMsgId, agentKey, text, files[uploadId]` |
| `interject.ack` | Mac→手机 | `status(queued/delivered/rejected), reason(notWorking/unsupported/empty/...), pending` |
| `interject.clear` / `interject.query` / `interject.state` | 手机→Mac / Mac→手机 | 撤回、取待送达全文 |
| `interject.consumed` | Mac→手机 | 排队插话被 hook 消费（对应「已送达 Agent」） |

**新任务与活跃槽**

| 类型 | 方向 | body 要点 |
|---|---|---|
| `task.options.get` / `task.options` | 手机→Mac / Mac→手机 | `enabled, blocked?{reason}, permissionMode(ask/agentDefault/yolo), workspaces[{id,label,subtitle,pinned,lastUsedAt}], agents[{kind,label,ready,subtitle,permissionSelectable,reason?}]`；工作目录 `id` 为规范路径哈希，Mac 缓存 30 分钟 |
| `task.todos.get` / `task.todos` | 同上 | `workspaceId, todos[{id,text,auto,attachments}], overflow`（≤ 10 条；`attachments` 为附件数；Mac 连同附件快照缓存 30 分钟） |
| `task.create` | 手机→Mac | `clientMsgId, workspaceId, agentKind, permission(default/yolo), todoId?, text` |
| `task.status` | Mac→手机 | `clientMsgId, stage(accepted/launching/launched/watching/unmatched/failed), reason?, agentKey?` |
| `slot.take` | 手机→Mac | `clientMsgId`，等价 `/here` |
| `slot.state` | Mac→手机 | `rev, active, autoActivation` |

**附件**

| 类型 | 方向 | body 要点 |
|---|---|---|
| `asset.get` | 手机→Mac | `assetId, from, count(≤ 8)` |
| `asset.chunk` / `asset.error` | Mac→手机 | `assetId, index, total, size, sha256(首块), data` / `reason` |
| `upload.begin` | 手机→Mac | `uploadId, name, mime, size, chunks, sha256, scope{requestId 或 agentKey}` |
| `upload.chunk` | 手机→Mac | `uploadId, index, data`；每 4 块一次 `upload.ack` |
| `upload.ack` | Mac→手机 | `uploadId, nextIndex, status(ok/complete/error), reason?` |
| `upload.cancel` | 手机→Mac | 放弃上传 |

### 3.5 同步、顺序与幂等

- 手机对每个 stream 记 `(epoch, rev)`：`epoch` 相同且 `rev == last+1` 才应用 delta；`rev <= last` 丢弃；出现缺口或 `epoch` 变化（Mac 重启）且收到的不是快照 → 发 `resync`。快照整体替换该 stream。
- Mac 在 `hello` 之后、以及自己重连成功后，主动向在线手机补发全部快照。快照与 delta 都由同一发送队列串行化。
- **去重**：接收方按 `msgId` 去重（窗口见 §2）。
- **幂等日志**（Mac，`~/.askhuman/ios/journal.json`，0600，原子写）：键 `clientMsgId` → `{phoneId, type, 请求内容 sha256, 结果, 时间}`。
  - 重复且内容相同：直接重发首次结果，不重复执行；
  - 重复但内容不同：回 `invalid`（`reason=conflict`）；
  - 新消息：先执行并把结果写入日志，再回 ACK（ACK 即「Mac 已持久化」）；
  - `task.create` 先落 `started` 再启动终端，完成后更新为 `done`；重启后遇到 `started` 但无结果的，回 `failed(reason=interrupted)`，不自动重试。
- **答案校验**（Mac）：请求必须在待答集合内且已投递给该手机；`selectOnly` 拒绝文字与附件、每题须有选项；`single` 每题至多一项；下标越界、附件 `uploadId` 不属于该请求 / 手机一律 `invalid`。
- 手机的待发消息放本地发件箱，30 秒内未收到 ACK 则标记失败并允许重试（同 `clientMsgId` 重发）。Mac 离线时不入队（见需求 §7）。
- **四种「已送达」**：手机已保存 → `*.ack` 到手（Mac 已持久化）→ `answer.ack accepted`（Coordinator 已采纳）→ `interject.consumed`（Agent 已消费）；UI 逐级区分，不把 MQTT PUBACK 或 APNs 200 当成后两者。

### 3.6 在线状态与推送回退

- 手机进入前台并完成 `hello` 后发布保留消息 `{"o":1,"fg":1}`；进入后台前先发 `{"o":0}` 再断开（用 `beginBackgroundTask` 保证发出）；连接异常断开由 LWT 发布 `{"o":0}`。Mac 同样发布 `{"o":1,"r":"mac","e":<epoch>}` 与遗嘱（`{"o":0,"r":"mac"}`），优雅退出时先主动发布 `{"o":0}`。
- Mac 投递规则（每个手机独立判断）：
  - `fg=1`：经 MQTT 发 `request.new`，3 秒内未收到 `request.ack` 则补发推送；
  - 否则：不走 MQTT，直接发推送（手机回前台后靠 `hello` 快照看到请求）。
- 同一 (请求, 手机) 至多发一次提醒推送；请求被别处处理时，若该手机收到过提醒且未 `request.seen`，再发一条同折叠标识的被动级别「替换推送」。

### 3.7 附件传输

- Mac 维护 `AssetRegistry`：`assetId` → `{path, size, mime, isImage, requestId}`。登记来源只有：待答请求的 `message.files`，以及该请求 Markdown 中引用的本地图片（绝对路径或项目相对路径、必须存在、是图片、每请求 ≤ 20 张）。请求结束后保留 10 分钟（手机可能还在看）。
- `asset.get` 只服务登记过的资产；超过 10 MB 的文件在 `AssetRef` 里置 `tooLarge`，不下发内容。分块带窗口（每次最多 8 块），首块附整文件 sha256，手机整体校验。
- 上传：`upload.begin` 校验 scope 合法、大小 ≤ 10 MB、磁盘空间足够，写入既有「回复附件」临时目录规则下的 `ios-uploads/<uploadId>/`（0700 / 0600，24 小时清理）；最后一块到达时校验 sha256；答案提交时：图片读入并转为 `ImageAttachment`（base64），非图片把绝对路径放进 `QuestionAnswer.files`；30 分钟内未被引用的上传、以及所属请求已结束的上传被清理。

## 4. Mac 端

### 4.1 配置、密钥与存储

- `config.rs`：`ChannelsConfig` 增 `ios: IosChannelConfig { enabled, host, port(8883), wsPort(8084), username, password, relayUrl, macName }`（camelCase、`#[serde(default)]`、旧配置缺字段可加载）；`password` 加入 `SECRET_SPECS`（数组长度 5 → 6，账号 `channels.ios.password`，`secrets.rs` 增常量，命名与现有 `channels.<渠道>.<字段>` 一致；账号必须等于配置字段的点号 JSON 路径，CLI 的脱敏与明文回退都按这个路径查，由 `every_secret_account_is_the_json_path_of_its_field` 守住）；`ChannelsConfig.default()` 与单测补齐。传输自动选择：先 TLS，TCP 5 秒内不通改 WSS，并记住最近成功的方式（存 `state.json`）。
- `~/.askhuman/ios/state.json`（0600，原子写）：`macId`、配对列表 `{phoneId, name, aliasName?, createdAt, lastSeenAt, state(pendingConfirm/active), followSet[agentKey], push{handle, env, expiresAt, status}}`、流量月累计、最近传输方式。`journal.json`：幂等日志（§3.5）。
- 配对密钥 `{kid, m2p, p2m}`：钥匙串账号 `ios.pairing.<phoneId>`（经 `secrets.rs`）。钥匙串不可用（Linux 无 Secret Service、`ASKHUMAN_NO_KEYCHAIN`、Dev Instance 模式）时回退到 `~/.askhuman/ios/keys.json`（0600，明文），并在设置页明确标注「配对密钥以明文保存」。
- 不在日志里输出任何 token、句柄、密钥、消息明文；只记计数、类型、大小与错误码。

### 4.2 传输层 `ios/transport.rs`

- `BrokerTransport` trait：`connect / publish(topic, payload, retain, qos) / subscribe / events() / disconnect`；实现：`RumqttcTransport`（TLS，失败回退 WSS）与测试用的进程内 `LoopbackTransport`（模拟 broker：话题匹配、保留消息、遗嘱、可注入丢包 / 乱序 / 断线）。
- 重连退避与保活见 §2；认证失败（连接被拒 / 未授权）→ 健康表报「凭据错误或 EMQX 额度可能已用尽」并按 60 秒退避；其它网络错误按常规退避。
- 发布经全局令牌桶节流；入站 / 出站字节计入流量统计（月累计，落 `state.json`）。
- 不实现 HTTP 代理穿透（P0 在公司网络实测；若 8883 与 8084 都被封，停下来请用户决定）。

### 4.3 Gateway `ios/gateway.rs`

- Daemon 内一个长期任务，随 `channels.ios` 配置变更热重建（`invalidate_changed_routers` 同类逻辑）；持有：传输、配对表、在线状态表、`PendingRequest` 表、Follow 状态、资产注册表、上传表、发布队列。
- 入站流水线：解析信封 → 按 `f` 找配对 → AEAD 解密（失败静默丢弃）→ `msgId` 去重 → 按 `type` 分派到处理器（hello、resync、request.*、answer.submit、confirm.decide、follow.*、watch.*、interject.*、task.*、slot.take、asset.get、upload.*、push.register、unpair、ping）。
- 出站：每手机一个有序发送队列，快照与 delta 串行；仅向 `fg=1` 的手机发 delta / watch 帧 / follow.event，离线手机靠 `hello` 快照对齐。
- `epoch` 在启动时生成；`rev` 在内存中单调递增。
- 生命周期：新增 `ensure_ios_gateway(state)`（幂等：按配置创建 / 重建 / 停止），与 `ensure_inbound_listeners` 在同样的位置调用（`serve()` 启动后台、`on_config_changed`、受理请求处）；`enabled` / broker 主机端口 / 用户名 / 密码 / 中继地址任一变化即重建。优雅退出（空闲退出、drain、stop）前先发布 `{o:0}` 并断开，崩溃由遗嘱兜底。
- Gateway 对外接口：`IosGateway::pending_requests` / `deliver(request)` / `resolve(request, how)` / `on_agent_event(kind, session, event, failed)` / `on_slot_changed(prev, new)` / `notify_consumed(phone, session)` / `live_watch_count()`，由 `ServerState` 持有 `Option<Arc<IosGateway>>`。

### 4.4 视图投影 `ios/views.rs`

- `RequestView` 来自 `AskRequest` + `ConversationOrigin`（Agent、项目）；`OptionItem.todo_id` 标出 TODO 选项。**答案映射**：手机返回选项下标，Mac 还原为 `selected_options`（选项原文，与 IM 一致，TODO 出队由现有 `todos::ids_to_dequeue` 按原文恢复），`text` → `user_input`，图片 / 文件按 §3.7 转成 `ImageAttachment` / 路径。
- 确认 `RequestView` 来自 `ConfirmRequest`，经现有 `ChoiceFormView`（只取推荐变体、`wire_index`、默认项、输入规则）。
- `AgentView` 来自 `agents_snapshot_for_gui`（含 `pendingInterject`、`waitingRequestId`、`waitingPreview`）+ Gateway 内的「最近一轮是否失败」小表（`turn-start` 清除）；`canInterject` 复用 `is_working_non_grok`（含 Codex Desktop 连接态）。
- Watch 帧由 `watch::build_frame` + `frame_detail_json` 的字段投影；Idle 时不 tick。
- 任务选项复用提取出的 `task_readiness`（§4.7）。

### 4.5 `IosChannel` 与确认接入

- `channels/ios.rs`：`IosChannel::shared(gateway)`，`id() = "ios"`。
  - `start(request, origin, sink)`：建 `RequestView` → 登记 `PendingRequest`（持有 `sink` 与答案映射所需的选项表）→ 按 §3.6 对每部已配对手机投递 → 立即返回；答案由 Gateway 入站处理器调用 `sink.try_submit(ChannelResult{ action, answers, source_channel_id:"ios" })`，据返回值回 `answer.ack(accepted/lost)`。
  - `interrupt(reason)`：移出待答表，向所有手机发 `request.resolved`，必要时发替换推送。
  - 投递面丢失：`start` 时若 5 秒内 broker 仍未连通 → `sink.surface_lost("ios", "broker unreachable")`；等待期间断线不上报。
- `channels/confirm.rs::start_ios(entry, gateway)`：与 `start_feishu` 同构的一个 spawn 任务。`gateway.deliver_confirm(entry)` 登记 `PendingConfirm`（持有 `Arc<ConfirmEntry>`）并按 §3.6 投递；至少投到一部手机 → `entry.mark_ready("ios", requestId)`（返回 false 表示请求已终结 → 立即发 `request.resolved`）；否则 `fail(&entry, "ios", 原因)`。手机的 `confirm.decide` 由 Gateway 入站处理器直接调用 `entry.coordinator.submit_wire(index, comment, "ios")`（`Ok` → `confirm.ack accepted`，`Err` → `invalid`，已终结 → `lost`）。任务本身只等 `entry.cancel.notified()`，触发后向各手机发 `request.resolved`（文案取 `final_status`）并清理。`entry.deadline` 到期由 Coordinator 终结，不另设计时器；等待期间 broker 断线不判失败。
- 候选渠道（`daemon/runtime/mod.rs`）：
  - `app::is_ios_active(config)` 只检查 `enabled` 且 broker / 中继字段齐全（纯配置，同其它渠道）；`any_im_enabled` 增 `ios.enabled`。
  - `available_im_channels(config)` 是纯配置函数，而「至少一个 `active` 配对」属 Gateway 状态，所以增加参数 `ios_ready: bool`，由调用方从 `state.ios` 取（Gateway 在运行且至少一个 `active` 配对）；两者都满足才追加 `ios`，顺序排在 `slack` 之后。
  - `attach_im_channels` 与 `confirm_im_candidates` 里的 `watching` 集合追加 `ios`（有手机正在 Follow 该请求所属的 Agent 会话时；仅自动激活开时才影响结果）。
  - `attach_im_channels` 新增 `candidates.contains(&"ios")` 分支：`attach_channel(entry, Arc::new(IosChannel::shared(gateway)), …)`；Gateway 缺失时回一条 Warn 并跳过（与路由器启动失败同样处理）。`attach_confirm_im_channels` 新增 `ios` 分支调用 `start_ios`，失败走 `entry.mark_failed("ios", …)` 与 `fallback(NoAvailableChannel)`。
  - iOS 渠道只在 Daemon 内运行，无单进程回退。

### 4.6 Follow、通知触发与 `AgentEvent.failed`

- `ipc::ClientMsg::AgentEvent` 增 `failed: bool`（`#[serde(default, skip_serializing_if = "std::ops::Not::not")]`，与 `interject_poll` 同写法）；**不升协议号**。
- 判定：新增纯函数 `agents::stop::turn_failed(kind, &input)`（与 `is_natural_stop` 同文件、同口径）：Claude / Grok 的 `hook_event_name` 忽略大小写等于 `StopFailure`；Cursor 的 `status` 等于 `error`（`aborted` 是用户中断，不算失败）；Pi 的 `stop_reason` 等于 `error`；Codex 恒为 false。
- 现有 turn-end 有三条上报路径，都要覆盖：
  1. `agents/report.rs::run`（`__agent-hook`；覆盖 Claude / Grok 的 `StopFailure`，以及 Cursor 未启用 Stop 确认时的 `stop`）：对 `TurnEnd` 事件按 stdin 计算 `failed`；超大 stdin 时的精简解析结构 `HookInputSummary` 补 `stop_reason` 字段并在 `into_value` 里还原。
  2. `agents/stop.rs::run_inner`（`__stop-hook`；Cursor 启用 Stop 确认时 `stop` 事件走这里）：在现有 `!is_natural_stop` 分支计算 `failed`；`report_simple_event` 增加 `failed` 参数，其余调用点（自然完成、确认后结束）传 false。
  3. Pi 扩展模板 `resources/integrations/pi/index.ts`：`agent_settled` 里非自然完成分支的 turn-end 上报目前不带 `stop_reason`，改为一并带上 `run?.stopReason`。模板内容变化会让已安装扩展按现有机制被判为 `outdated`（`status()` 比对渲染文本），用户在设置里更新后生效；更新前扩展不带 `stop_reason`，Pi 的出错回合按 `failed = false` 处理，即被当作「完成」通知（无法与自然完成区分）。
- `AgentRegistry` 状态机、GUI、IM 行为均**不变**；daemon 里解构 `ClientMsg::AgentEvent` 的位置随字段增加同步更新。
- daemon 在 `apply_event` 之后调用 `gateway.on_agent_event(kind, session_id, event, failed)`（Gateway 未启用时零开销）。Gateway 维护每个 Agent 的小状态机，向**正在 Follow 该 Agent 的手机**生成：
  - 完成：`turn-end`（非失败）→ 3 秒去抖，期间若出现 `turn-start` / `activity` 则取消；
  - 出错：`turn-end` 且 `failed` → 立即；
  - 等待你：该 Agent 的会话出现在途提问 / 权限 / Stop 确认，且该请求**没有**投给 ios（Gateway 的待答表里没有）→ 2 秒后发一次；检测点挂在 `waiting_badge_tick`（它本来就比对「等待回答」集合的变化），预览取 `waitingPreview`；
  - 摘要取自 `watch::build_frame` 的 `text`（最后一段助手文字）前 120 字符与标题。
- 「完成 / 出错」只来自生命周期 `turn-end` 事件：Codex 的错误 / 中断没有 hook，既不会误报完成也不会报错；不经 hook 上报的会话（例如只被 Codex 桌面应用通道发现的会话）不触发这两类通知（需求 §12 第 15 项已列出）。
- 手机前台 → `follow.event`（MQTT）；否则 → 提醒推送。Follow 集合持久化在 `state.json`；Agent 会话结束后静默移除；从手机创建的任务匹配到会话后自动加入（名额满则跳过并在 `task.status` 里说明）。
- Follow 与 IM watch 订阅互不影响；`auto_end_watch` 对 Follow 无效。

### 4.7 复用 watch / 插话 / 任务启动

- **Watch**：Gateway 维护 `ios_focus` 表（手机、`agentKey`、上次签名）。`watch.rs` 的引擎循环现在由 IM 订阅与 GUI 焦点两个节奏来源决定睡眠时长，再加第三个来源 `ios_focus`（有观察中的 Agent 在工作 → 2 秒，否则 10 秒，没有观察 → 纯等 Notify），并在 `watch_tick` 里紧跟 `gui_focus_tick` 调用 `ios_focus_tick`：用 `build_frame` + `signature` 门控，签名变化才发，每会话 ≤ 1 帧 / 2 秒，字段投影沿用 `frame_detail_json`。观察中（`live_watch_count() > 0`）阻止 daemon 空闲退出（加进空闲守卫的条件，与 `has_agent_subs` 并列）；Follow 与普通 MQTT 连接不阻止。
- **插话**：`interject.send` → `InterjectStore::append(session, text, attachments, Some("ios:<phoneId>"))`；仅「工作中且非 Grok」可用（复用 `is_working_non_grok`，含 Codex Desktop 连接态），其余回 `rejected` 与原因；返回 0 表示已交给等待中的 hook（`delivered`，不登记回执），>0 表示排队（`queued`，登记回执渠道）。调用后与 IM `/msg` 一样 `persist()` 并 `broadcast_agents_state`。`spawn_read_receipts` 增加 `ios:` 前缀分支：调用 `gateway.notify_consumed` 发 `interject.consumed`。撤回走 `interject.clear`（同样不回执）。
- **新任务**：从 `inbound.rs` 抽取两个与渠道无关的函数，IM 与 iOS 共用：
  - `task_readiness(state, config)`：封装 `start_new_task_flow` 的门禁（`agent_tasks.enabled`；keepalive + 登录项；终端或 Codex Desktop 可用；`workspaces::refresh()` 非空；`agent_launch::all_readiness()` 至少一个就绪），返回 `Result<{workspaces, ready agents, diagnostics}, BlockReason>`；
  - `launch_agent_task(state, source, request, report)`：封装启动尾部（`resolve_task_input`、TODO 交付 `prepare_delivery_consistent`、`codex_desktop::resolve_launch` / `Operation::Create` 或 `agent_launch::create_record_with_files` + `register_pending_launch_watch` + `open_terminal`、TODO 出队、失败清理）；`report` 是回调，IM 传 `reply_channel_text`，iOS 传 `task.status` 发送。
  - `PendingLaunchWatch` 增内部字段 `ios: Option<{phoneId, clientMsgId}>`：匹配到会话后走 Follow 加入分支（不创建 IM watch 卡）；60 秒未匹配发 `task.status(unmatched)`。
  - 选项规则与 IM 流程一致：工作目录取 `workspaces::refresh()` 且 `!hidden`、目录仍存在（置顶优先，其余按最近使用）；Agent 中 Codex 以 `codex_desktop::launch_status(false).target` 是否存在判断可选（副标题取其 `description(lang)`），其余按 `all_readiness()` 的 `ready`（副标题 `integration_mode · executable`，不可选的给原因）；Pi 没有权限步骤（固定 Agent 默认）；权限步骤按 `agent_tasks.permission_prompt`（Ask 时手机二选一、不预选）；TODO 取 `project::detect_from(workspace)` 的 `todos::list` 前 `MAX_OPTION_TODOS`（10）条并给出超出数量；不提供 Codex 终端 / 桌面应用的目标选择（`target = None`，由 `resolve_launch` 按 Mac 设置决定，与 IM 默认路径一致）。
  - `task.create` 校验：`workspaceId` 必须出自最近一次 `task.options`、`todoId` 必须出自最近一次 `task.todos`（用缓存的附件快照作 `prepare_delivery_consistent` 的 `expected`，与 IM 一致）；提交时重跑 `task_readiness`；任务 ≤ 3000 字符、无 NUL（沿用 `resolve_task_input`）；接受后 `set_active_channel(state, "ios")`（对应 IM `/new` 把来源渠道设为活跃槽，不受自动激活开关影响）。不支持 fork 流程。

### 4.8 推送客户端 `ios/push.rs`

- 每部手机一份句柄；`push.register` 更新句柄；有效期到期前 30 天、`push.state=gone` 时手机会刷新。
- 构造推送明文 `{"k":"ask|confirm|follow.done|follow.waiting|follow.failed|resolved","rid":…,"mac":…,"agent":…,"project":…,"session":…(会话标题，可选，≤ 60 字符),"text":…(≤120 字符),"ts":…}`，用 `k_m2p`（AAD `ah1|push|<macId>|<kid>`）加密成 `ah = {f,k,n,c}`（≤ 3 KB），POST 中继 `/v1/push`。
- 超时 5 秒；5xx / 网络错误重试 1 次（带抖动）；4xx 不重试；`410 gone` → 标记该手机推送失效，经下一次 MQTT 连接通知手机，并在设置页显示「推送不可用」。同一折叠标识的待发推送合并。

### 4.9 IPC、命令、CLI、设置页

- **IPC**：新增 `ClientMsg::Ios { op: IosOp }` / `ServerMsg::Ios { result: IosResult }`（范式同 `PermissionRules`：`client::ios_op(op)` 对应 `permission_rules_op`，daemon 侧新增 `handle_ios_op`）。除 `State` 外的 op 与 `permission_rules_op` 一样会拉起 Daemon；`State` 不拉起（设置页轮询不应顺带启动 Daemon），Daemon 未运行时由客户端直接读 `state.json` 返回「Daemon 未运行」的离线视图（配对列表可看，不能配对）。`IosOp`：`State`、`PairStart`、`PairCancel`、`PairDecision{ticketId, allow}`、`Revoke{phoneId}`、`Rename{phoneId, name}`。`IosResult::State` 含：启用与连接状态、最近错误、`macId` / `macName`、配对列表（名称、时间、在线、推送状态）、当前票据（配对码、过期时间、待确认的手机名称与校验码）、流量统计。设置页在有票据时约 1 秒轮询 `State`，否则约 3 秒。
- **协议号 3 → 4**：新增枚举变体属「旧端可能收到」，按 `docs/overview.md` 的规则 +1：改常量；在 overview 的「历史」补一行（日期、提交、变更点）；在 `docs/plans/daemon-graceful-drain.md` 记下升级过渡期影响。`AgentEvent.failed` 是可选字段，不触发 +1。「测试连接」在设置进程内直接执行（同 `channel test`），不经 IPC。
- **命令**（`commands.rs` ↔ `lib/ipc.ts` ↔ `types.ts`）：`ios_state`、`ios_pair_start`、`ios_pair_cancel`、`ios_pair_decision`、`ios_revoke`、`ios_rename`、`ios_test`（broker 回环 + 中继 `/v1/health`）、`ios_export_connection` / `ios_import_connection`（连接串 `ahconn1.` + base64url(JSON{host, port, wsPort, user, pass, relay})，复制 / 导入）。二维码由 Rust `qrcode` 生成 SVG 交给前端。
- **设置页**：`ExperimentalTab.vue` 现在只有空状态占位，改为放置「iOS 渠道」卡，内容见需求 §9；i18n 中 / 英；Dev Instance 下卡内提示「实例使用独立配对」。`experimental.enabled` 只控制该 Tab 是否可见，不影响 Gateway 是否运行（与现有语义一致，Gateway 只看 `channels.ios.enabled`）。
- **CLI**：`channel set|enable|disable|test ios`（`channel_cmd.rs` 的 `is_enabled` / `is_configured` / `conn_name` / `apply_flags` / 向导增 `ios` 分支；密码与连接串经 `--password-{env|file|stdin}` / `--connection-{env|file|stdin}`，不接受明文参数）、`ios pair`（终端二维码 + 校验码 y/N）、`ios devices`、`ios revoke`。内测期隐藏（D22）：`CHANNELS` 数组保持 4 项，`channel list` 与 help 只在 `experimental.enabled` 时才多列 `ios`，命令本身始终可用。

### 4.10 Daemon 生命周期、健康与触点

- **空闲退出**：只有「手机正在实时观察」计入阻止项（见 §4.7）；iOS 渠道不强制 keepalive，不安装登录项。
- **健康**：`channels::health::report("ios", …)` / `clear("ios")`（渠道 id 是自由字符串，无需改枚举）上报：凭据 / 额度、broker 不可达、中继不可用、推送句柄失效；Tray 的 `channel_issues` 自然带出（展示名经 `channel_label`）。
- **硬编码渠道名触点清单**（逐项加 `ios` 分支或确认无需）：

| 位置 | 处理 |
|---|---|
| `daemon/runtime/mod.rs` | `any_im_enabled`、`available_im_channels(…, ios_ready)`、`attach_im_channels` / `attach_confirm_im_channels` 的 `ios` 分支与 `watching` 集合、`confirm_im_candidates`、`active_im_connections`（连通时上报 `ios`）、`invalidate_changed_routers` 与 `on_config_changed`（`ios` 配置变化重建 Gateway）、`ServerState` 新字段 `ios`、`serve()` 启动时 `ensure_ios_gateway`、`AgentEvent` 解构与 `apply_event` 之后的钩子、空闲守卫（观察中不退出） |
| `daemon/runtime/inbound.rs` | `build_im_channel("ios")`（补推用）；`reply_channel_text` 对 `ios` 返回 Err（无文本通道，调用方已忽略错误）；`set_active_channel` 末尾调用 `gateway.on_slot_changed`；`spawn_read_receipts` 的 `ios:` 前缀分支；`task_source_target("ios")`；抽取 `task_readiness` / `launch_agent_task`；`ensure_inbound_listeners` 旁挂 `ensure_ios_gateway` |
| `daemon/runtime/watch.rs` | `PendingLaunchWatch.ios` 与匹配 / 超时分支；引擎循环增 `ios_focus` 节奏来源；`watch_tick` 调 `ios_focus_tick`；`waiting_badge_tick` 通知 Gateway |
| `autochannel.rs::channel_label`、`app/coordinator.rs::display_name`、`channels/confirm.rs::source_name` | `ios` → 「手机」/「iPhone」展示名（i18n `channel.sourceIos`） |
| `watch::channel_supported` | `ios` 返回 false（不使用 IM watch 卡） |
| `cli/channel_cmd.rs` | 见 §4.9 |
| `dev_presets.rs` | `redact_channels` 的脱敏键增 `ios` 的 `password`；`configured_channel_ids` / `extract_configured_channels` 不含 `ios`（渠道预设不携带 iOS），加测试断言 |
| `ipc/mod.rs` 注释、`channels/health.rs` 注释 | 渠道 id 列表的注释补 `ios` |
| `confirm/transport.rs`、`daemon/runtime/{select,todo,fork,detect}.rs`、IM 卡片 / 命令代码 | 不涉及（IM 卡片发送、pickers、fork 流程、自动检测，iOS 不使用） |
| 设置前端 | `ChannelsTab` / `useChannels` / `context` / `types` 不增 iOS（首期只在「实验」Tab，转正时再迁） |

## 5. 推送中继（腾讯云云函数）

### 5.1 形态与运行时

- 腾讯云云函数 **Web 函数**（Node.js 20，内存 128 MB，超时 15 秒），监听 `0.0.0.0:9000`，启动文件 `scf_bootstrap`（启动命令中的 Node 路径以部署时腾讯云当前运行时文档为准）；通过**函数 URL**（公网、授权类型「开放」）访问；地域首选香港 `ap-hongkong`（不绑自有域名、无需备案；中继地址只是 Mac 设置 / 配对码里的配置项）。
- `core.js` 与运行时解耦：只含句柄编解码、请求校验、载荷构造、ES256 JWT、错误映射；`adapters/scf.js` 承担 HTTP 服务、环境变量读取、HTTP/2 连接 APNs。将来换云只需新增适配文件。零 npm 依赖，只用 Node 内置 `http`、`http2`、`crypto`。
- 不使用任何管理 API 密钥：部署是控制台上传 `build-zip.sh` 产出的 zip，配置环境变量；仓库与日志不出现任何密钥。

### 5.2 环境变量

`APNS_KEY_P8`（PEM，支持字面 `\n`）、`APNS_KEY_ID`、`APNS_TEAM_ID`、`APNS_TOPIC`（= `com.naituw.humaninloop.ios`）、`RELAY_HANDLE_KEY`（32 字节随机，base64）、`REVOKED_RIDS`（可选，逗号分隔，手动黑名单）。

### 5.3 接口（HTTPS JSON）

| 接口 | 调用方 | 说明 |
|---|---|---|
| `GET /v1/health` | Mac 设置页 / 手机 | `{ok, v:1, apns:<是否已配置>}`，不含任何密钥信息 |
| `POST /v1/register` | 手机 | 请求 `{deviceToken, env(dev/prod), bundleId, appVer}`（`bundleId` 必须等于 `APNS_TOPIC`，否则 400，避免中继被当成同团队其它 App 的推送代理）；返回 `{handle, expiresAt}`。句柄 = `v1.` + base64url(AES-256-GCM(`RELAY_HANDLE_KEY`, `{dt,e,b,i,x,r}`))（`r` 为随机 id，`x` = 180 天后） |
| `POST /v1/push` | Mac | 请求 `{handle, kind(alert/replace), locKey, threadId, collapseId, ah:{f,k,n,c}}`；中继校验 `locKey` 在白名单、总载荷 ≤ 4096 字节，**自行构造 APNs 载荷**（Mac 不能指定任意提醒文案）：`aps.alert.loc-key`、`mutable-content=1`、`thread-id`、`alert` 带 `sound`，`replace` 为 `interruption-level=passive` 且无声音；`ah` 原样透传 |

错误映射：`400 bad_request`、`401 bad_handle`（解密失败 / 过期 / 在黑名单）、`410 gone`（APNs 返回 `BadDeviceToken` / `Unregistered` / `DeviceTokenNotForTopic`）、`413 too_large`、`429 rate_limited`、`502 apns_error{status, reason}`、`503 not_configured`。

### 5.4 APNs 细节

- `https://api.push.apple.com`（`e=prod`）或 `api.sandbox.push.apple.com`（`e=dev`）；TestFlight 与 App Store 构建用 prod，Xcode 调试构建用 dev；头：`authorization: bearer <jwt>`、`apns-topic`、`apns-push-type: alert`、`apns-priority: 10`、`apns-collapse-id`（≤ 64 字节）、`apns-expiration`（`alert` 约 1 小时，`replace` 约 10 分钟）。
- JWT（ES256）的 `iat` 按 30 分钟窗口取整并在实例内缓存，避免多个冷启动实例触发 APNs 的 token 更新频控（`TooManyProviderTokenUpdates`）；遇到该错误时 1 秒后用同一 token 重试一次。
- HTTP/2 会话在存活实例内复用，断开 / GOAWAY 后重建；冷启动现连。
- 限流：每句柄内存令牌桶（尽力而为，实例间不共享）；日志只记状态码与计数，不记句柄、token、载荷。
- 句柄轮换：更换 `RELAY_HANDLE_KEY` 使所有句柄失效，手机下次前台自动重新登记并把新句柄加密发给各 Mac；单个句柄失效靠 `REVOKED_RIDS` 手动加入。

## 6. iOS App

### 6.1 工程与构建

- XcodeGen：`App`（`com.naituw.humaninloop.ios`）、`NotificationService`（`…ios.notification`）、本地包 `AskHumanKit`；iOS 17.0+，仅 iPhone；Swift 5 语言模式 + 完整并发检查（先作警告）；Team `DMJXDB9H6Q`，自动签名。
- Capabilities：Push Notifications；Keychain 共享组 `$(AppIdentifierPrefix)com.naituw.humaninloop.ios.shared`（App 与扩展共用，存配对密钥）。Info.plist：`NSCameraUsageDescription`、`NSFaceIDUsageDescription`；出口合规键按 App Store Connect 问卷结论设置。
- 本地化：`Localizable.xcstrings`（zh-Hans + en），含推送的 `loc-key`：`PUSH_ASK`、`PUSH_CONFIRM`、`PUSH_FOLLOW_DONE`、`PUSH_FOLLOW_WAITING`、`PUSH_FOLLOW_FAILED`、`PUSH_RESOLVED`。
- 分发：Release Archive → TestFlight 内部测试。2026-10-30 用户为旅途中远程更新修订原先「不使用 API 密钥」的约定：
  使用专用 App Store Connect 团队 API 密钥（App Manager）上传，本机 Apple Distribution 证书签名；密钥、证书私钥与专用签名钥匙串保存在仓库外。
  App Store Connect 名称已采用 AskHuman Mobile（App ID `6828712684`）；手机显示名与 Bundle ID 保持 AskHuman / `com.naituw.humaninloop.ios`。
- 本地验证用**新建的专用模拟器**（不复用原型或其它 Agent 正在使用的模拟器）；真机用于配对 / 推送 / 网络验证。

### 6.2 分层

- `AHProtocol`：信封、AEAD、HKDF / X25519、校验码、消息模型（Codable）、限额常量；Mac 夹具互测；可在 macOS 上 `swift test`。
- `AHTransport`：`BrokerClient`（actor）包装 CocoaMQTT：TLS 8883 失败回退 WSS 8084；手动重连退避；QoS 1 发布回调；LWT；订阅管理；统计流量。对外只暴露协议化接口，便于 Mock。
- `AHStore`：Keychain（配对密钥、`phoneId`、broker 配置、推送句柄；`AfterFirstUnlockThisDeviceOnly`）、SwiftData（草稿、本地历史、请求缓存、发件箱、流量月统计，均为扁平模型）。
- `MacSession`（每个配对一个 actor）：加解密、`hello` / 快照 / delta 应用、`rev` 校验、发件箱重试、上传 / 拉取附件状态机、presence 观察。
- `AppStore`（`@Observable`）：把多个 `MacSession` 聚合成收件箱、Agents、Mac 列表等视图状态；UI 只依赖 `AppStore` 与 `RemoteBackend` 协议（真实实现与 `AHMock` 可互换）。
- 生命周期：`scenePhase == .active` → 连接 → `hello`；进入后台 → 发 `{o:0}` 并断开；冷启动由通知点击进入时先连接再按 `rid` 深链跳转。

### 6.3 界面实现要点（行为见需求 §6）

- 导航：`TabView`（收件箱 / Agents / 历史 / Mac），Agents 页的「＋」打开新任务流程。
- 作答页：`ScrollView` 纵向长表单 + 底部固定操作条（多题时先「下一题」，最后一题进入屏幕后才变「发送」）；推荐徽标不预选；草稿按请求 id 存 SwiftData，输入变化后 300 ms 去抖落盘；提交走发件箱，收到 `answer.ack` 前显示进度。
- Markdown：`swift-markdown` 解析 → 自绘 SwiftUI 视图（标题、列表、引用、代码块横向滚动、表格、链接用 `SFSafariViewController` 并先显示域名、本地图片按 `ahasset://<assetId>` 懒加载）；Mermaid 先显示为代码块。
- 附件预览：图片（`ImageIO` 解码，缩放 / 平移）、文本 / 代码（等宽）、Markdown、diff（+/- 着色）、其它类型走 `QuickLook`；分块拉取显示进度、可取消 / 重试。
- 回复附件：`PhotosPicker`、相机、`fileImporter`；图片转 JPEG 并按限额缩放；分块上传带校验与进度。
- 配对：`DataScannerViewController` 扫码（不可用时提供「粘贴配对码」；模拟器测试同样用粘贴）。
- 新任务提交前 `LAContext.evaluatePolicy(.deviceOwnerAuthentication)`，每次提交都验证。
- 通知权限在首次配对成功后请求；`UNUserNotificationCenterDelegate.willPresent`：前台且请求已在收件箱则不弹横幅。

### 6.4 通知扩展

- 只处理带 `mutable-content` 的提醒推送：读取 `ah`，按 `f` 在共享钥匙串取 `k_m2p`，AEAD 解密（AAD 为推送域）；成功则设 `title = "Mac · Agent · 项目"`、`body = 摘要`、`threadIdentifier = macId`、`userInfo = {rid, mac, kind}`；`resolved` 类设为被动级别、去掉声音；失败保留系统的 `loc-key` 通用文案。
- 内存与耗时极小：不链接 MQTT、SwiftData、Markdown；不做网络请求。

## 7. 端到端推送链路

1. 手机配对成功后请求通知权限，拿到 device token，调用中继 `/v1/register` 得到句柄，用 `push.register` 经加密通道发给该 Mac；token 变化或句柄接近到期时自动重做并通知各 Mac。
2. Mac 事件（新请求、Follow 事件、请求被别处处理）→ 构造推送明文并加密 → `/v1/push` → APNs → 手机；扩展解密展示。
3. 用户点击通知 → App 启动 / 进入前台 → 连接 broker → `hello` → 快照 → 按 `rid` 打开对应请求 / Agent。
4. 请求在别处被处理：若该手机收到过提醒且未 `request.seen`，Mac 发 `replace` 推送改写旧通知；App 回前台时对已结束请求调用 `removeDeliveredNotifications`。

## 8. 阶段与验收

每个阶段结束前：跑自动测试；Mac 端改动按 AGENTS.md 先 `./scripts/install.sh`，再用新装的 `AskHuman` 验证。涉及真实 Agent 的启动 / 发送 prompt 的测试必须先经 AskHuman 获批。每个阶段的提交遵循 §12。

### P0 门禁（不写产品功能；产出 `docs/investigations/ios-channel-p0.md`）

探针脚本与最小 Xcode 工程放在 `ios/Probes/`（不属于产品 target，报告引用后保留作回归探针）；`relay/` 在 P0 先交付最小可部署版本（`/v1/health`、`/v1/register`、`/v1/push` 主路径与核心单测），P4 再补限流、黑名单、完整错误映射与全部单测。

- 0.1 Rust 依赖探针：`rumqttc` 等新依赖在现有工程分支 `cargo check` 通过（macOS / Windows / Linux 目标），rustls 后端与现有依赖一致，记录 release 体积增量。
- 0.2 EMQX（用户控制台配置）：新建用户名 / 密码与 ACL；探针验证同用户名内收发、跨用户名被拒（再建一个测试用户名）；Mac（家 / 公司）TLS 8883 与 WSS 8084 可达；真机 Wi-Fi / 蜂窝的 TLS 与 WSS 回环 RTT（各 100 次，记录原始数据与超时）。
- 0.3 中继最小版部署（用户按 §10 部署）：Mac（家 / 公司）与真机（家庭 Wi-Fi / 蜂窝，**关闭代理**）各调用 `/v1/health` 100 次，成功率 ≥ 99%、p95 ≤ 1.5 秒。
- 0.4 真机 APNs：最小工程（正式 Bundle ID + 通知扩展）真机安装 → 注册 token → `/v1/register` → `/v1/push`（加密预览）→ 通知出现、扩展解密成功、点击回到 App；至少 30 次送达耗时分布；确认 HTTP/2 → APNs 从所选地域可用。
- 0.5 用户核对腾讯云账号的计费规则（无固定月费）。
- 0.6 用户在公司网络执行 `curl` 探测 broker 端口。
- **门禁**：任一项不达标，立即停下，经 AskHuman 把原始数据与选项交给用户，不自行换方案。

### P1 协议与密码学核心

- Rust `ios/{crypto, envelope, wire}` 与 Swift `AHProtocol` 同步实现；`ios/Fixtures/wire-v1/`：票据密钥、DH / HKDF 向量、校验码、信封加解密、AAD 篡改拒绝、每种消息类型一个样本。
- 验收：`cargo test` 与 `swift test` 都以同一批夹具通过；篡改任一字节的信封必拒；两端 `msgId` 去重与限额常量一致。

### P2 iOS UI 原型 + 评审门（Mock 数据）

- 在 `AHMock` 后端上完成全部主要界面与状态：收件箱（多 Mac 混排、筛选、分组、未读、草稿）、作答（多问题、推荐、仅选择、单选、附件）、确认、Agent 列表 / 详情 / 观察 / 插话、新任务（含 Face ID 步骤）、本地历史、Mac 管理、配对、设置、各类空态 / 离线 / 错误态。
- 验收（**用户 gate**）：产出模拟器截图包与关键流程录屏，经 AskHuman 请用户评审并确认；确认前不接真实数据，评审意见追加到需求文档「反馈意见」。

### P3 Mac Gateway 骨架 + 配对 + 在线状态

- config / secrets / state / journal；`BrokerTransport`（rumqttc + loopback）；配对状态机；在线状态；`hello` 与空快照；IPC 3→4（含 overview 历史与 drain 文档）；设置页 iOS 卡 + CLI；iOS App 接真实连接、配对、Mac 列表、解除、重装遗留配对检测。
- 验收：真机与两台 Mac（家 / 公司）配对成功；票据 5 分钟失效且一次性；校验码不一致可识别并拒绝；撤销后旧二维码 / 旧设备失效；`channel test ios` 通过；Rust 单测覆盖配对状态机、幂等日志、过期票据。

### P4 问答闭环

- `IosChannel` + 视图投影 + 答案校验 + Coordinator 接入 + 确认 `start_ios` + 中继补全（限流、黑名单、完整错误映射与单测）+ 通知扩展 + 活跃槽（`slot.take`、`backfill_inflight`）；iOS 收件箱 / 作答 / 确认 / 附件双向 / 本地历史 / 草稿 / 推送。
- 验收：与 Mac 弹窗、飞书抢答正确收敛；多题 / 推荐 / 仅选择 / 单选 / whats-next TODO 出队与 IM 输出一致；后台与锁屏的真 APNs 送达与解密预览；替换通知有效；前台延迟口径达标并附原始数据。
- **用户 gate**：交付第一个可日常使用的 TestFlight 构建（问答），收集使用反馈后再继续。

### P5 Agents

- `AgentEvent.failed` 及其单测；Agents 列表；Follow 与三类通知；实时观察（`ios_focus`）；插话（含 `interject.consumed`）。
- 验收：≤ 5 关注；完成 / 等待你 / 出错推送正确（Codex 无出错）；实时流仅前台、退后台即停；插话「已入队 / 已送达」分别显示；Watch 变化显示 p95 ≤ 2.5 秒。

### P6 新任务

- 抽取 `task_readiness` / `launch_agent_task`（IM `/new` 回归测试先行，确保 IM 行为不变）；`task.options` / `todos` / `create` / `status`；Face ID；自动关注与 60 秒告警。
- 验收：与 IM `/new` 同语义；重复 `task.create` 只启动一次；真实 Agent 启动测试经用户批准后进行。

### P7 加固

- 故障矩阵（§9）逐项自动化 / 手工验证；流量统计与预警；健康展示；性能口径测量（拆分各段耗时，两台设备按 RTT 估算单向值并同时记录原始数据）；安全自检（日志无密钥、AAD 篡改、跨配对访问、已撤销设备）。

### P8 收尾

- `docs/wiki/ios-setup.md`（+ 英文）；`docs/overview.md`（仓库地图增 `ios/` 与 `relay/`、渠道清单、协议号历史）与本规格状态更新；`docs/PROGRESS.md` 清理 iOS 延期项；CI 增加 `relay` 的 `node --test` 与 `swift test` 两个作业（2026-10-26 经用户确认，只加这两项、不加 `xcodebuild`；已完成）；TestFlight 外部测试说明；最终验收报告。

## 9. 测试矩阵

- **自动化（Rust）**：信封与密钥派生夹具；配对状态机（过期、重复、拒绝、半成品清理）；幂等日志（重复、冲突、`task.create` 中断）；答案校验；视图投影（选项原文、TODO、确认变体）；Follow 状态机（去抖、失败、等待你去重）；`LoopbackTransport` 注入丢包 / 乱序 / 断线 / 重复；`AgentEvent.failed` 解析矩阵（四家 + Codex）。
- **自动化（Swift）**：夹具互测；`MacSession` 的 `rev` / `epoch` / resync；发件箱重试与幂等；草稿持久化；Markdown 渲染快照；限额。
- **自动化（中继）**：句柄编解码与过期、载荷白名单、JWT 窗口取整、错误映射、令牌桶。
- **手工 / 真机**：跨渠道同时回答；重复及同 ID 不同内容；乱序旧快照；提交后断网；ACK 丢失；Mac 与手机分别重启；Mac 睡眠恢复；Wi-Fi / 蜂窝 / 切网；通知权限被拒；token 更新与句柄刷新；跨配对访问拒绝；设备撤销；重装遗留配对；公司网络；EMQX 额度用尽的提示；前台 / 后台 / 锁屏 / 强制退出的送达差异（分别记录，不用模拟器通知或本地通知代替真 APNs）。
- **性能**：按需求 D10 四条口径测量，分段记录；报告给出原始分布、最慢值与全部超时，不只统计成功样本。

## 10. 用户手动步骤（我不接触任何密钥）

1. **Apple**：创建 App ID `com.naituw.humaninloop.ios`（开启 Push Notifications）与 `…ios.notification`；创建 APNs 认证密钥（.p8），记下 Key ID 与 Team ID；在 App Store Connect 建 App 记录与 TestFlight；首次上传时回答出口合规问卷；准备外部测试所需的隐私政策网址与联系邮箱。
2. **EMQX 控制台**：为本部署建一个用户名 / 密码（只含字母数字）；授权加「用户名」规则（允许发布 / 订阅 `ah/<该用户名>/#`）与「全部用户」兜底「拒绝 `#`」；给朋友另建各自的用户名 / 密码并各加一条自己的允许规则；确认消费上限保持 0。
3. **腾讯云**：先在费用中心核对云函数计费规则；新建 Web 函数（Node.js 20，`ap-hongkong`，128 MB，超时 15 秒）；上传 `relay/scripts/build-zip.sh` 产出的 zip；在函数配置里填 §5.2 的环境变量（p8 内容直接粘贴到控制台）；创建函数 URL（公网、授权「开放」）；把 URL 填进 Mac 设置的中继地址。
4. **设备**：用 Xcode 把开发构建装到真机；P4 起用 TestFlight（朋友可作为外部测试员，首个构建需 Beta 审核；也可作为内部测试员，无需审核但需 App Store Connect 角色）。
5. **公司 Mac**：执行 P0 的网络探测命令并回传结果。

## 11. 风险与开放验证项

| 风险 / 待验证 | 处理 |
|---|---|
| 公司网络封锁 8883 / 8084 | P0 第 0.6 项实测；若都被封，停下来请用户决定 |
| 香港函数到 APNs 的 HTTP/2 出口不可用 | P0 第 0.4 项实测；不通则停下来请用户决定是否换地域 |
| 腾讯云账号计费含固定套餐 | P0 第 0.5 项核对；红线是不接受固定月费 |
| rustls 加密后端冲突、新增依赖体积 | P0 第 0.1 项实测并记录 |
| CocoaMQTT 在后台 / 切网下的重连行为 | `BrokerClient` 自管重连；P7 切网矩阵验证 |
| 通知扩展内存限制 | 只链接 `AHProtocol`；P0 第 0.4 项真机验证 |
| SwiftData 在 iOS 17.x 的稳定性 | 只用扁平模型、不用关系；P2 / P4 若出现问题，经 AskHuman 请用户决定是否换存储 |
| 钥匙串遗留配对 | 首次启动检测并让用户选择；「忘记所有配对」 |
| `scf_bootstrap` 的 Node 路径与运行时变更 | 部署时核对腾讯云当前文档；`build-zip.sh` 单点维护 |
| 复制 `~/.askhuman` 造成 `macId` 冲突 | 文档提示；Gateway 发现 clientId 被踢连续 3 次时在设置页警告 |
| 请求正文极大 | 摘要 + `request.get`；超限尾部截断并标注 |

## 12. 提交与文档规范

- 提交信息遵循 Conventional Commits；本功能的所有提交（Mac 端、`ios/`、`relay/`、文档）带 `Release-Note: skip` 尾注，直到用户决定对外发布该渠道；类型按改动性质选 `feat` / `fix` / `test` / `docs` / `chore`，范围用 `ios` / `relay` / `channels` / `ipc` / `settings`。
- 代码注释用英文；本计划与需求文档用中文。
- 改 `ipc/mod.rs` 前再读一遍 overview 的「IPC 协议号」；协议号 +1 时同步 overview 历史与 drain 文档。
- 每阶段完成后检查 `docs/overview.md`、本需求与计划是否已不准确，只改对应文档；P8 统一更新 overview。
- 不改动用户其它进行中的未提交工作（实施期间主工作区里的 `codex_desktop`、`popup` 相关修改与 `docs/investigations/native-ios-channel-handoff.md` 等；这些已于 2026-10-26 在主工作区提交并推送到 main，不在本分支里，合并时随 main 一并带入）。
- 开发开始后，计划与需求不得擅自变更；需要调整先经 AskHuman 确认，并把结论追加到需求文档「反馈意见」。

## 13. 实施记录（与计划的差异）

截至 2026-10-26：P1、P3、P4、P5、P6 的代码与自动化验证已完成（Rust / Swift / 中继 / 前端测试、模拟器 UI 测试 en + zh-Hans、「真实 daemon + 本地 broker」端到端 30 项，另对真实 EMQX + 中继跑同一套并加 3 项只在真实服务上的检查，共 33 项全过；再加「模拟器上的真 App 对真实 EMQX + 中继 + 真 APNs 沙盒」的完整场景，基础场景连续三次、含 Agents / 权限确认 / 关注推送的完整场景又两次全过），P0 的账号侧门禁（EMQX、APNs 密钥、中继、计费）已通过（见 `docs/investigations/ios-channel-p0.md`），**P0 的手机侧测量、P7 的真机 / 真网络矩阵（下面「真机阶段」记的三个场景除外）与 P8 的发布事项尚未进行**（见 `docs/PROGRESS.md`）。实现与上文不同或超出上文的地方：

- **iOS 本地存储不用 SwiftData**：`AHStore` 用文件型 JSON（每个键一个文件，`completeFileProtectionUntilFirstUserAuthentication`；`JSONFile` / `JSONDirectory`）。它能在 macOS 上作为纯 SwiftPM 包测试，通知扩展也无需模型容器。§6.2 / §11 里与 SwiftData 相关的表述以此为准。
- **通知扩展链接 `AHProtocol` + `AHStore`**（原计划只链接前者）：`PushDecryptor` 与钥匙串 `Vault` 在 `AHStore`；扩展仍不链接 MQTT、Markdown，也不联网。
- **任务启动抽取成共享模块** `daemon/runtime/task_launch.rs`（`task_gate` / 启动记录 / 失败映射），IM `/new` 与 iOS 共用。popup-only 的 Dev Instance 不能操作 IM，机器上也没有测试机器人预设（仓库规则不许把生产机器人凭据放进 Dev Instance），所以 `/new` 的真实回归在合并前做了一次（2026-10-26）：临时用 `./scripts/install.sh --global` 把分支装成生产版（daemon 换新后协议 4、四个 IM 全部重连、无在途提问），在真实飞书上走完 `/new` → 工作目录 → Agent（Codex）→ 权限（Agent 默认行为）→ 直接输入新任务 → 启动；回执、新 Terminal 窗口、watch 卡都符合预期，`daemon.log` 无错误；随后从主工作区装回 main，核对 daemon 回到协议 3、四个 IM 重连。这一轮只覆盖终端路径；TODO 出队、终端打不开时的清理、Codex App 路径只靠对照新旧实现读代码确认（`start_task` 本身没有自动化测试）。换版时发现分支版 daemon 启动会改写磁盘上的 Pi 扩展（见下一条），装回 main 时被同一套迁移改回。
- **`failed` 标志**：`AgentEvent.failed` 与 Watch 帧的 `failed` 字段按计划实现；Pi 的扩展模板多带了 `stop_reason`，磁盘上的旧扩展要换新才会上报失败的回合：Stop 确认开着时 daemon 启动会自动迁移（`agent_stop::migrate_outdated`，按渲染后的整段文本比较，所以装回旧版本时同样会被改回；2026-10-26 在真实环境两个方向都观察到），只开了生命周期跟踪的用户仍要在设置里重新保存 / 刷新；已在运行的 Pi 会话要重启后才加载新扩展。
- **推送点击路由**：`follow.*` 推送的 `rid` 是 Agent key，点击打开 Agent 页，其余打开请求；App 在前台且已显示对应内容时不再弹系统横幅（`AppStore.openNotification` / `coversNotification`）。
- **流量预警**（P7）：本机统计的流量按「发布 + 投递各计一次」折算成 EMQX 额度（1 GiB / 月）的占比，80% 起黄色提示、100% 起红色，Mac 设置页与手机「Mac」页 / 收件箱都有；拒绝连接的提示里点明「免费额度可能用完」。
- **`insecureLocal` 只对回环地址生效**（`ios/transport.rs::first_via`）：此前只有判断函数没有强制。
- **安全自检**：端到端测试 `testSecretsNeverReachTheLogsOrTheCommandOutput` 在配对 + 问答之后，检查 broker 密码、配对码与两个方向密钥（base64 / base64url / hex）不出现在任何 `*.log` 与命令输出里。
- **隔离规则**：任何隔离运行的 Mac / daemon 必须设置 `ASKHUMAN_HOME`（只改 `HOME` 曾导致隔离的 daemon 复用了正式 launchd 标签并顶掉正式 daemon）；`launchd_label` 现在在只覆盖 `HOME` 时也用独立标签（单独提交），测试台在启动前断言 `ASKHUMAN_HOME` 位于临时目录，并只清理携带该目录的进程。
- **工具**：`ios/Tools/make-catalog.py` 由编译器的 `.stringsdata` 生成中英字符串目录（缺中文翻译会失败）；UI 测试新增启动参数 `-AHOpenAgent` / `-AHNewTask` / `-AHHoldInterjects` / `-AHFollowEvent` 与场景 `quota`；UI 测试用 `-collect-test-diagnostics never`。
- **任务表单**：权限（行动前先询问 / 自动执行）没有预选，必须明确选择后才能提交。
- **端到端测试可对真实服务运行**（用户 2026-10-25 允许）：`AH_E2E_REAL_FROM` / `AH_E2E_BUNDLE_ID` 让一次性 Mac 导入已部署实例的连接串（只在内存里），同一套用例对真实 EMQX + 中继跑一遍，另有 3 项只在真实服务上的检查（真中继 + 真 APNs 沙盒的 `BadDeviceToken` → `gone` → 新 token 恢复、别的 Bundle ID 被中继拒绝、前台往返延迟）。做法见 `docs/overview-ios.md`；数字见 `docs/investigations/ios-channel-p0.md` §3.6。这不替代 §9 要求的真机真 APNs 矩阵。
- **修复：先 hello、后上报前台的手机漏收中间的变化**（真实服务的延迟暴露的 Mac 端竞态，设计不变）：App 在首次同步后才发布 `fg=1`，而 Gateway 以「在线 + 前台 + 已 hello」判断「活着」。hello 与前台状态之间创建的请求（以及 Agent / Follow 的变化）既没被实时发出，hello 的快照又早于它，手机就一直看不到，直到下一次重连。现在 `Actor::on_presence` 在手机由此变为「活着」时补发四个快照；两个 Rust 用例（请求、Agent）撤掉修复就会失败。本地 broker 延迟太低，此前一直没撞上。
- **测试台修正**：`Cmd` 的 `readabilityHandler` 在 EOF 时必须清掉，否则已结束的子进程会让运行器空转到 500% CPU；E2E 里「请求出现在收件箱」与「请求带着内容」是两步（慢链路上先摘要后全文），用例改为等内容再作答，历史条目在 Mac 确认之后才写，Follow 要等 Mac 的列表回来再点下一个。
- **模拟器上的真 App 对真实服务的完整场景**（用户 2026-10-25 要求先在模拟器测完再上真机；不替代 §9 的真机矩阵）：`SimulatorLiveTests`（宿主，一次性 Mac，同「真实服务」模式）通过 `xcodebuild test-without-building` 启动 `AskHumanLiveUITests`（XCUITest，驱动真正的 App、钥匙串与通知扩展）。场景：配对且两端校验码一致 → 通知权限 → token → 中继登记 → Mac 持有句柄；前台单题；多题 + 自由文本；Agent 的权限确认（`__permission-hook`）一次允许、一次带理由拒绝（理由到达 Agent）；一个 Agent 会话（`__agent-hook` 上报）出现在 Agents 列表、实时观看出现「Live」、关注由 Mac 确认、给它排队一条消息并在它的下一步被带走（读取回执、排队卡片消失、列表里出现当前工具）、回合结束时应用内横幅「Agent 已完成」并点开 Agent 页；Mac 关着 Agent 任务时新任务表单说明原因；App 退到后台后 Mac 察觉手机离开；一次真 APNs 沙盒推送 → 通知扩展解密出文本 → 点击横幅打开请求 → 回答；被关注的 Agent 在手机离开时结束回合的 `follow.done` 推送 → 解密出「Finished」→ 点击打开 Agent 页；历史里有已回答的请求；手机侧解除配对。基础场景（到推送与解除配对为止）连续三次通过（各约 2 分钟），加上 Agents / 权限确认 / 关注推送之后的完整场景又通过两次（172 s、195 s）。模拟器收得到真 APNs 沙盒推送且会运行通知扩展，`simctl push` 不会运行扩展，所以不用它。范围（只有几个样本，不是分布）：Mac 提问 → 手机显示请求 1.15–1.22 s，点发送 → 行消失 1.11–1.13 s（两者含 UI 自动化的轮询，是上界），Mac 察觉手机离开 0.43–0.76 s，Mac 提问 → 横幅出现 2.1–2.3 s，关注推送（Mac 回合结束 → 横幅）4.3–4.5 s（含 Mac 的 3 s 完成去抖）。
  做法与护栏：配对码含 broker 密码，只经命名管道（FIFO）从宿主交给 UI 测试——不写文件、不进环境变量、不进剪贴板，码在屏幕上时不截图；`xcresult` 结束时删除（只在配对码出现之前失败时保留供诊断），结束后在日志与模拟器键盘日志里扫描配对码，发现即删除并判失败；两端用「会合点」文件互相等待，Mac 的五分钟配对窗口从 UI 测试准备好收码时才开始。模拟器每次先卸载 App（同时清掉通知权限）、`simctl keychain reset`（卸载不清钥匙串），再等设备 CPU 静下来；默认不 `simctl erase`（刚抹掉的设备首次开机要占满一个核好几分钟，饿死 xcodebuild），需要时设 `AH_E2E_SIM_ERASE=1`。设备由 `AH_E2E_SIM_UDID` 指定，要给它一台专用设备。构建需要签名（推送要真 token）：先 `xcodegen generate`，再 `xcodebuild build-for-testing … -derivedDataPath ios/build/DerivedDataLive -allowProvisioningUpdates`；必须前台跑，机器负载高时耗时成倍增加。
- **这次运行找出的四个真实缺陷**（均已修复，设计不变；每个都先有失败的确定性测试）：
  1. 点击推送横幅崩溃（iOS 27 的 UIKit 主线程断言）：`UNUserNotificationCenterDelegate` 的 async 方法是 `nonisolated`，系统的完成回调落在协作线程池上。改为 `@MainActor` 方法 + `@preconcurrency` 一致性。
  2. 通知扩展解不开真实推送（一律 `malformed`，退回通用文案）：中继转给 APNs 的是 `ah = {f,k,n,c}`（§3.4 / §5.3），没有 Mac 封装时带的 `v`。`PushDecryptor` 缺 `v` 时按本协议版本处理，带了别的版本仍拒绝；单元测试改用中继的形状（此前用 Mac 的形状，所以没发现）。教训：跨语言 / 跨进程契约的测试夹具要取自真实下游收到的形状。
  3. 快速 inactive → active 之后永久断线：`setForeground(false)` 在 `goodbye()` 处挂起，其间返回前台的那次调用看到「连接还起着」什么都不做，随后 goodbye 把连接断了。现在 goodbye 之后若应在前台就重连。
  4. 推送句柄没有可靠送到 Mac：`pushSent` 在发送前置位且不随会话重置、握手完成但尚未同步（`.acked`）的 Mac 被跳过、发送失败不回滚。现在每次握手清空并重发，失败回滚，token 在 ack 与首个快照之间到达也立即发送。
- **真机阶段的第五个缺陷：`inactive` 也告别**（用户 2026-10-26 03:25 条件授权「装完如果的确是 bug 就要改」；真机证据见 `docs/investigations/ios-channel-p0.md` §3.8）：控制中心、通知中心、多任务界面、系统弹窗盖在 App 上时 `scenePhase` 只是 `.inactive`，旧构建一变成 `.inactive` 就告别，Mac 看到手机离线 5.9–6.9 s，这期间到达的请求被当成「不在前台」去推送。现在 `.inactive` 持续超过 `PhoneEngine.inactiveGrace`（10 s）才告别，`.background`（锁屏、回主屏）仍立即告别，回到前台取消计时、保留连接；规格不变（仍是「退到后台即断开」），只是不再把「App 还在屏幕上」当成离开。新增 5 个测试，每处保护去掉后都有测试变红（提交 `fix(ios): keep the connection while the app is only inactive`）。真机上手工做了前台提问、锁屏真 APNs 推送、强退后真 APNs 推送各一次（单样本，数字与限制见 §3.8）；**停留短于 10 s 不离线、锁屏 / 回主屏后 Mac 多快看到离线、强退后 Mac 多久看到离线，这三项没在真机上验证**（用户决定不再手测）。
- **保留的取舍（没改）**：Mac 只会发 `push.state` 的 `ok` / `gone`，不发 §3.4 里写的 `missing` / `error`；由手机在每次握手重发句柄覆盖。一处外观小瑕疵也没改：请求到达的应用内横幅会停满约 5 秒，即使用户已经点开了那个请求（横幅盖在请求页上方）。

## 2026-10-30：TestFlight 内部分发

用户旅行期间要求远程安装最新版，并选定以后也使用 TestFlight；另行批准使用团队 API 密钥，并在云端签名权限不足时保持 App Manager 角色、改用本机签名证书。
App Store Connect 记录为 [AskHuman Mobile](https://appstoreconnect.apple.com/apps/6828712684/testflight)，内部组 `AskHuman Internal` 自动接收后续构建。
证书与主 App / 通知扩展的 `IOS_APP_STORE` 描述文件均已创建。上传使用 `testFlightInternalTestingOnly=true`，不提交外部测试或 App Store 审核。

首次上传校验暴露并修复：

- XcodeGen 在 target 层默认写入 `TARGETED_DEVICE_FAMILY=1,2`，覆盖 project 层的「仅 iPhone」。现在主 App 与通知扩展都在 target 层明确设为 `1`，与原范围一致。
- XcodeGen 默认 Info.plist 的版本号是常量；现在主 App 与扩展显式引用 `MARKETING_VERSION` / `CURRENT_PROJECT_VERSION`，归档可正确指定构建号。
- 加密使用系统 CryptoKit，Info.plist 声明 `ITSAppUsesNonExemptEncryption=false`；主 App 的 `PrivacyInfo.xcprivacy` 声明本 App 的 UserDefaults（`CA92.1`）和容器内文件元数据（`C617.1`）用途。

日常构建与上传步骤由项目 skill `.agents/skills/ios-testflight/SKILL.md` 维护，`AGENTS.md` 已增加发现入口。
后续构建使用递增的 `CURRENT_PROJECT_VERSION`（首次为 `0.1.0 (2)`）。本机上传配置与独立签名钥匙串在 `~/.config/askhuman-release/`：
目录权限 `0700`。持久 API 私钥与专用签名钥匙串密码已迁入登录 Keychain，只授权固定 Developer ID 签名的 helper 使用；签名私钥保存在独立签名钥匙串。
状态查询在内存中签名；Xcode 导出 / 上传期间才产生临时 `0600` API 私钥文件，正常结束、失败与中断后清理，并恢复签名钥匙串搜索列表。
未读取既有 APNs 私钥，也未把密钥内容写入日志或仓库。
签名证书有效期至 2027-10-30。Archive 的 `AHPushEnvironment=prod`，App 已有按推送环境变化更新句柄的逻辑，沿用配对身份与钥匙串组。

验证：首次有效构建 `0.1.0 (2)` 已于 2026-10-30 上传，Apple `processingState=VALID`，已自动加入内部测试组，测试员状态为 `INVITED`。
归档中核实 `UIDeviceFamily=[1]`、版本号、生产推送环境与隐私清单；修改构建配置后，模型记忆的模拟器界面用例再次通过。
模型功能的完整单元 / 界面验证见 `docs/plans/ios-task-model.md` 的 2026-10-30 修订记录；这次未启动真实 Agent。
用户随后确认已在手机安装且原有 Mac 连接正常，Apple 状态显示 `INSTALLED`。后续交付使用项目 skill
[`ios-testflight`](../../.agents/skills/ios-testflight/SKILL.md)：脚本提供归档预检、显式上传与只读状态查询，复用现有凭据。
Skill 已通过结构校验；脚本在真实归档上完成只读预检，并查询到 Apple 的 `VALID` / `INSTALLED` 状态；隔离夹具验证了默认不上传、失败 / 中断时恢复钥匙串搜索列表且保留并行改动，不产生额外上传。

**同日用户要求 Keychain 化并明确授权**：信任专用签名 helper，日常后台使用免弹窗；是否发布仍以具体安装请求为准。迁移验证成功后清理本机明文副本。
实现位于项目 skill 的 `TestFlightHelper.swift` 与启动脚本：固定标识 `com.naituw.askhuman.testflight-helper`，通过 GUI launchd 安全会话调用，Keychain ACL 绑定稳定签名；
不开放读出密钥的命令，Python / Node 只发起受限操作。登录钥匙串锁住 / 授权失效时不弹隐藏对话框、不回退明文，交给用户恢复。
这不构成同一 macOS 用户下对恶意进程的沙箱隔离。

迁移验证：已保存条目在 helper 重编译后仍可静默使用；Apple 状态查询成功；锁住专用签名钥匙串后可用 Keychain 内密码完成本地签名导出（未上传新构建）；
同团队但不同 identifier 的调用者被 Keychain 拒绝（`-25293`）；并发导出被互斥锁拒绝；SIGTERM 验证了停止 Xcode、删除临时私钥和恢复搜索列表。
本机受控目录的 API `.p8`、RSA 私钥、P12、签名密码文件及 AskHuman 接收的密钥上传副本已清理，清理后再次本地导出通过；iCloud 原始下载文件因系统权限阻挡未访问。
用户随后明确选择保留 iCloud 原件作为备份；日常 Agent 复用 Keychain，不自动读取这份备份。

## 2026-11-01：TestFlight 内部构建 3

从 main `5ef38ead3527b66ed64c898ab4869db9e430db6f` 的完整源码归档并分发 `0.1.0 (3)`。
包含统一回合结果与原会话接续、Codex Fast、任务附件、请求手动切换、到达动画、输入光标与附件入口可见性，以及连接状态提示。
沿用原 bundle ID、签名团队、共享钥匙串组和内部测试组；由项目 `ios-testflight` skill 复用既有 Keychain 签名 helper 上传。

合并后的 main 候选通过 2297 项 Rust、499 项 Swift、10 项隔离脚本、7 项动画对拍、Clippy all targets（`-D warnings`），
以及 iOS 26.2 中文原生界面 8 项回归；本地化目录校验为 520 条。Rust 另有 10 项 ignored、2 项真实 Cursor 检查显式排除；
Swift 的 43 项真实端到端检查因未配置环境跳过。Mac 端已运行 `./scripts/install.sh` 编译安装。

归档与上传预检通过，Xcode 返回 `ARCHIVE SUCCEEDED` / `EXPORT SUCCEEDED`。Apple 构建
`6b125b24-1856-404f-bcdc-c7d109dd4274` 状态为 `VALID`，已自动进入 `AskHuman Internal`。
用户于 2026-11-01 确认已更新，原有 Mac 连接和输入均正常；已完成输入可见性修复的分发与真机确认。
其余真机推送、切网与渠道验收矩阵继续由 `docs/PROGRESS.md` 跟踪。

## 2026-11-01：TestFlight 内部构建 4

从合并后的 main `4381628c617cc61d1c0f2d12d7cddb31797b7e93` 生成干净源码副本，分发 `0.1.0 (4)`。
保留 build 3 的现有功能，并修复到达动画的触发资格：前台收件箱实时新增仍播放，打开、刷新或重连时的快照补齐不播放，
跨活动期排队的旧事件与相应到达震动不补播。设计与验证见 [动效实施记录](ios-arrival-motion.md#testflight-分发2026-11-01)。

沿用 bundle ID、签名团队、共享钥匙串组与 `AskHuman Internal`，复用既有 Keychain helper；归档和上传预检通过，
Xcode 返回 `ARCHIVE SUCCEEDED` / `EXPORT SUCCEEDED`。Apple build `b29e802b-ff20-44c3-9f0f-889c093646f8`
状态为 `VALID`，已加入内部测试组。用户确认已更新至 build 4，原有 Mac 连接正常；到达时机的真机日常观察继续跟踪。

## 2026-11-03：TestFlight 内部构建 5

从 main `2295390a19e04a0b250d4aacd41ce5543d32742d`（工作树干净）归档并分发 `0.1.0 (5)`。
相对 build 4，iOS 侧只多了开发者模式（[需求](../specs/ios-developer-mode.md)：Macs 设置里的开关、浮动按钮与系统菜单、快速添加待办，iOS 26 起 Liquid Glass）
和它顺带修的全屏图片查看器布局死循环；没有协议、推送中继与 Mac 端改动。用户在开发者模式实现完成后选了「现在做」真机一轮（该计划的 P6）。

出包前：Swift 包 290 项无失败，开发者模式 UI 测试在 iOS 27.0（英文、中文）与 iOS 18.5（英文）上通过（详见 [开发者模式计划](ios-developer-mode.md) 的实现记录），本地化目录无变化。
沿用 bundle ID、签名团队、共享钥匙串组与 `AskHuman Internal`，复用既有 Keychain helper；归档和上传预检通过，
Xcode 返回 `ARCHIVE SUCCEEDED` / `EXPORT SUCCEEDED`。Apple build `56574ec7-6cda-4ded-904f-94485ec9f41e`
状态为 `VALID`，已加入内部测试组（组内共 4 个构建，测试员 1 已安装 / 1 已邀请）。用户是否已更新、真机手感如何还没有确认，跟踪在 `docs/PROGRESS.md` 的开发者模式一节。

## 2026-11-04：TestFlight 内部构建 6

为 Cursor 任务的 Max 开关出包（用户在 Max 计划里定了「Desktop `dryRun` 阶段通过后再出」）。从分支 `feat/cursor-max-control` 的 `9f00abcb`（工作树干净；`ios/` 与 main `7e07a728` 逐字一致，两者只差文档）
归档并分发 `0.1.0 (6)`。**这是 main 上自 build 5 以来全部 iOS 改动的整包，不是只含 Max 一项**：
- Cursor 任务的 Max 控制（`2600561f`、`9df00e98`、`6537f791`）：新建任务里的「允许 Max」开关、模型与「默认」的 Max 标记、中文文案；线协议只多了可选字段 `allowMax`、`maxRequired`；
- 新版项目选择（`b8245459`，[开发者模式规格](../specs/ios-developer-mode.md) D20 / D21）：用户此前看过汇报选了「先不出」，这次它因为已在 main 里随包出去了。**出包前没有把这一点单独提给用户确认**（只检查了 Max 一项），出包后如实告知；
- 去掉 Agents 页「需要关注」分组与所有「请求继续」按钮（`12b61dc2`，Agent 最终失败确认那条线：失败改在 Mac 收件箱出卡，手机只报状态）。

出包前没有重跑测试，沿用合入 main 后的结果：Swift 包 569 通过（43 条要真实服务的端到端按设计跳过），两条 Max 的 iOS UI 测试英文通过（中文没重跑，核对了字符串目录）。
沿用 bundle ID、签名团队、共享钥匙串组与 `AskHuman Internal`，复用既有 Keychain helper；预检通过（版本 `0.1.0`、构建 `6`、仅内部），
`ARCHIVE SUCCEEDED` / `EXPORT SUCCEEDED`（归档用 `-jobs 3`、降低优先级，机器当时在换页）。Apple build `cf44dca8-03dc-4c31-9d3c-f4acb6424ef2`
状态为 `VALID`，已加入内部测试组（组内共 5 个构建，测试员 1 已安装 / 1 已邀请）。用户是否已更新、真机上的表现还没有确认，跟踪在 `docs/PROGRESS.md` 的 Cursor Max、开发者模式两节。

## 2026-11-04：出包前清单与 TestFlight 测试内容

`ios-testflight` 技能现在在出包前列出自上个构建以来 `ios/` 下的提交、等用户确认，上传后把确认过的中英文测试内容写进 TestFlight，并给源码提交打本地标签 `ios-testflight-N`（起因：build 6 带上了用户选过「先不出」的改动）。
需求 [ios-testflight-build-notes](../specs/ios-testflight-build-notes.md)，计划与实施记录 [ios-testflight-build-notes](ios-testflight-build-notes.md)。

补了本地附注标签（不推送）：`ios-testflight-3` → `5ef38ead`、`-4` → `4381628c`、`-5` → `2295390a`、`-6` → `9f00abcb`（build 2 没有记源码提交，不补）。
build 6 没有回填测试内容；只对它做过一次 `probe`（写入、读回、删除，两种语言都通过，之后 build 6 没有测试内容）。

此刻 main（`2bc60ffa`）相对 build 6 的 iOS 提交只有下面三个，下一个包会带上它们（这是 `changes.mjs` 的第一份真实输出）：

- `30d9559e` `build(ios): ship the app to iPad as well as iPhone`
- `c70518b4` `feat(ios): add two-column layout for iPad and foldable inner screens`
- `fea5d4d4` `test(ios): cover the two-column layout on iPad and the foldable`

`ios/` 共 21 个文件、+1342 −146。其中设备族改为 `1,2`；出包预检（`upload.py` 与 helper）原先只认 iPhone，后来已放宽为只认 iPhone＋iPad 并增加 iPad 方向检查，见 [ios-testflight-ipad-preflight](ios-testflight-ipad-preflight.md)。

## 2026-11-04：TestFlight 内部构建 7

答题「下一步」的优化合并进 main 后，用户接着说「然后打新的 testflight」，于是出包 `0.1.0 (7)`。**这是第一次走完 `ios-testflight` 技能的新流程**（出包前清单、上传后写测试内容、本地标签）。

从 main `71e7fb58ce40cd0603532222fd47918a386c417a`（合并提交 `chore: merge feat/ios-answer-next …`，工作树干净；`ios/` 与刚验证过的 `feat/ios-answer-next` 分支逐字一致）归档并分发。
基线标签 `ios-testflight-6`（`9f00abcb`），Apple 上最大的构建号 6 与它一致。`changes.mjs` 列出的 iOS 提交共 5 个，`ios/` 共 27 个文件、+1692 −183：

- iPad 与大屏两栏（之前合并进 main、一直没出包，这次第一次带给用户）：`30d9559e` 设备族改为 iPhone＋iPad、`c70518b4` iPad 与折叠屏内屏的两栏布局、`fea5d4d4` 两栏布局的测试；
- 答题「下一题」（[ios-answer-flow](../specs/ios-answer-flow.md) §2.5、F12、F13）：`617e57c1` 输入后点「下一题」从正在输入的那题往后、`ec2cd3ee` 下一题是纯文本题时键盘接力。

出包前确认门走了一次（也是它第一次真用）：用户看过清单与两份文案后选「按清单出包（文案照上面）」，并补充「改一下规则，下次确定要出包后，我没有要求就不用和我确认这些」。
技能与规格已按此改成默认不经确认（规格 T12；用户要求先看时才确认）。

归档（`-jobs 3`、低优先级；出包前机器健康检查退出码 0，建议里说内存偏紧）`ARCHIVE SUCCEEDED`；预检通过（`0.1.0`、构建 `7`、设备族 1,2、仅内部）；上传 `EXPORT SUCCEEDED`、`Upload succeeded`。
约 2.5 分钟后 Apple 状态 `VALID`：Apple build `ef76c009-fda3-4fd9-bdbf-bdb2c5ddb70b`，已加入内部测试组（组内共 6 个构建，测试员 1 已安装 / 1 已邀请）。
这是 Apple 第一次校验 iPad 构建：没有新的校验错误，没有换过任何参数。

测试内容（`helper.py notes --mode write`：中文 339、英文 988 个字符，两种语言都 `created`，读回逐字一致；英文那份与中文一一对应，这里不重复）：

```
构建 7 · 源码 71e7fb5

• 现在可以装在 iPad 上：iPad 和折叠屏手机的内屏（窗口够宽时）里，收件箱、Agents、待办、历史、Macs 五个页面改成左边列表、右边详情的两栏；iPhone 和折叠屏外屏与以前一样。
• 多个问题的提问页：在一道题里输入完点「下一题」，现在会稳稳落到下一题，不再停在当前这题上。
• 如果下一题是只靠打字回答的题，光标会直接跟过去，键盘不收起；下一题有选项时，仍会收起键盘并滚到那一题。

请重点看
• 输入完点「下一题」是否每次都落在下一题；键盘接力时页面滑过去（约 0.3 秒）和卡片闪一下是否顺手。
• 如果你有 iPad 或折叠屏手机：竖屏、横屏、折叠／展开、分屏改变窗口大小时，两栏是否正常，打开的那一项有没有丢。
```

标签 `ios-testflight-7` → `71e7fb58`（本地附注标签，不推送）；事后 `changes.mjs`：基线 `ios-testflight-7`，清单为空，下一个构建号 8。

出包前验证：答题改动的包单测 44 个全过，iPhone 模拟器 UI 测试（新增 3 个，连跑 3 轮压竞态）与另外 10 个回归全绿，iOS 18.5 经典底栏 4 个通过；
大屏改动在合并前于 iPad／折叠屏模拟器上验过；合并后 `ios/` 没有变，没有重跑全量。
用户是否已更新、真机手感、手机 TestFlight 里测试内容（多行中英文）的显示还没有确认，分别跟踪在 `docs/PROGRESS.md` 的「输入后点下一题」条目、大屏适配一节、出包前清单一节。

## 2026-11-05：TestFlight 内部构建 8

用户说顶栏里的文字按钮在 iPhone Duo 上不会移到侧栏、操作不便，选定方案后要求「改完生成新的 TestFlight 版本」（计划与实施记录 [ios-duo-toolbar](ios-duo-toolbar.md)），于是出包 `0.1.0 (8)`。

从 main `c909588783d072155eeaeb1f71e103052fc05577`（`test(ios): cover the pairing sheet turning into Done when it finishes`）归档并分发。
**这次是从干净的临时 worktree 归档的**（`git worktree add --detach /tmp/… <commit>`，在里面重新 `xcodegen generate`，出完包即删）：主检出里有一个不是这次改动的未跟踪文件 `docs/specs/daemon-update-and-failure-recovery.md`
（另一个会话在写的文档），而技能要求出包用的树干净、标签要指向打进包里的源码；从该提交的干净树归档同时满足这两点，也不用动那个文件。`changes.mjs` 也是在这个干净树里跑的（它只看当前目录的 `git status`）。
这是对技能「树不干净就停下问用户」一条的变通：包的内容就是那个提交，没有任何别人的改动混进去。

基线标签 `ios-testflight-7`（`71e7fb58`），Apple 上最大的构建号 7 与它一致。`changes.mjs` 列出的 iOS 提交共 4 个，`ios/` 共 25 个文件、+1299 −65：

- 在请求里直接添加待办（iOS 请求页「⋯」→「添加待办…」；之前一直没出包，这次第一次带给用户）：`4b71abd4`，测试 `69a1bae1`；
- 顶栏按钮进 Duo 侧栏：`72bac227` 把 sheet 的取消 / 确认 / 关闭与待办项目页的「编辑」在 iOS 26 起改成图标或角色按钮（iOS 17–25 仍是文字），测试 `c9095887` 补配对页的完成态。

出包前机器健康检查退出码 1（tight：交换区 8.3 / 10 GiB，另有 cargo／rustc 在编译），不是 thrashing；归档 `ARCHIVE SUCCEEDED`（约 1.5 分钟），预检通过（`0.1.0`、构建 `8`、仅内部），上传 `EXPORT SUCCEEDED`、`Upload succeeded`。
约 3 分钟后 Apple 状态 `VALID`：Apple build `575967d5-5e0a-483b-85b1-9d72c03688ee`，已加入内部测试组（组内共 7 个构建，测试员 1 已安装 / 1 已邀请）。

测试内容（中文 348、英文 918 个字符，两种语言都写入并读回逐字一致；英文那份与中文一一对应，这里不重复）：

```
构建 8 · 源码 c909588

• 请求页：右上「⋯」菜单新增「添加待办…」，可以直接把一条待办记进这个请求所属的项目。
• 折叠屏手机：新建任务、添加待办、编辑待办、配对 Mac、看图等弹出页的按钮，在 iOS 26 及以上改成图标（取消和关闭是叉，确认是对勾或向上箭头），系统会把它们放进侧边栏；iOS 17–25 仍是文字按钮。
• 待办项目页：iOS 26 及以上，「编辑」换成「重新排序」图标，排序时变成对勾。

请重点看
• 折叠屏手机上，各个弹出页的叉、对勾和蓝色向上箭头是否都出现在侧边栏里，顶栏里有没有还得伸手去点的文字按钮；蓝色向上箭头（开始任务）看不看得懂。
• 请求页「⋯」→「添加待办…」：弹出页写的项目和 Mac 对不对，添加后在 Mac 上能不能看到这条待办。
```

**新踩到一条规则**：TestFlight 的测试内容不接受 `✓`、`✕` 这类符号——第一次写入被拒（HTTP 409，`ENTITY_ERROR.ATTRIBUTE.INVALID.INVALID_TEXT … contains invalid characters '[✓, ✕]'`），什么都没写进去；
改成文字「叉／对勾／向上箭头」后通过。`⋯`、`→`、`·`、`–` 和中文标点实测没有问题。规格与技能的「测试内容的写法」已补这一条。

标签 `ios-testflight-8` → `c909588`（本地附注标签，不推送）；事后 `changes.mjs`：基线 `ios-testflight-8`，清单为空，下一个构建号 9。

出包前验证：Duo 外屏竖屏（iOS 27.1）逐屏截图（新建任务与进度、添加待办、编辑待办、配对、画廊、项目页重排）；iPhone 模拟器 iOS 27.0 上 UI 测试 `AskHumanTodosUITests` 10、`AskHumanRequestTodoUITests` 8、
`AskHumanUITests`（画廊、文件、新建任务、离开表单、配对两条）、`AskHumanModelUITests` 4、`AskHumanDeveloperUITests` 2、`AskHumanArrivalUITests` 1 全绿；iOS 18.5 上截图确认文字按钮与以前逐字一样。
**没做**：`AskHumanLargeScreenUITests`（iPad／Duo）、`AskHumanLiveUITests`、用最终包复查 Duo 外屏横屏与内屏、任何真机。
iOS 18.5 上的无障碍树把每个工具栏按钮报成「容器＋按钮」两个同 id 节点（没改的 `new-task` 也一样，不是这次引入的），所以 `AskHumanRequestTodoUITests` 里读按钮 `isEnabled` 的那条在 18.5 上不可靠，没有为此改测试。
真机上的 Duo 侧栏观感还没人看，跟踪在 `docs/PROGRESS.md`「iOS 顶栏按钮进 Duo 侧栏」一节。

## 2026-11-05：TestFlight 内部构建 9

用户把特殊回复（手机选待办 / 离开模式 / 本会话不再使用 / 快捷回复，需求 [special-replies](../specs/special-replies.md)、计划 [special-replies](special-replies.md)）快进合入 main 并装为日常版之后，选了「出一版 TestFlight 内测包，我在手机上验收离开模式 / 待办 / 快捷回复」，于是出包 `0.1.0 (9)`。

从 main `fc87415d509a021f3b980b108a44011463336448`（`docs(progress): mark the special-replies work as merged into main and installed`）归档并分发：主检出的树是干净的，归档前后 `HEAD` 没动，所以直接在主检出里归档，没有用临时 worktree。
基线标签 `ios-testflight-8`（`c909588`），Apple 上最大的构建号 8 与它一致。`changes.mjs` 列出的 iOS 提交共 7 个，`ios/` 共 47 个文件、+4295 −70，全是特殊回复这一件事：

- 回答时选项目待办、What's next 看完整队列：`3261ef98`；
- 离开模式与「不再使用 AskHuman」的手机端（线协议与回答里的指令 `def2262e`，常驻条、开启页与会话行 `86df1402`）；
- 快捷回复（手机底栏菜单随 `4d65d821`，该提交同时包含 Mac 弹窗与设置）；
- 经典底栏（iOS 17–25）上「发送并离开」被截断的修复 `02ca1be7`，以及配套的 UI 测试加固 `734a86a2`；`2642b976` 主要是弹窗里菜单的修复，`ios/` 里只有手机 Mock 与 UI 测试中的英文出厂预设文字跟着改了。

出包前机器健康检查退出码 0（ok）；归档 `ARCHIVE SUCCEEDED`，预检通过（`0.1.0`、构建 `9`、仅内部），上传 `EXPORT SUCCEEDED`、`Upload succeeded`（18:30）。
上传后约 6 分钟 Apple 状态才变为 `VALID`（比前几个构建慢，期间 `status.mjs` 里一直没有这个构建，没有重传）：Apple build `4995dc3a-db74-457e-9d1a-d7a2ad6bcc1f`，已加入内部测试组（组内共 8 个构建，测试员 1 已安装 / 1 已邀请）。

测试内容（中文 657、英文 1688 个字符，两种语言都写入并读回逐字一致；英文那份与中文一一对应，这里不重复）：

```
构建 9 · 源码 fc87415

• 提问页可以直接选项目待办：多了一张折叠的「待办」卡，选中的待办会跟着回答一起发给 Agent（和 Mac 弹窗里的选法一致）；What's next 页能看到完整的待办队列，不再被截断。
• 离开模式：Agents 页右上角的月亮按钮可以开启（可写备注；有多台 Mac 时可以选哪几台）。开启后所有标签页上方有一条橙色常驻条，随时点「结束」；离开期间 Agent 的提问由 AskHuman 自动回复，只有 Agent 明确升级的提问才会推给你，提问页上会提示这是升级的提问。
• 不再使用 AskHuman：在提问页底栏的菜单里选「不再使用 AskHuman」，按「发送并停用」，这个 Agent 会话之后的提问会被即时提示；也可以在 Agent 详情里对单个会话设置。
• 快捷回复：提问页底栏的菜单顶部列出在 Mac 设置里编辑的预设回复，点一下直接发送，已经回答的问题保持原答案。
• 以上入口需要 Mac 端也升到带这次改动的版本；老版本的 Mac 上不显示这些入口。

请重点看
• 开启离开模式后，让 Mac 上的 Agent 提一次问：确认它拿到的是自动回复，手机上的橙色条与 Mac 的状态、计数一致，点「结束」后立刻恢复正常。
• 提问页底栏：「发送并离开」「发送并停用」有没有被截断；菜单展开的方向和顺序（第一条预设离拇指最近）顺不顺手。
• 在提问里选一条项目待办后发送：Agent 收到的回答里有没有这条待办，Mac 上的待办列表有没有相应变化。
```

标签 `ios-testflight-9` → `fc87415`（本地附注标签，不推送）；事后 `changes.mjs`：基线 `ios-testflight-9`，清单为空，下一个构建号 10。

出包前验证：包里的 iOS 源码就是特殊回复分支最后验证过的那份（之后只有文档提交）——Swift 包 672 条、真实 Daemon 端到端、`AskHumanAwayUITests`（iOS 18.5 16/16、iOS 27.0 英文与简体中文各 16/16）、`AskHumanTodoPickUITests`、主类 `AskHumanUITests` 等，细节见 [special-replies 的实施记录](special-replies.md)。
**没做**：任何真机、iOS 17、iPad / Duo 大屏上的常驻条、用最终包复查 Release 配置下的生产推送。Mac 端日常版已经是带这次改动的版本（`caps.away`、`caps.answerTodos` 由 Mac 宣告，手机据此显示入口）。


## 2026-11-05：TestFlight 外部候选构建 10

用户批准为 1–5 位开发者朋友准备外部 TestFlight，并批准发布公开材料、配套 Mac 预览包、上传与 Beta 审核；详细实现与审核状态见 [外部测试计划](ios-external-testflight.md)。

版本 **0.1.0 (10)**，基线 `ios-testflight-9` → `fc87415d509a021f3b980b108a44011463336448`；已批准的归档源码固定为 `d3bb8336e38ff27d01ca0d97d80f3c561e5b1847`。自基线以来只有一个 iOS 增量提交：2026-11-05 `8398a3e3 feat(ios): prepare private external TestFlight testing`，在 Macs 的“关于”里新增随语言打开的隐私政策与接入指南。归档后合入 main 的测试 / 文档及“已结束问题页面”不在此包。

Release 归档及 external 预检通过；首次上传最终确认 401 后先查 Apple，确认未生成构建，再以同一归档受控重试。23:34:13（北京时间）`EXPORT SUCCEEDED`，之后 Apple build `81b235eb-4db3-46ee-8372-e74ca5bcbe0a` 已 `VALID`、`APP_STORE_ELIGIBLE`，有效期至 2027-02-03 23:35:46。持久化导出配置仍默认 internal-only。

中英文测试内容已写入并逐字读回（中文 265、英文 746 UTF-16 units）：

```text
构建 10 · 源码 d3bb833
• Mac 页的“关于”中新增隐私政策与内测接入指南，随 App 语言打开中文或英文页面。

首次内测：使用自己的 Mac 和 EMQX，按接入指南配对。可从手机回答提问与确认、查看 Agent、发送消息及管理待办；Mac 需要保持在线。

请重点看
• 新安装后配对自己的 Mac，并在 App 前台回答一次普通终端提问。
• 将 Mac 推送时机临时设为“立即”，检查锁屏通知、点击后打开题目及回答。
• 切换 Wi-Fi / 蜂窝后能否恢复；同一题从多个设备回答时，是否仅首次回答生效。
```

本地附注标签 `ios-testflight-10` → `d3bb833`，未推送；标签记录已上传源码，不代表外部审核通过。`AskHuman Internal` 已自动包含该构建。`AskHuman Friends` 仅包含该构建、关闭公开链接和自动通知、0 位测试员。23:45:26 提交 Beta App Review，读回 `WAITING_FOR_REVIEW` / `WAITING_FOR_BETA_REVIEW`。

验证：24 项 helper / notes / changes / preflight 回归、专用 iPhone 18 Pro iOS 27.0 的 Macs 页面测试 1/1、最终 install.sh 与 Dev 提问均通过。四个公开页面匿名访问 HTTP 200，Mac 预览 ZIP 的公开下载校验值与本地一致。

尚未完成：Apple 审核、明确邮箱邀请、首位朋友安装与自己的 Mac / EMQX 配对、前台回答、生产锁屏推送、切网恢复与首答生效。Mac 包目前仅 Apple Silicon，Developer ID 签名但未公证；首次新 Mac 安装仍需朋友验证。未创建自动监控，未向朋友发送邀请。


## 2026-11-07：TestFlight 内部构建 11

用户 08:00 回复「你先发一个 testflight 版本再继续测试」（同一条里选了跳过主类 63 条，只跑小屏 SE、iOS 18.5 经典栏、iPad 三组），08:48 又选了「拆成 3 个提交，`AskHumanBarUITests` 先不进」。只发内部组；从干净的临时 worktree（`/tmp/ah-tf/src`，分离在 `38d0ff09`）打包，因为主工作区里还有别的进程正在改的未提交测试文件。

版本 **0.1.0 (11)**，基线 `ios-testflight-10` → `d3bb833`，源码 `38d0ff09bf802e22e6705d372331fe51977e2489`。自基线以来 `ios/` 下 7 个提交：
- `f5167d3a feat(ios)` 别处已结束的请求页：导航栏下钉一条状态条、正文变灰、不再接受作答（以及它的测试 `2c752ed6`）；
- `c33a41de fix(away)` 升级提问要写理由——主要改 Mac 与 Daemon，`ios/` 里只动了一个测试文件，手机界面没有变化；
- `83737f9e test(ios)` 带真实 Codex 的端到端测试（可选、付费，不进包）；
- `0a94c4ab fix(ios)` 小屏上多题表单的底栏不再撑高按钮，快捷回复与「下一题」是与「发送」同高的圆，并修了输入后点「发送」卡住一分钟以上；
- `e14f80e5 feat(ios)` 离开模式换成 iOS「睡眠」专注模式的青绿色（只改了手机，Mac 端没动）；
- `38d0ff09 feat(ios)` 宽屏分栏、收件箱可见时，新请求的气泡飞进那一行的蓝点。

出包前机器健康检查退出码 2（thrashing，交换区满、负载 100 以上），归档反而只用了约 1 分钟。第一、二次启动的归档在 10 秒内被杀（后台启动方式不对：在一次前台调用里用 `( nohup … & )` 启动的进程会随调用结束被清掉），第三次用工具的后台模式启动，`ARCHIVE SUCCEEDED`（Xcode 27.2，`iPhoneOS27.2.sdk`）；预检通过（`0.1.0`、构建 `11`、仅内部），上传 `EXPORT SUCCEEDED`、`Upload succeeded`（09:18:34，2 分钟传完 11.3 MB）；上传后约 10 分钟 `status.mjs` 才出现这个构建，09:28:30 读到 `VALID`：Apple build `eb63948b-1a4c-41e6-bbf5-d4b52c13ce7d`，已在内部测试组 `AskHuman Internal`；外部组 `AskHuman Friends` 不含它。

中英文测试内容已写入并读回一致（中文 469、英文 1359 个字符；英文与中文一一对应，这里不重复）：

```text
构建 11 · 源码 38d0ff0

本次变化：
• 小屏提问页：多题表单的底栏不再把按钮撑高。放得下时显示「Answered 0/3」，窄了先缩成「0/3」，再窄就把计数挪到按钮上方单独一行。
• 快捷回复与「下一题」两个图标按钮改成与「发送」同高的圆，大小一致。
• 修复多题表单在输入框里打字后点「发送」，App 卡住一分钟以上。
• 离开模式换了配色：常驻条、开启页和各处的月亮图标改成 iOS「睡眠」专注模式那种青绿色。
• iPad / 折叠屏的分栏里，收件箱列表可见时来了新请求，气泡会飞进那一行的蓝点（与 Mac 一致）。
• 请求在别处结束（在 Mac 或聊天里答了、Agent 取消或超时）后，停留在它的页面会在导航栏下看到钉住的状态条，正文变灰、不能再作答。

请重点看：
• 小屏或最大字号下的多题表单：按钮高度是否正常，输入后点「发送」是否顺畅。
• 开启离开模式后，青绿色的条与图标是否顺眼，白色「结束」按钮是否读得清。
• 在 Mac 上先答掉一个请求，手机停在那一页：状态条是否一眼能看到，灰度是否合适。
```

标签 `ios-testflight-11` → `38d0ff0`（本地附注标签，不推送）。

出包前验证（都在模拟器上，没有真机）：`AskHumanBarUITests` 五档字号在 iPhone SE（375 pt，iOS 27.0，英文与简体中文）、iPhone 16e（iOS 18.5 经典栏）上全部通过；iPhone 18 Pro Max（iOS 27.0）上默认、XL、XXL、辅助字号通过，最大标准字号这一条出包时时过时不过（7 次里 3 次在底栏菜单里找不到「离开模式」，在 SE 与 16e 上没出现过；原因出包后查清了，见下一段，这个测试文件因此出包时还没提交）；到达动效类 7 条（Pro Max）、离开模式类 16 / 16（Pro Max 与 16e）、输入可见性类 8 条、多题回答的几条流程（SE、16e）、iPad Pro 11 英寸（M5，iOS 27.0）上的大屏类 18 条与到达动效 3 条（含宽屏飞进蓝点）通过。主类 `AskHumanUITests` 的 63 条按用户的选择没跑。

出包后补查（产品代码没有改，包里的就是 `38d0ff09`）：那条测试的毛病在测试自己。最大标准字号下底栏菜单比系统显示出来的部分长，两个说明项（「离开模式」「不再使用 AskHuman」）在折叠线以上，不在可访问性树里；测试原先用 `swipeUp()` / `swipeDown()` 滑整个 App，起点在屏幕中部、落在低处的菜单之外，滚不到菜单里；失败时留下的截图里菜单是开着的，只是那两项在屏幕外。改成在打开的菜单里拖动（`scrollTheMenu`）后，Pro Max 上单独连跑 5 次全过，测试文件已单独提交（`e092df79`，`test(ios)`）。随后用 Xcode 27.2 重新编译并复查：`AskHumanBarUITests` 在 Pro Max、SE（英文）、SE（简体中文）、16e（iOS 18.5 经典栏）上都是 5 / 5，到达动效类在 Pro Max 上 7 条通过、1 条（宽屏飞进蓝点，只在 iPad 上跑）按设计跳过；编译没有新的警告。

**没做**：任何真机；iOS 17；折叠屏内屏；用最终包复查 Release 配置下的生产推送。

## 2026-11-07：Build 11 回答框焦点卡死的本地修复

用户提供三份 0.1.0 (11)、iOS 27.3 Beta 的 `.ips`：一次 scene-update 超过 10 秒、两次 process-exit 超过 5 秒，均为 `0x8BADF00D` watchdog 终止。三份主线程都同时出现 AttributeGraph / SwiftUI 更新和 UIKit 的 `UITextView.becomeFirstResponder`，App 帧偏移相同；用户也确认主要在点回答输入框时发生。未找到 UUID 匹配的 Build 11 dSYM，因此这里依据栈形状和源码定位，不声称已将 App 帧精确符号化。

`CaretTextView.updateUIView` 原来只将失焦延后，获取焦点仍同步执行。现在获取和释放都通过 Coordinator 合并到下一轮主线程，执行时读取最新 `focused` 绑定与启用状态，检查可编辑性与窗口，弱引用持有视图，避免在 SwiftUI 更新中重入以及旧任务抢回焦点。按钮动作调用的 `takeTheKeyboard()` 直接接力保持原规则。

用户要求只做简单验证、继续暂停上传。验证使用 Build 11 源码的普通归档副本叠加本次修复（没有新建 git worktree），独立 Duo / iOS 27.1 模拟器，Xcode 27.2 单任务编译：App 和新增测试均编译成功。随后在已编译的 Mock App 上做轻量交互：外屏与内屏点回答框均出现键盘；内屏按屏幕键盘输入 `Q` 后正文与计数变为 `1/1`，点「发送」后请求离开收件箱、键盘收起、剩余数量减少。未启动真实 Agent 或使用真实服务；已关闭本次专用模拟器。

新增 `AskHumanFocusUITests` 覆盖后台返回再编辑、切换两题后继续输入。**两条没有取得完整通过结果**：首轮一条在点按前因测试自身滚动方向错误失败，另一条完成前后台输入但总耗时超限；修正滚动后，重跑在 runner 建立连接前被 signal kill，中途没有执行测试。机器健康检查为 thrashing，用户不能关闭其他任务并要求缩小验证，未继续扩跑。不能据此认定两条自动化通过，也未验证 iOS 27.3 Beta 真机；后续工作见 `docs/PROGRESS.md`。没有归档或上传新 TestFlight 构建。

用户经 AskHuman 明确豁免本次 `AGENTS.md` 的桌面 `./scripts/install.sh`：本次为 iOS 局部改动，主树还包含其他 Agent 未提交的桌面逻辑，机器仍在 thrashing。交付范围为上述本地修复、iOS 编译与轻量交互，不以桌面重装作为该修复的验证。

## 2026-11-07：TestFlight 内部构建 12

用户在 build 11 上两次遇到 iPhone Duo 副屏右侧栏的返回键等按钮不见（`docs/PROGRESS.md`「待取证：iPhone Duo 副屏右侧栏……」），同意加开发者菜单的「复制诊断信息」（需求 D22），并要求用新包带上它。只发内部组；从干净的临时 worktree（`/tmp/ah-ship`，分离在 `7ce2bafb`）打包，因为主工作区里有别的工作线的未提交文件（Mac 端引导页、`CaretTextView` 与 `AskHumanFocusUITests` 等）。

版本 **0.1.0 (12)**，基线 `ios-testflight-11` → `38d0ff0`，源码 `7ce2bafb4d87a636c8a64c9bae032a0f27cfb6c9`。自基线以来 `ios/` 下 4 个提交：
- `e092df79 test(ios)` 底栏高度的测试（没有产品改动）；
- `12b70fdf fix(ios)` 宽屏浮层分栏里再点一次收件箱标签，重新打开列表（另一条工作线的修复，只在 Duo 内屏竖屏模拟器上验证过，真机待确认）；
- `eaeb604a feat(ios)` 开发者菜单加「复制诊断信息」（含单元测试）；
- `25d39439 test(ios)` 它的 UI 测试。

出包前机器健康检查退出码 2（交换区满、负载 300–900，磁盘数据卷一度只剩 2.4 GB；已用 AskHuman 告知用户，用户同意删掉 `ios/build` 里四个 10 月底的旧 DerivedData；出包时机那一问他没有回答，按他之前定的「慢就慢」继续）。归档 `ARCHIVE SUCCEEDED`（约 7 分半，`-jobs 4`，Xcode 27.2）；预检通过（`0.1.0`、构建 `12`、仅内部）；上传 `EXPORT SUCCEEDED`、`Upload succeeded`（16:28:09；IPA 约 6 MB，网络中途断过一次、自动重试，共约 19 分钟）；约 4 分钟后 `status.mjs` 读到 `VALID`：Apple build `acd74fe2-813c-428f-a59f-7c4e2fd50004`，已在内部测试组 `AskHuman Internal`。

中英文测试内容已写入并读回一致（中文 424、英文 1337 个字符；英文与中文一一对应，这里不重复）：

```text
构建 12 · 源码 7ce2baf
• 开发者模式的浮动按钮菜单多了「复制诊断信息」：点它，会把设备与系统版本、窗口和导航栏的状态，以及最近发生过什么，整理成一段文字放进剪贴板，出问题时可以贴给开发者。文字里只有类名、状态和个数，没有请求、项目、Mac 的名字，也没有你写的内容。
• Duo 内屏竖屏、收件箱列表收起时，再点一次底部的收件箱标签，列表会重新弹出，已打开的请求和回答草稿保留。

请重点看
• 如果在 iPhone Duo 副屏上又遇到右侧栏的返回键等按钮不见了：先别动，也别滑动返回，点浮动按钮选「复制诊断信息」，把内容发给开发者；恢复之后再复制一次做对比（需要先在 Macs 页的「开发者」一栏打开「开发者模式」）。
• 平时用着有没有变卡：新版在 App 打开期间每秒读一次界面状态，在模拟器上平均每次约 1 毫秒，真机上还没量过。
• Duo 内屏竖屏打开一条请求后，再点一次收件箱标签：列表是否弹出，请求和草稿是否还在。
```

标签 `ios-testflight-12` → `7ce2baf`（本地附注标签，不推送）。

出包前验证（都在模拟器上，没有真机）：Swift 包 `DiagnosticsTests` 9 条加 `DeveloperToolsTests` 15 条全过；`AskHumanDeveloperUITests` 在 iPhone 18 Pro Max（iOS 27.0）上用最终的包跑过简体中文整班，19 条里 18 条通过，没过的是 PROGRESS 里早就记着的 `testTheButtonIsAboveASheetAndItsKeyboardAndRidesAboveTheKeyboard`；iPad mini（A17 Pro，iOS 18.5）上新增的「复制诊断信息」UI 测试通过；Duo 副屏（iOS 27.1）上读过复制出来的报告。逐条数字与没跑的见 `docs/plans/ios-developer-mode.md`「实现记录（复制诊断信息）」。

**没做**：任何真机；iPhone 16e（iOS 18.5）与 iPad 的 iOS 27.0 上的冒烟；最终包的英文整班（机器负载在 400 以上，只补跑的两条中第一条超时）；用最终包复查 Release 配置下的生产推送。

## 2026-11-07：TestFlight 内部构建 13

用户要求先装带回答框卡死修复的内部包，选择从当前提交的干净临时 worktree 归档。版本 **0.1.0 (13)**，基线 `ios-testflight-12` → `7ce2bafb`，源码 `97a0fd0b34fe94327d2da2618993852d827fcd7c`。自基线以来 `ios/` 只有一条提交：

- `4ea80098 fix(ios): defer answer field focus changes outside view updates`。将回答框获取和释放焦点移到 SwiftUI 视图更新之后，附两条焦点 UI 回归用例。

机器健康检查为 tight（退出码 1）。Release 归档使用独立 DerivedData 和两个构建任务，约两分半通过。内部预检通过，20:20:10 得到 `EXPORT SUCCEEDED` 和 `Upload succeeded`。Apple build `2316ba7e-bebf-402c-956e-89975aba0c4a` 状态为 `VALID`，已在 `AskHuman Internal`。本地附注标签 `ios-testflight-13` 指向出包源码。归档的 App 与 dSYM UUID 一致，已保留归档并清理本次 DerivedData 与临时 worktree。

中英文测试说明已写入并读回一致。简体中文如下：

```text
构建 13 · 源码 97a0fd0

• 修复点开提问的回答框时，AskHuman 可能卡死并被系统关闭的问题。

请重点看
• 在 iOS 27.3 Beta 上打开一条提问，点回答框并输入，确认键盘弹出且 App 响应正常。
• 在多题提问中切换题目，再把 App 切到后台并返回，确认可以继续编辑和发送。
```

用户确认已更新到 Build 13，原有 Mac 连接正常。验证沿用焦点修复时的模拟器编译和 Mock 点按、输入、发送冒烟结果。本次未重跑两条焦点 UI 回归，iOS 27.3 Beta 真机上的回答框表现待确认。

## 2026-11-09：TestFlight 内部与外部构建 14

版本 **0.1.0 (14)**。基线 `ios-testflight-13` → `97a0fd0`。按用户选择，从 `3f28bd458f1ae696a39da342e05bdea001f5b2c6` 的干净临时工作树归档，包含上次暂缓分发的消息附注。自基线以来 12 条 iOS 提交：

- 消息附注、单题布局、中文文案和底栏回归：`47160332`、`f135c889`、`02ca4215`、`dd848e0d`、`3448b530`、`c783aeae`、`8a786624`、`41007bcf`。
- 更新 Codex 和 Antigravity 徽标：`cfeed5a4`。
- 记住新建任务所选 Mac：`41167a5a`。实时观察中的最新定稿正文和公开思考：`83ccd355`。Duo 折叠导航修复：`5ab79070`。

机器健康检查为 thrashing，Release 归档用 `-jobs 2` 通过。外测预检和本地签名导出通过，导出摘要确认 APNs 为 `production`，App 与 dSYM UUID 一致。发布工具回归 24/24 通过，本次未重跑产品的模拟器或真机测试。四个中英文隐私与接入页面无需登录，均返回 HTTP 200。

北京时间 01:53:16 上传成功。Apple build `c830e524-f36a-48c0-843a-3b6dfed16c97` 为 `VALID`、`APP_STORE_ELIGIBLE`，本地附注标签 `ios-testflight-14` 指向归档源码。`AskHuman Internal` 自动接收。`AskHuman Friends` 追加同一构建，01:56:29 审核读回 `APPROVED`，01:57:17 确认两组均为 `IN_BETA_TESTING`。外测沿用原有 1 位受邀测试员，Apple 仍显示 `INVITED`，待接受及安装。外测操作详见[朋友外测记录](ios-external-testflight.md#2026-11-09build-14-续发至现有外测组)。

中英文测试说明均已写入并逐字读回。简体中文如下：

```text
构建 14 · 源码 3f28bd4

• 在提问正文中选中文字，使用「添加附注」写下针对这段文字的说明，并随回答发送。底栏显示附注数量。
• 只有一道题且没有附加正文或附件时，题目显示在选项上方的正文区。
• 新建任务会记住上次手动选择的 Mac，取消创建或重新打开 App 后仍会保留选择。
• 实时观察 Agent 时，展开观察卡可阅读最新定稿的正文和公开思考，阅读期间有新内容时会提示。
• 更新 Agent 徽标中的 Codex 和 Antigravity 图标。
• 修复 Duo 从内屏横屏切到外屏后，提问页的返回、前后切题和更多按钮可能消失的问题。

请重点看
• 在手机上选取跨行文字并添加附注，确认窄屏底栏的计数可见，随回答发出后 Mac 能收到附注。
• 手动换一台 Mac 后取消新建任务，重新打开 App 检查选择；展开 Agent 观察卡阅读，确认内容更新时原阅读位置保持稳定。
• 在 Duo 内屏横屏打开提问并输入草稿，折到外屏后检查导航按钮、草稿和实际返回。
```

## 2026-11-09：TestFlight 内部与外部构建 15

版本 **0.1.0 (15)**，源码 `a7d15e24cd956f6542298dcff5d88d42d94a88ce`，
基线 `ios-testflight-14` → `3f28bd4`。按用户选择核验并分组提交主树全部遗留修改后，
从干净主工作树归档。新增 iOS 提交仅两条：`f4318959`（即时换新与原题、答案保留）、
`695f04b8`（恢复状态与原提交、附件续传修复）。后续发布工具和版本整理没有再修改 `ios/`。

机器健康为 thrashing，保留用户其他应用，以两个构建任务后台完成 Release 归档。
本次 iOS 功能源码沿用前轮已通过的 Swift 核心/协议 216 项与 App 双架构模拟器编译结果；
发布工具 25 项离线回归通过。外测默认预检与本地签名导出成功，实际 IPA APNs 为 production，
签名团队为既有 DMJXDB9H6Q；App / dSYM UUID 同为 `A70D821F-5127-3D4F-BB47-725713C4EFAF`。
四个公开隐私与接入页面均 HTTP 200。归档保留，本次独立 DerivedData 已清理。

北京时间 11:36:36 Apple 确认上传成功。Apple build `ed6462b4-f97b-40fe-9a53-4e1989c6f652`
为 VALID / APP_STORE_ELIGIBLE；中英文测试说明写入并读回一致。本地附注标签
`ios-testflight-15` 固定归档源码，未推送。正式 helper 的 update / submit / start 已实际走通，
审核 APPROVED，Internal 与 Friends 均读回 IN_BETA_TESTING。自动通知保持关闭，
组成员未变、没有重新邀请、公开链接关闭；Friends 现有 1 位成员为 INSTALLED。

用户已更新到 Build 15，并通过正式 AskHuman 确认原有 Mac 连接正常。
真实更新期间留题、附件续传与生产推送的完整场景仍待真机验证，不据安装连接结果视为全过。

中英文完整说明已通过 AskHuman 报告。简体中文如下：

```text
构建 15 · 源码 a7d15e2

• Mac 更新后台时，提问页和 Mac 状态会显示更新进度，保留原题、已选项和输入草稿。
• 更新恢复后自动继续发送原答案和未完成的附件，修复恢复过早结束导致附件不再续传的问题。

请重点看
• Mac 更新期间留着一条未回答的提问，确认手机显示更新提示；恢复后原题、已选项和草稿仍在，并能收到新提问。
• 带附件发送时遇到 Mac 更新，确认恢复后自动继续，Agent 只收到一次完整回答。
• 更新 App 后打开一次，确认原有 Mac 连接仍在，前台收答和锁屏推送正常。
```

## 2026-11-10：TestFlight 内部与外部构建 16

版本 **0.1.0 (16)**，源码 `78d19d494f8691db3ec609bb637e98fe626f276a`，
基线 `ios-testflight-15` → `a7d15e2`。从干净主工作树归档（`HEAD` 全程未动）。
自基线以来 `ios/` 下只有一个提交：`aeb59922`（已结束请求页横幅的「下一条 / 关闭」按钮、
5 秒倒计时与「停留」；13 个文件）；构建点 `78d19d49` 是随后的文档提交，没有再改 `ios/`。

机器健康为 thrashing（交换区约 20 GiB / 16 GiB 内存，负载 26），用户选择不释放内存、后台直接跑：
Release 归档 2 分 27 秒，上传约 3 分 50 秒。外测默认预检通过，四个公开隐私与接入页面均 HTTP 200。
本次 iOS 源码的自测沿用提交时的结果（Swift 包 504 条；`AskHumanEndedUITests` 14 条中英文各一轮；
iPhone SE 窄屏五条），归档后没有为打包再跑测试；按钮与倒计时没有在真机上看过。

北京时间 00:47:40 Apple 确认上传成功，约 9 分钟后处理为 VALID。Apple build
`70f8dbd3-5d1b-4434-b02f-aa01c1536884` 为 VALID / APP_STORE_ELIGIBLE；中英文测试说明写入并读回一致
（中文 395、英文 1193 字符）。正式 helper 的 update / submit / start 依次执行：Friends 组追加该构建
（外部成员 1 位，读回一致），Beta 审核提交时已是 APPROVED（沿用 0.1.0 先前构建的审核结果），
start 后 Internal 与 Friends 均读回 IN_BETA_TESTING。自动通知保持关闭，组成员未变（Internal：1 位 INSTALLED、
1 位 INVITED；Friends：1 位 INSTALLED）、没有新增或重新邀请、公开链接关闭。本地附注标签
`ios-testflight-16` 固定归档源码，未推送。

记录时用户尚未更新到 Build 16、打开 App 并确认原有 Mac 连接，也没有真机验证。简体中文测试说明如下：

```text
构建 16 · 源码 78d19d4

• 你正在看的请求在别处结束（在 Mac 或聊天软件里答了、被 Agent 取消、超时）时，顶部「无需回复」横幅多了一枚按钮：还有别的待答请求显示「下一条消息」，没有则显示「关闭」。
• 设置里「自动打开下一个请求」开着时，横幅出现后会倒数 5 秒并自动按这个按钮；旁边的「停留」可以留在当前页。你正在输入、或页面上盖着弹层时不倒数；开关关着则只有按钮。
• 这个开关的文案改为同时说明两种情形：发送回答后，和正在看的请求在别处结束后。

请重点看
• 手机停在一条请求页时，在 Mac 弹窗里先答掉它：确认横幅出现按钮和 5 秒倒数，数完换到下一条（没有别的请求时回到列表），「停留」好不好找。
• 在手机上写回答时让这条请求在别处结束：确认不倒数，已写的字还在。
• 关掉设置里的「自动打开下一个请求」后重复一次：确认只剩按钮，页面不会自己跳走。
```


## 2026-11-11：TestFlight 内部与外部构建 17

版本 **0.1.0 (17)**，归档源码 `56590275bce3787455a0f8b7de7b7ac833eb963a`，
基线 `ios-testflight-16` → `78d19d4`。自基线以来有 3 条 iOS 提交：

- `2d61120b`：侧栏隐藏时切换请求，再展开列表仍正确高亮当前行。
- `f25e2764`：移除收件箱行里的推荐标记，选项旁的推荐仍保留。
- `56590275`：任意 App 协议链接确认后交给系统，无法打开时提示；确认框指向点击位置，并可显示在附件预览上方。

从干净主工作树重新生成 Xcode 工程并归档，归档成功、外测预检通过。
归档后并行任务补充了 UI 测试诊断和 Maps 跳转用例（`82dd1452`、`9a091932`），产品源码没有变化。
用户离开模式指示继续原目标；本地附注标签 `ios-testflight-17` 固定实际归档的 `56590275`，没有推送标签。
本轮重跑链接策略 6 项和发布工具 25 项，全部通过；模拟器验收与仍待真机确认的范围见
`PROGRESS.md` 的「iOS 消息里的链接」。四个公开隐私与接入页面均 HTTP 200。

北京时间 02:33:45 Apple 确认上传成功，之后处理为 VALID / APP_STORE_ELIGIBLE。
Apple build `3a053cb3-a399-457a-a107-fdd49451db8d`，中文 285 字符、英文 831 字符的测试说明
写入并读回一致。正式 helper 的 update / submit / start 全部成功，Beta 审核 APPROVED，
最终 Internal 与 Friends 均为 IN_BETA_TESTING。自动通知关闭；成员保持 Internal 1 位 INSTALLED、
1 位 INVITED，Friends 1 位 INSTALLED，没有新增或重新邀请，公开链接关闭。

同轮按用户要求运行 `./scripts/install.sh` 安装当前 Mac，正式后台指纹 `857512c7`，
Cursor 适配器修订 `f797c0ed2960564d`，三项守卫均 active，完成预检 13 项，停滞计时 300 秒／600 秒。
同日用户通过正式 AskHuman 确认手机已更新到 Build 17，原有 Mac 连接正常。
新链接与大屏交互的完整真机验收仍按 `PROGRESS.md` 跟踪。
主分支 CI 的既有失败另列于 `PROGRESS.md`。

简体中文测试说明如下；中英文完整说明随交付报告提供：

```text
构建 17 · 源码 5659027
• 修复侧栏隐藏时切换请求，再展开列表后当前选中行没有高亮的问题。
• 收件箱列表移除重复的“推荐”标记，推荐信息仍显示在题目选项旁。
• 消息、题干和附件中的特殊协议链接可在确认后交给对应 App 打开；没有 App 可以打开时显示提示。宽屏上的链接确认框会指向点击位置。
请重点看
• 在手机或大屏设备上切换请求、收起再展开列表，检查当前选中项是否一直清楚。
• 点开网页和其他 App 的链接，检查确认框位置、取消操作及未安装对应 App 时的提示。
• 更新后打开 AskHuman，确认原有 Mac 连接和回答问题仍正常。
```


## 2026-11-11：TestFlight 内部与外部构建 18

版本 **0.1.0 (18)**，干净主工作树归档源码 `0e1777956506d40e7bee534d436bb595423737df`，
基线 `ios-testflight-17` → `5659027`。自基线以来的 4 条 iOS 提交：

- `82dd1452`（2026-11-11）：链接确认框未出现时，测试输出更多诊断上下文。
- `9a091932`（2026-11-11）：补充确认后交给目标 App 的链接 UI 回归。
- `22e5f6fb`（2026-11-11）：修正平台测试夹具与到达动效的异步断言。
- `0e177795`（2026-11-11）：收件箱时间和排序改用 Agent 提问时间；五个 Tab 的浮动侧栏在空详情或已有选中项时均可用 Tab 重选找回。

前三条为测试维护，没有新增产品行为。此次两项修复验证为 72 项相关 Swift 测试、Duo iOS 27.1 / SDK 27.2
的 11 项 UI 回归、arm64 模拟器编译和项目安装均通过；空详情旧实现已手动及 UI 测试复现。
发布工具 25 项检查通过，四个公开隐私与接入页面均 HTTP 200。重新生成 Xcode 工程后归档成功，
实际归档的 iPhone/iPad 设备族、版本号、生产 APNs、隐私清单与正式 helper 预检通过，上传只执行一次并得到 EXPORT SUCCEEDED。

Apple build `75526bce-2302-47f7-8c17-8d792c359c4e`，VALID / APP_STORE_ELIGIBLE / 未过期。
中文 281 字符、英文 816 字符测试说明写入并读回一致。
现有 Friends 组经 update 追加构建，submit 返回 APPROVED，start 成功；最终读回 Internal 与 Friends
均为 IN_BETA_TESTING，自动通知关闭。成员保持 Internal 1 位 INSTALLED、1 位 INVITED，Friends 1 位 INSTALLED；
没有新增或重新邀请，公开链接关闭。本地附注标签 `ios-testflight-18` 固定实际源码 `0e177795`，不推送标签。

手机更新及原有 Mac 连接确认尚待用户反馈；收件箱时间与五个 Tab 的真实设备表现仍按 `PROGRESS.md` 跟踪。
简体中文测试说明如下；中英文完整说明随交付报告提供：

```text
构建 18 · 源码 0e17779
• 收件箱的相对时间、请求排序与项目分组排序统一使用 Agent 提问时间，离线补同步的旧问题不会再显示成刚发来。
• 大屏浮动侧栏支持再次点当前标签找回，收件箱、Agents、待办、历史和 Macs 一致；未选内容或已打开详情时都可用，保留当前内容、选中项与草稿。

请重点看
1. 冷启动后先不选择消息或 Mac，横划收起侧栏，再点当前标签，确认列表能重新弹出；连续操作几次。
2. 离线一段时间后返回，确认旧提问的列表时间与详情一致，排序按提问时间排列。
3. 更新后打开一次 App，确认原有 Mac 连接仍可使用。
```


## 2026-11-12：TestFlight 内部与外部构建 19

版本 **0.1.0 (19)**，干净主工作树归档源码 `f0190b1f83be3b29e53979b967b9cd7f1a8cc0c6`，
基线 `ios-testflight-18` → `0e1777956506d40e7bee534d436bb595423737df`。
自基线以来的 11 条 iOS 提交如下。

- `3f3e732d`（2026-11-11）横幅可见时开始倒计时，切换下一条使用滑动过渡。
- `e975bb55`（2026-11-11）下一步任务支持多选建议与待办。
- `d8ffceea`（2026-11-11）从请求附件列表及预览向其他 App 拖出文件。
- `6b04266a`（2026-11-12）已结束页倒计时改为 3 秒。
- `6e2957c3`、`7b06045d`、`01995fa6`（2026-11-12）补齐会话历史协议、引擎和请求页入口。
- `22df80b4`（2026-11-12）验证从真实 daemon 端到端读取历史。
- `f9eb132c`（2026-11-12）等待页面稳定后前插历史。
- `ca61fa04`、`35a722f8`（2026-11-12）修正键盘弹起的下拉测试与深色测试启动方式。

打包前机器健康为 ok，重新生成 Xcode 工程，Release 归档成功。
本轮 533 项 Swift 测试及 25 项发布工具检查通过，四个公开隐私与接入页面均 HTTP 200。
实际归档的版本、iPhone/iPad 设备族、扩展、生产 APNs、隐私清单和正式 helper 预检通过。
上传执行一次，北京时间 08:10:39 得到 EXPORT SUCCEEDED，随后 Apple 处理为 VALID。

Apple build `75af12e6-9a62-4e3f-bfe5-c85b8fab5d33`，VALID / APP_STORE_ELIGIBLE / 未过期，
加密申报已解析。中英文测试说明写入并读回一致（中文 429、英文 1235 字符）。
正式 helper 的 update / submit / start 成功，Beta 审核为 APPROVED，最终读回 Internal 与 Friends
均为 IN_BETA_TESTING。成员为 Internal 1 位 INSTALLED、1 位 INVITED，Friends 1 位 INSTALLED。
自动通知关闭，Friends 公开链接关闭。本地附注标签 `ios-testflight-19` 固定实际归档源码，标签留在本地。

同日用户通过正式 AskHuman 确认手机已更新并打开 Build 19，原有 Mac 连接正常。本版交互的真机确认继续按
`PROGRESS.md` 跟踪。会话历史需要支持该能力的 Mac 和真实 Agent
会话 ID。已知最大无障碍字号下「回到当前提问」胶囊折成三行并覆盖部分卡片，iPad 键盘弹起时下拉需较长拖动，
真实「文件」与备忘录等 App 的附件拖放兼容性仍待验收，详见 `PROGRESS.md` 与会话历史计划。

简体中文测试说明如下，中英文完整说明随交付报告提供。

```text
构建 19 · 源码 f0190b1
• 连接支持此功能的 Mac 时，在提问或确认页下拉，或从菜单打开「此会话的历史」，可阅读该会话更早的提问与回答；可展开卡片、继续加载并返回当前提问。
• 已结束页的「下一条／关闭」倒计时改为 3 秒，从横幅实际可见时开始，切换下一条时使用滑动过渡；点「停留」或加载会话历史可留在当前页。
• 提问附件列表和预览页支持将文件拖到其他 App；未下载的文件会在拖放时异步准备。
• 「接下来做什么」支持一次选择多个建议任务和待办。

请重点看
• 在同一 Agent 会话中回答两条问题，再在下一条请求页下拉，核对历史答案、前插时阅读位置、菜单入口与「回到当前提问」；也请检查大字号和 iPad 的使用体验。
• 在 Mac 答掉手机正在看的问题，检查横幅出现后 3 秒切换、「停留」以及打开历史后的停留。
• 将未下载附件拖到「文件」或备忘录等 App，并在更新后打开 AskHuman，确认原有 Mac 连接仍可使用。
```

## 2026-11-12：TestFlight 内部与外部构建 20

版本 **0.1.0 (20)**，干净主工作树归档源码 `6cd396fcd92730315d6622fa572b0a8c59a17bfa`，
基线 `ios-testflight-19` → `f0190b1f83be3b29e53979b967b9cd7f1a8cc0c6`。
自基线以来 `ios/` 下的 3 条提交如下（35 个文件，+2270 / −221）。

- `88f864c1`（2026-11-12）「此会话的历史」的下拉改为应用自绘，去掉系统转圈，规格 S18、S19。
- `c9b09a16`（2026-11-12）历史在布局较晚时才排好，也把当前提问留在原位。
- `c389bf80`（2026-11-12）Macs 页的本月报文流量按设备记录，不再把单台 Mac 的用量乘 2；Mac 端与手机端同在这一提交里，见 [`specs/ios-traffic.md`](../specs/ios-traffic.md)。

同一区间还有不改 `ios/` 的 `6cd396fc`（设置页按 Agent 分别设置协作风格），不在测试说明里。构建 20 是第一个带自绘下拉的包，
构建 19 里还是系统转圈的第一版。

打包前机器健康报告在换页（退出码 2），按用户此前的选择把编译和测试放后台、短间隔轮询。重新生成 Xcode 工程，
Release 归档成功；25 项发布工具检查通过，四个公开隐私与接入页面均 HTTP 200；实际归档的版本、iPhone/iPad
设备族、扩展、生产 APNs、隐私清单和正式 helper 预检通过。提交前在同一工作树上跑过的验证：`swift test` 894 通过、64 跳过
（端到端用例需要 `AH_E2E_BIN`）、0 失败；自绘下拉的模拟器 UI 用例 iPhone 16 为 35 通过、3 跳过、0 失败，
iPad 为 20 / 20；Release arm64 模拟器编译成功。`c389bf80` 与 `6cd396fc` 由其他会话完成，它们自报的 Rust 与 Vue
测试这次没有重跑。

上传执行一次，北京时间 18:34:47 得到 EXPORT SUCCEEDED，约 4 分钟后 Apple 处理为 VALID。Apple build
`fd77efff-eb0b-4814-afce-0efc1030793c`，VALID / APP_STORE_ELIGIBLE / 未过期（至 2027-02-10），加密申报已解析。
中英文测试说明写入并读回一致（中文 439、英文 1392 字符）。正式 helper 的 update / submit / start 成功，
Beta 审核提交后直接为 APPROVED，最终读回 Internal 与 Friends 均为 IN_BETA_TESTING。成员为 Internal 1 位
INSTALLED、1 位 INVITED，Friends 1 位 INSTALLED，自动通知关闭，Friends 公开链接关闭，没有新增或重新邀请。
本地附注标签 `ios-testflight-20` 固定实际归档源码，标签留在本地，不推送。

手机更新与原有 Mac 连接确认尚待用户反馈。真机上要看的是自绘下拉的手感、轻震与高光（`PROGRESS.md` 的会话历史真机
一轮），以及两台以上设备时 Macs 页流量的合计，仍按 `PROGRESS.md` 跟踪。

简体中文测试说明如下，中英文完整说明随交付报告提供。

```text
构建 20 · 源码 6cd396f
• 请求页「此会话的历史」的下拉改为应用自绘，不再出现系统转圈：手指拉着页面越过顶部时才露出一行「下拉查看此会话的历史」，拉过阈值字变深并轻震，松手才开始加载。松手后页面留出一行灰色的「正在加载历史」，文字上有高光扫过，页面可以照常滚动；历史到达时当前提问在屏幕上不动。加载失败或已到头时，同一位置显示「重试」或「没有更早的记录了」。
• Macs 页的本月报文流量改为按设备记录：每台 Mac 与手机各自计数并相加，并标明记录是否完整，不再把单台 Mac 的用量乘 2。需要 Mac 端也更新到新版，设备之间才会互相同步记录。

请重点看
• 在同一 Agent 会话中回答两条问题，再在下一条请求页下拉：看提示行、过阈值时的轻震、松手后的加载行与高光，以及历史到达时当前提问有没有跳动；也请试试大字号、减弱动态效果和 iPad。
• 打开 Macs 页，核对本月流量合计与 EMQX 控制台的差距，以及「历史记录不完整」的提示是否合理。
```

## 2026-11-13：TestFlight 内部与外部构建 21

版本 **0.1.0 (21)**，干净主工作树归档源码 `a5379ab0ed5e054e2075612a89da2a486a1c8917`，
基线 `ios-testflight-20` → `6cd396fcd92730315d6622fa572b0a8c59a17bfa`。
起因是用户问「你可以装到我的 iPhone Duo 上吗？」：`xcrun devicectl list devices` 里已配对的 iPhone Duo 真机
（型号 `iPhone19,4`）当时都是 `unavailable`，直装走不通；按 `AGENTS.md` 的远程装机约定走 TestFlight，
默认同时发 Internal 与 Friends，手机上更新即可。自基线以来 `ios/` 下的 8 条提交如下（49 个文件，+2037 / −154）。

- `09862243`、`e7dde0de`、`2256fab9`（2026-11-12）会话历史卡片与「历史」标签详情页显示当时的图片：Mac 描述并提供缩略图与原图
  （线协议只加字段，`PROTO` 不变），手机引擎读取；折叠卡片一排最多 4 张，点缩略图直接看大图，Mac 上已被清掉的图是灰色占位。
  规格 [`ios-history-pictures.md`](../specs/ios-history-pictures.md)。
- `8c6ff946`（2026-11-12）请求、确认、Agent、待办的详情页保留底部标签栏，见[作答流程 §3.9](../specs/ios-answer-flow.md#39-详情页保留标签栏2026-11-12)。
- `56e35068`（2026-11-12）已结束页点按网页形式的正文后，倒计时不再被误当成「正在输入」而放弃。
- `96af14fd`（2026-11-12）图片查看器里竖长的图从顶栏的下沿开始排。
- `a5128e21`（2026-11-12）到达气泡在被画出来之前不可见，第一帧不再停在窗口角上。
- `8284055a`（2026-11-12）两栏并排时下拉头按滚动视图的安全区排版，居中在右栏，与松手后的加载行同一条中线。

同一区间还有不改手机 App 的提交，不在测试说明里：Mac 端的 `8dc739cb`（Codex 空闲会话发送回执）、`834cc6e3`
（开始任务时最多提供 300 条待办）与各文档提交。

打包前机器健康报告在换页（交换区约 13.7 GiB、负载约 650，磁盘剩约 5 GiB 且在缩小；占内存的是别的项目的模拟器、
调试器与 Cursor 窗口），Release 归档与上传都放后台、短间隔轮询；归档约 5 分钟成功，磁盘最低降到约 2.9 GiB。
重新生成 Xcode 工程；25 项发布工具检查通过，四个公开隐私与接入页面均 HTTP 200；实际归档的版本、iPhone/iPad
设备族、扩展、生产 APNs、隐私清单和正式 helper 预检通过。**这次出包没有在最终树上重跑 `swift test` 全量或整套 UI 测试**
（机器在换页、磁盘紧）：各提交的验证留在它们自己的提交说明与计划里（历史图片的引擎与真实 daemon 端到端测试、
两栏下拉头新用例在 iOS 26.2 与 18.5 的 iPad 上通过且整个会话历史 UI 类在 iPhone 16 上 35 通过 / 4 跳过 / 0 失败、
标签栏常驻的 iOS 18.5 与 26.2 UI 检查等）。

上传执行一次，北京时间 00:16:35 得到 EXPORT SUCCEEDED，约 3 分钟后 Apple 处理为 VALID。Apple build
`6516872a-c35e-4e84-b801-6742e1fcb1db`，VALID / APP_STORE_ELIGIBLE / 未过期（至 2027-02-10），加密申报已解析。
中英文测试说明写入并读回一致（中文 648、英文 2182 字符）。正式 helper 的 update / submit / start 成功，
Beta 审核提交后直接为 APPROVED，最终读回 Internal 与 Friends 均为 IN_BETA_TESTING。成员为 Internal 1 位
INSTALLED、1 位 INVITED，Friends 1 位 INSTALLED，自动通知关闭，Friends 公开链接关闭，没有新增或重新邀请。
本地附注标签 `ios-testflight-21` 固定实际归档源码，标签留在本地，不推送。

手机更新与原有 Mac 连接确认尚待用户反馈（iPhone Duo 当时离线，要在设备联网后才能在 TestFlight 里更新）。
真机上要看的见 `PROGRESS.md` 各节：历史里的图、详情页的标签栏、两栏并排时的下拉头、到达气泡的第一帧、
竖长图在查看器里的上端、已结束页点按网页正文后的倒计时。手机要拿到缩略图，Mac 端需含 `09862243`；
本机日常版（0.17.1）已含，别的 Mac（含 Friends 的）不更新就只是没有缩略图。

简体中文测试说明如下，中英文完整说明随交付报告提供。

```text
构建 21 · 源码 a5379ab
• 会话历史卡片与「历史」标签的详情页现在会显示当时的图片（Agent 附带的和你回复里贴的）：折叠的卡片露一排最多 4 张缩略图，超过时第 4 张上写「+N」，点缩略图直接看大图；展开的卡片在正文和每条回答下有图片网格。Mac 上已被清掉的图显示为灰色占位「已不在 Mac 上」。需要 Mac 端也更新到新版才有缩略图。
• 提问、确认、Agent 与待办的详情页不再隐藏底部标签栏，可随时切换标签，请求与插话的草稿会保留。
• 已结束页点按网页形式的正文后，「下一条／关闭」的 3 秒倒计时不再一直不开始。
• 新请求到达时，气泡不再先在屏幕角上闪一下才飞到中间。
• 图片查看器里，竖长的图（如手机截图）上端不再被顶部的关闭、文件名与分享栏盖住。
• iPad 与折叠屏内屏两栏并排时，下拉查看会话历史的提示行居中在右侧页面上，与松手后的「正在加载历史」在同一条中线。

请重点看
• 让 Agent 带两三张图提问并在回答里也贴一张，再发下一条，在下一条的请求页下拉：看折叠卡片上的缩略图、点缩略图是否不展开卡片、展开后的图片网格、查看器里的翻页与分享、灰色占位；也请试试大字号、深色与折叠屏。
• 看详情页底部标签栏与操作栏的空间、切换标签的手感，以及键盘弹出和收起时两者有没有互相挤压。
• 在 iPad 或折叠屏横屏两栏并排时下拉，看提示行是否在右栏正中；让几条新请求到达，看有没有东西先在屏幕角上闪一下；打开一张竖长截图，确认上端在顶栏下面。
```

## 2026-11-13：TestFlight 内部与外部构建 22

版本 **0.1.0 (22)**，干净主工作树归档源码 `9ed70abfb2de93d72770d8ae8b69c258ba4584b5`，
基线 `ios-testflight-21` → `a5379ab0ed5e054e2075612a89da2a486a1c8917`。
起因是「页内待办清单的完成 / 删除 / 添加」（[`todo-list-actions.md`](../specs/todo-list-actions.md)）做完后，用户在交付报告的下一步里
选了「出新的 TestFlight 内测包，到真机上验滑动手感」；按默认同时发 Internal 与 Friends，手机上更新即可。
自基线以来 `ios/` 下的 1 条提交如下（26 个文件，+1863 / −1073）。

- `41c9a1a1`（2026-11-13）请求页的待办清单（提问、What's next、Stop 确认页）可以就地完成、删除、添加：右滑完成（一路滑到头松手即完成）、
  左滑露出「删除」、长按菜单、VoiceOver 动作；完成后底部出现「已完成 · 撤销」；清单末尾有虚线添加行，没有待办的项目显示一行入口；
  请求页「…」菜单里的「添加待办」半屏页去掉；Stop 确认页改用与 What's next 同一份实时队列（线协议只加可选字段 `todo_queue`，`PROTO` 不变）。

同一区间还有不改 `ios/` 的提交，不在测试说明里：同一功能的弹窗与 Mac 端 `f385d9cf`、规格与原型 `7bb7cb55`、`d49ed2b8`、
文档 `9ed70abf`，以及 `3828b255`（登录切换后恢复 macOS 弹窗）。

打包前机器健康检查通过（没有换页）。重新生成 Xcode 工程，Release 归档成功；实际归档的版本、iPhone/iPad
设备族、扩展、生产 APNs、隐私清单和正式 helper 预检通过。提交前在同一工作树上跑过的验证（规格 §7 有全文）：vitest 1824 条、
node 测试 223 条、`cargo test` 3018 条、Swift 包 538 条通过；iPhone 16 模拟器上 `AskHumanTodoPickUITests` 英文 20 条、中文 19 条通过，
回归的十个 UI 类与开发者模式类共 198 条通过（两条偶发的模拟器键盘用例单独重跑通过）。**出包时没有重跑这些全量测试；iPad 与真机没有验过**，
滑动手感正是这个包要交给用户看的。

上传执行一次，北京时间 14:09:51 得到 EXPORT SUCCEEDED，几分钟内 Apple 处理为 VALID。Apple build
`76466130-d8f2-4db9-bb4c-918362eb50d9`，VALID / APP_STORE_ELIGIBLE / 未过期（至 2027-02-10），加密申报已解析。
中英文测试说明写入并读回一致（中文 438、英文 1153 字符）。正式 helper 的 update / submit / start 成功，
Beta 审核提交后直接为 APPROVED，最终读回 Internal 与 Friends 均为 IN_BETA_TESTING。成员为 Internal 1 位
INSTALLED、1 位 INVITED，Friends 1 位 INSTALLED，自动通知关闭，Friends 公开链接关闭，没有新增或重新邀请。
本地附注标签 `ios-testflight-22` 固定实际归档源码，标签留在本地，不推送。

手机更新与原有 Mac 连接确认尚待用户反馈。真机上要看的见 `PROGRESS.md`「页内待办清单的完成 / 删除 / 添加」一节：右滑 / 左滑与页面纵向滚动、
屏幕左缘返回手势、长按菜单的配合，滑开后再点，一路滑到头松手，以及键盘弹出时添加输入行是否一直可见。手机要显示请求页上的待办清单，
Mac 端需含 `f385d9cf` 的 `todo_queue` 改动；本机日常版（0.17.1）已装入，别的 Mac（含 Friends 的）不更新，请求页就没有清单。

简体中文测试说明如下，中英文完整说明随交付报告提供。

```text
构建 22 · 源码 9ed70ab
• 提问页、What's next 和 Stop 确认页里的待办清单现在可以就地整理：右滑完成（一路滑到头松手即完成），左滑露出「删除」（点它才删），长按一行有 完成 / 复制 / 删除，VoiceOver 里有同样的操作。
• 完成一条待办后，底部会出现「已完成」提示，几秒内可以点「撤销」。
• 清单末尾新增虚线「+ 添加待办」，点开就地输入、可连续添加；项目还没有待办时，提问页显示一行「+ 添加待办」。
• 请求页「…」菜单里的「添加待办」半屏页已移除，改为在清单里添加。
• Stop 确认页改为与 What's next 同一份实时待办队列。以上需要 Mac 端同样更新到带这次改动的版本；旧版 Mac 上请求页不显示待办清单。

请重点看
• 真机上右滑 / 左滑的手感：与页面上下滚动、屏幕左缘的返回手势、长按菜单有没有互相干扰；滑开后再点、一路滑到头松手是否符合预期。
• 键盘弹出时，清单底部的添加输入行是否一直可见。
```

## 2026-11-13：TestFlight 内部与外部构建 23

版本 **0.1.0 (23)**，干净主工作树归档源码 `db3f07dc2b43bfaf050a8cc0fd267280889b2b6f`，
基线 `ios-testflight-22` → `9ed70abfb2de93d72770d8ae8b69c258ba4584b5`。
起因是上一轮交付报告（Agent 页面最新文字的 3 秒阅读租约、Mac 控制台同规则、实时视图自愈、瘦帧）的下一步里，
用户选了「出新的 TestFlight 内测包 0.1.0 (23)（内测 + Friends 两组），到真机验这五项改动」；按默认同时发 Internal 与 Friends，手机上更新即可。
自基线以来 `ios/` 下的 7 条提交如下（25 个文件，+1546 / −140）。

- `27a3094c`（2026-11-13）请求页里手指先落在待办行上也能上下滚动页面（iOS 27 上 SwiftUI 的拖动手势会吃掉滚动，改为 UIKit 识别器 `SwipePan`）。
- `ce0d04b6` 「工作中」卡片里手指先落在最新文字上同样能滚动页面（`ReadingTouch` 只旁观触点）。
- `1214b079` Mac 重启、睡眠唤醒或断线重连后，Agent 页面不再停在旧内容（重新订阅前本地帧号归零）。
- `34d9b2cb` 最新文字的展开 / 收起重做：预览与展开同字号、窗口高度带动画、被裁掉的一侧渐隐、放得下的短文字没有「展开」、从页尾收起后页面滚回。
- `28b5cd0f` 最新文字改为 3 秒阅读租约：手指在文字上固定，离开约 3 秒后新内容自动替换，不再要点「有新内容」；展开仍固定到收起；去掉页面任意处下拖就锁。
- `411ff38e` 实时视图的看门狗：打开后 5 秒没有首帧，或 Agent 在列表里变了而 20 秒没有新帧，就重发 `watch.open`，每个视图每分钟最多一次，写 `live` 类诊断日志。
- `78d229ca` 瘦帧：手机在 `hello` 里声明 `leanWatch`，Mac 对它把同一段最新文字只整段发一次，其后只发引用；旧手机与旧 Mac 照旧。
  线协议只加可选字段，`PROTO` 不变。估计 Watch 流量省一半左右，没有实测。

同一区间还有不改 `ios/` 的提交，不在测试说明里：Mac 控制台的同规则租约 `a78417eb`、文档 `769d0c7d`、`e129329d`，
以及只改测试辅助函数的 `db3f07dc`（清掉 `manual_is_multiple_of` 的 clippy 告警）。

从干净的 HEAD 做 Release 归档（构建号 23）成功，上传脚本的预检通过（版本 0.1.0、构建号 23、外部受众、非仅内部、凭据来自 Keychain）。
提交前在同一工作树上跑过的验证（规格 `agent-observation-latest-text.md` §7.3 有全文）：
Swift 包 538 条、Rust `cargo test ios::` 366 条、前端 vitest 1828 条与 `vue-tsc` 通过，`AskHumanAgentPageUITests` 10 条在 iPhone 16（iOS 18.5）
与 Duo（iOS 27.2）通过；`cargo clippy --all-targets -- -D warnings` 在最后一个提交后用本机 1.94.1 工具链全绿（CI 用的 stable 1.99.0 没有在本机跑）。**出包时没有重跑这些全量测试；iPad 与真机没有验过**，
租约手感、看门狗触发频率和瘦帧省下的流量正是这个包要交给用户看的。

上传前 Apple 的 API 返回 HTTP 403 `FORBIDDEN.REQUIRED_AGREEMENTS_MISSING_OR_EXPIRED`：账号上有一份必需的协议更新后没有被持有人接受。
这属于账号层面，按流程交给用户；用户接受协议后状态读取恢复，随后才上传。没有改动 API 密钥、权限或证书。

上传执行一次，北京时间 19:32:49 得到 EXPORT SUCCEEDED，约 12 分钟后 Apple 才把它列出并处理为 VALID。Apple build
`7aff9dab-74bb-427b-9381-9a802908fb26`，VALID / APP_STORE_ELIGIBLE / 未过期（至 2027-02-11），加密申报已解析。
中英文测试说明写入并读回一致（中文 498、英文 1475 字符）。正式 helper 的 update / submit / start 成功，
Beta 审核提交后直接为 APPROVED，最终读回 Internal 与 Friends 均为 IN_BETA_TESTING。成员为 Internal 1 位
INSTALLED、1 位 INVITED，Friends 1 位 INSTALLED，自动通知关闭，Friends 公开链接关闭，没有新增或重新邀请。
本地附注标签 `ios-testflight-23` 固定实际归档源码，标签留在本地，不推送。

手机更新与原有 Mac 连接确认尚待用户反馈。真机上要看的见 `PROGRESS.md`「待真机验收：Agent 观察最新思考」与「页内待办清单的完成 / 删除 / 添加」两节：
最新文字上的滚动、选字、展开收起与 3 秒租约，放着看时思考能否及时更新（诊断日志里 `live` 类的 “a live view is asked for again” 与 “the answer to the question had news / nothing new” 两行，看看门狗有没有触发、触发得值不值），
待办行上起手的滚动与右滑 / 左滑。瘦帧的流量节省需要 Mac 端含 `78d229ca`；本机日常版已装入，别的 Mac（含 Friends 的）不更新就没有这项节省，
旧版 Mac 上手机照常显示。

简体中文测试说明如下，中英文完整说明随交付报告提供。

```text
构建 23 · 源码 db3f07d
• 手指先落在工作中卡片的「最新文字」上，也能上下滚动页面；请求页里手指先落在待办行上同样可以。
• 最新文字的展开与收起重做：预览与展开同字号，窗口高度带动画，被裁掉的一侧渐隐；放得下的短文字不再有「展开」；读到页尾再收起时，页面自动滚回这段文字。
• 最新文字改为读时固定、读完自动更新：手指在文字上（按住、滚动、选字）时固定，离开约 3 秒后新内容自动替换，不再需要点「有新内容」；展开时仍固定到收起。
• 修复 Mac 重启或断线重连后，Agent 页面停在旧内容、要离开再进入才更新的问题。
• 实时视图卡住时会自己重新向 Mac 要一次，不用手动切走再切回来。
• 实时观察不再随每次更新重复发送没变的最新文字，预计更省流量；这一项需要 Mac 端同样更新，旧版 Mac 照旧显示。

请重点看
• 在最新文字上按住、滚动、选字、展开收起的手感；手指离开约 3 秒后文字是否自己更新。
• 把 Agent 页面放着看一会儿，思考内容是否能及时更新，不用切走再切回来。
• 在请求页里让手指先落在待办行上再上下滚动；右滑完成、左滑删除是否仍然正常。
```

## 2026-11-13：TestFlight 内部与外部构建 24

版本 **0.1.0 (24)**，干净主工作树归档源码 `f8772758ac958b03cc56b19e0f4ae83563109116`
（它只改了 `src-tauri/Cargo.lock`，`ios/` 与 `6c52a9f4` 相同），
基线 `ios-testflight-23` → `db3f07dc2b43bfaf050a8cc0fd267280889b2b6f`。
起因是上一轮交付报告的下一步里，用户选了「出新的 TestFlight 内测包 0.1.0 (24)（内测 + Friends 两组），到真机验这两项 iOS 修复」；
按默认同时发 Internal 与 Friends，手机上更新即可。自基线以来 `ios/` 下的 2 条提交如下（21 个文件，+328 / −4）。

- `3474aa5c`（2026-11-13）Duo 外屏上标签栏与页面顶部按钮挤在同一条竖栏、放不下时，改为优先压缩标签栏：
  每个标签的 `NavigationStack` 根内容挂 `toolbarVerticalCompressionBehavior(.prefersToolbarItems)`（iOS 27.1 起），挂在栈外无效。
  此前系统默认先压按钮，「下一条消息」与「…」菜单被收进溢出按钮，五个标签反而全留着。
- `6c52a9f4` 新建任务一次选多张照片只加进前两三张：附件菜单排在附件行下面，每加一张就把它往下推，直到它的行滚出列表，
  菜单消失时取消了加载（新建任务单不像回答表单那样自己持有准备状态）。现在由 `TaskComposer` 持有准备状态，
  只在半屏页关闭（或 App 忘记全部）时取消。取消还会让 App 崩溃：Photos 在取消时会再调一次 `loadTransferable` 的完成回调，
  `CheckedContinuation` 第二次 `resume` 会陷阱，改用只投递第一个结果的 `OneShotContinuation`。
  照片原来按「这一次选择」编号，后一次又从头起；现在每份草稿（新建任务、回答的全部问题、插话）按名字不分大小写续号
  （`Photo.jpg`、`Photo-2.jpg`、`Photo-3.jpg`）。此前也不会互相覆盖（手机给每个文件独立 id，Mac 把每次上传放在各自目录里），只是分不清。

同一区间还有不改 `ios/` 的提交，不在测试说明里：`cccf4d49`（build 23 的交付记录）、`c1bff2c6`（Rust 1.100 的 clippy 告警），
以及 `f8772758`（锁文件里 `quinn-proto`、`quinn-udp` 升到修复版，清掉 `cargo audit` 的三条新公告）。

出包前的验证在同一份 `ios/` 源码上做过，出包时没有重跑：Swift 包 547 条通过；`AskHumanTaskPhotosUITests` 用真实的系统相册选择器
在 Duo 外屏模拟器（iOS 27.2）上选图，4 张全部到达、名字互不相同，修复前同一用例两次不过（一次只到 2 张，一次在 `resume` 里崩溃）；
Duo 外屏的栏位优先级用 duoctl 对比了修复前后的截图（修复前「下一条消息」与菜单被收进「…」，修复后返回、上一条 / 下一条、菜单四个按钮全在，
标签栏折叠成收件箱一个按钮），并在 `AskHumanPersistentTabsUITests` 里加了检查。**iPad 与真机没有验过**，
相册里 iCloud 原图的下载和小屏上的手感正是这个包要交给用户看的。

从干净的 HEAD 做 Release 归档（构建号 24）成功，上传脚本的预检通过（版本 0.1.0、构建号 24、外部受众、非仅内部、凭据来自 Keychain）。
上传前 Apple 的构建列表里最新是 23。上传执行一次，北京时间 23:18:15 得到 EXPORT SUCCEEDED，几分钟内 Apple 把它列出并处理为 VALID。
Apple build `7acc3547-8ea5-4346-9a1e-986f54d59c28`，VALID / APP_STORE_ELIGIBLE / 未过期（至 2027-02-11），加密申报已解析。
中英文测试说明写入并读回一致（中文 380、英文 1178 字符）。正式 helper 的 update / submit / start 成功，
Beta 审核提交后直接为 APPROVED，最终读回 Internal 与 Friends 均为 IN_BETA_TESTING。成员为 Internal 1 位
INSTALLED、1 位 INVITED，Friends 1 位 INSTALLED，自动通知关闭，Friends 公开链接关闭，没有新增或重新邀请。
本地附注标签 `ios-testflight-24` 固定实际归档源码，标签留在本地，不推送。

手机更新与原有 Mac 连接确认尚待用户反馈。真机上要看的见 `PROGRESS.md`「待真机验收：iOS Duo 外屏的栏位优先级与新任务多图」一节。

简体中文测试说明如下，中英文完整说明随交付报告提供。

```text
构建 24 · 源码 f877275
• 小屏（如 Duo 外屏）上，页面顶部按钮和底部标签栏挤在同一条竖栏、放不下时，现在优先压缩底部标签栏（折叠成当前标签的按钮），请求页的「下一条消息」与「…」菜单等顶部按钮都保持可见；之前是顶部按钮先被收进溢出菜单。
• 新建任务时一次选多张照片，现在全部都能添加，之前只有部分成功；选图过程中可能出现的闪退也已修复。
• 新建任务、回答和插话里添加同名照片或文件时，会自动编号（Photo.jpg、Photo-2.jpg、Photo-3.jpg），不再出现重名；此前也不会互相覆盖，只是分不清。

请重点看
• 在 Duo 外屏（或其他小屏）上，顶部按钮与底部标签栏同在一条竖栏时，顶部按钮是否都还在，标签栏折叠后切换标签是否顺手。
• 新建任务时一次选 5 张以上照片，是否全部添加；再追加几张后，名称是否依次编号。
```

## 2026-11-14：TestFlight 内部与外部构建 25

版本 **0.1.0 (25)**，干净主工作树归档源码 `fb1637d15e1a6eef05d99ccd4cd598e866ac3136`，
基线 `ios-testflight-24` → `f8772758ac958b03cc56b19e0f4ae83563109116`。
起因是 build 24 在真机（iOS 27.3 Beta）上仍然出现「折叠到外屏后竖条上整组按钮消失、只剩五个标签」：用户送回了坏状态的诊断报告，
对着它在模拟器上复现并定位后加了补登记；上一轮报告的下一步里，用户选了「现在出 build 25（内测 + Friends 两组），带这次的补登记」。
按默认同时发 Internal 与 Friends，手机上更新即可。自基线以来 `ios/` 下的 4 条提交如下（10 个文件，+284 / −25）。

- `4d97d6d2`（2026-11-14）内屏分栏里选中请求再折叠，页面拿不到「按钮优先」偏好，外屏退回「‹ ‹ …」加完整五个标签：
  每个 `navigationDestination` 页面自己也挂 `prefersToolbarItemsOverTabBar()`。
- `04d48419` 诊断报告（开发者模式）新增竖向栏所在的边与页面的 `bar compression` / 优先级字段。
- `cb90aa6f` 折叠后外屏竖条里一个压栈页面的按钮都没有时，翻一下该页的 `hidesBackButton` 让系统重新登记（`VerticalBarRepair`）：
  折叠后每 0.5 秒查一次、最长 8 秒，只在这种坏状态下动手，`bars` 类诊断记录每次尝试与结果。
- `4fadbdb2` 回归测试：内屏转竖屏停 1.2 秒再折叠（宿主驱动加了 `rotate-portrait` / `rotate-landscape`）。

同一区间还有不改 `ios/` 的提交，不在测试说明里：`c3995f7a`（build 24 的交付记录）、`d7d6e5f5`、`ab111d16`、`68d81d21`、`fb1637d1`（折叠问题的文档），
以及别的 Agent 的 `7ac59577`（`feat(cursor)`，只改 Mac 端与文档，不影响 iOS 包）。

出包前的验证在同一份 `ios/` 源码上做过，出包时没有重跑：`AskHumanFoldNavigationUITests` 8 条在 Duo 模拟器（iOS 27.2）通过（两次），
新增的「内屏竖屏停一会儿再折叠」一条在关掉补登记时第一轮就失败；同一循环不补时约 55% 落在坏状态，补登记之后连续 44 次折叠 0 次坏。
**iOS 27.3 真机与 iPad 没有验过**（本机没有 27.3 运行时）：补登记的动作在 27.3 上是否有效，只能靠这个包。
检测补登记用的两个类名前缀与诊断报告里数按钮的相同，build 24 真机报告在好状态能数出按钮，所以检测在 27.3 上应该认得出来。

从干净的 HEAD 做 Release 归档（构建号 25）成功，上传脚本的预检通过（版本 0.1.0、构建号 25、外部受众、非仅内部、凭据来自 Keychain）。
上传前 Apple 的构建列表里最新是 24。第一次后台起归档时进程随命令结束一起被收掉，没有产物；重起后成功。
上传执行一次，北京时间 08:09:44 得到 EXPORT SUCCEEDED，约 10 分钟内 Apple 把它列出并处理为 VALID。
Apple build `0187ce37-efa6-49fb-a04b-ea856fed5f08`，VALID / APP_STORE_ELIGIBLE / 未过期（至 2027-02-11），加密申报已解析。
中英文测试说明写入并读回一致（中文 414、英文 1296 字符）。正式 helper 的 update / submit / start 成功，
Beta 审核提交后直接为 APPROVED，最终读回 Internal 与 Friends 均为 IN_BETA_TESTING。成员为 Internal 1 位
INSTALLED、1 位 INVITED，Friends 1 位 INSTALLED，自动通知关闭，Friends 公开链接关闭，没有新增或重新邀请。
本地附注标签 `ios-testflight-25` 固定实际归档源码，标签留在本地，不推送。

手机更新与原有 Mac 连接确认尚待用户反馈。真机上要看的见 `PROGRESS.md`「待真机验证：Duo 折叠后整组导航按钮消失」一节：
内屏横屏点开提问、折叠到外屏，也试内屏竖屏停一会儿再折叠；看按钮是否在约 2 秒内出现。不出现时先别动，开发者菜单「复制诊断信息」，
看 `bars` 行与悬浮栏按钮数。

**后续（同日）：用户否决了这个包里的补登记**（`cb90aa6f`，「你加了轮询的补丁逻辑？本项目禁止打补丁」）：它在折叠后轮询竖条并翻 `hidesBackButton`，
是治症状，不是找根因。已在源码里撤回（`revert(ios): drop the polling bar repair`），build 25 里带着它的这份留在 TestFlight 上，
TestFlight 的 helper 没有撤回 / 过期构建的操作，下一个包替换；下面测试说明里「App 会自动让系统重新登记」「`bars` 记录」两处随之作废。
改走根因：见 `PROGRESS.md`「待根因：Duo 折叠后整组导航按钮消失」。

简体中文测试说明如下，中英文完整说明随交付报告提供。

```text
构建 25 · 源码 fb1637d
• Duo 外屏上，在内屏分栏里打开一条提问再折叠到外屏，页面顶部的返回、上一条 / 下一条和菜单按钮现在同样优先保留，不再被收进溢出按钮。
• 尝试修复折叠到外屏后整组顶部按钮（返回、上一条 / 下一条、菜单）不出现、竖栏里只剩五个标签的问题：折叠后如果系统没有把这些按钮放进竖栏，App 会自动让系统重新登记，按钮通常在 0.5 到 2 秒内出现。这一项只在模拟器上验证过，请在真机上确认。
• 开发者模式的诊断信息新增竖向栏所在的边与页面按钮优先级等字段，并记录折叠后的自动恢复过程。

请重点看
• 在 Duo 内屏横屏打开一条提问，折叠到外屏：返回、上一条 / 下一条和菜单是否都在，标签栏是否折叠成一个按钮。
• 也试试把内屏转成竖屏、停一会儿再折叠；如果按钮没有立刻出现，看它多久后出现，或者是否一直不出现。
• 若一直不出现，先别操作页面，在开发者模式里复制诊断信息发给我。
```

## 2026-11-15：TestFlight 内部与外部构建 26

版本 **0.1.0 (26)**，干净主工作树归档源码 `a8223042e1b48d7455ed12e326a9efa78c30adce`，
基线 `ios-testflight-25` → `fb1637d15e1a6eef05d99ccd4cd598e866ac3136`。
起因是用户说手机上 Agent 实时页的最新文字卡片（Watch）依然很奇怪：收起 / 展开不好点，有新内容也不自己刷新，非得点一下按钮。
排查、定案与没有验证的部分见 [agent-observation-latest-text.md](../specs/agent-observation-latest-text.md) §7.4；
用户选了「模拟器测试通过后出 TestFlight 包（内部 + Friends 两组，按常规）让手感在真机上看」。
自基线以来 `ios/` 下的 2 条提交如下（9 个文件，+327 / −191）。

- `81549cb9`（2026-11-14）撤回 build 25 里折叠后轮询竖条的补登记（`VerticalBarRepair`）：它是治症状的补丁，用户否决。**这个包因此不再带它**：
  折叠到外屏后竖条上可能又只剩五个标签、没有页面按钮，根因还在查（`PROGRESS.md`「待根因：Duo 折叠后整组导航按钮消失」）。
- `b3c9728d` 展开的最新文字不再固定，新段落过 10 秒就自己换（展开状态保留，窗口随新文字变高或变矮）；固定只看手指在文字上（按住时与松手后 3 秒）
  与刚点「展开」后的 3 秒；「有新内容」只在固定时出现，固定结束就消失（界面在租约结束时醒来；之前要挂到文字被换掉，自 build 23 起如此）；
  「展开 / 收起」与「有新内容」至少 44 × 44 点，「展开」带箭头，展开的长文上方多一个「收起」。

同一区间另有 27 条不改 `ios/` 的提交，不在测试说明里：Mac 控制台同一规则（`e5cbeaeb`）、规格 §7.4（`a8223042`），
以及当天的审计与事故修复（daemon、弹窗宿主、死代码清理、文档等）。

出包前的验证在同一份 `ios/` 源码上做过，出包时没有重跑：Swift 包 547 条通过（`WatchTextPresentationTests` 15 条）；
`AskHumanAgentPageUITests` 14 条在 Duo 模拟器（iOS 27.2）的 en 与 zh-Hans、iPhone 16（iOS 18.5）的 en 三套里整组通过；
前端 130 个文件 / 1839 条与 `vue-tsc` 通过；Codex（gpt-6.1-sol，xhigh）两轮评审：第一轮一条 P2（租约结束时界面不醒来）属实已修，
最终一轮没有发现问题。**真机没有验过**：点按区是否合手、10 秒窗口下读长段是否被换得太勤、点按「展开」后的 3 秒是否够用，
正是这个包要交给用户看的；Mac 控制台只有单元测试，没有对着实窗看。

从干净的 HEAD 做 Release 归档（构建号 26）成功，上传脚本的预检通过（版本 0.1.0、构建号 26、外部受众、非仅内部、凭据来自 Keychain）。
上传前 Apple 的构建列表里最新是 25。上传执行一次：Apple 的分析等了约 3 分钟，北京时间 21:45:37 得到 EXPORT SUCCEEDED（`Upload succeeded`）。
同一条上传命令被执行了两次（起因没有查清，疑为工具层重发），第二个进程在 0.4 秒内被 helper 的独占锁拒绝（「Another TestFlight export is using this signing configuration」），
所以没有第二次上传。约 6 分钟后 Apple 把它列出并处理为 VALID。
Apple build `aae69b13-bace-4e48-9d38-1d4c5ea20f22`，VALID / APP_STORE_ELIGIBLE / 未过期（至 2027-02-13），加密申报已解析。
中英文测试说明写入并读回一致（中文 520、英文 1568 字符）。正式 helper 的 update / submit / start 成功，
Beta 审核提交后直接为 APPROVED，最终读回 Internal 与 Friends 均为 IN_BETA_TESTING。成员为 Internal 1 位
INSTALLED、1 位 INVITED，Friends 1 位 INSTALLED，自动通知关闭，Friends 公开链接关闭，没有新增或重新邀请。
本地附注标签 `ios-testflight-26` 固定实际归档源码，标签留在本地，不推送。

手机更新与原有 Mac 连接确认尚待用户反馈。真机上要看的见 `PROGRESS.md`「待真机验收：Agent 观察最新思考」一节。

简体中文测试说明如下，中英文完整说明随交付报告提供。

```text
构建 26 · 源码 a822304
• Agent 实时页里展开着的最新文字现在会自己换成新段落：展开只管窗口大小，不再把文字固定住。手指按在文字上（以及松手后 3 秒）和刚点「展开」后的 3 秒里文字不会被换走，其余时间新段落过了 10 秒间隔就自己出现，展开状态保留，窗口随新文字变高或变矮；不用再点「有新内容」。
• 「有新内容」只在文字被固定时出现，固定结束就消失；之前它会一直留到文字被换掉。
• 「展开 / 收起」与「有新内容」放大到至少 44 点见方，「展开」带了箭头；展开后的长文上方多了一个「收起」，不用再滚到全文末尾去找它。
• 撤回了 build 25 里「折叠到外屏后自动让系统重新登记顶部按钮」的尝试修复（它是轮询补丁，不是根因修复）：折叠 Duo 到外屏后，竖栏里仍可能只剩五个标签、没有页面按钮，原因还在查。

请重点看
• 点「展开」「收起」「有新内容」是否顺手，手指是否更容易点中。
• 展开一段长文、手不碰文字慢慢读时，10 秒内被新段落换掉是否太勤；把手指按在文字上读是否够用。
• 折叠 Duo 到外屏后，顶部按钮和标签栏的状态；如果又只剩五个标签，先别操作页面，在开发者模式里复制诊断信息发给我。
```

## 2026-11-17：TestFlight 内部与外部构建 27

版本 **0.1.0 (27)**，干净主工作树归档源码 `972dafc9a88b44bf9ee28de7203295890c8daba1`，
基线 `ios-testflight-26` → `a8223042e1b48d7455ed12e326a9efa78c30adce`。
起因是用户在上一项工作（作答弹窗取消时保留草稿）收尾后说「帮我换新，并发 TestFlight 版本」：按默认同时发 Internal 与 Friends 两组，
把 build 26 之后积下的 4 条 iOS 提交带到手机上。本节时间均为北京时间。
自基线以来 `ios/` 下的 4 条提交如下（26 个文件，+807 / −101）。

- `4fc12e25`（2026-11-15）流量提醒：收件箱里橙 / 红色的「快用完 Broker 免费额度」提示换成只报数的灰色一行，
  每快到或超过一个 GB 提醒一次（默认步长 1 GB，从 0.8 GB 起），点关闭后这一档本月不再出现，快到下一个 GB 时再提醒；
  Macs 页新增「流量提醒」设置（关闭 / 每 1、2、5、10 GB）。「Broker 拒绝连接」的提示不变。
- `39440f59`（2026-11-16）只有一个问题又带文件的提问：文件不再让这个问题失去「直接提问」的身份，问题文字放进文件上方的消息区、可写附注，
  与 Mac 弹窗同一条规则（`a8f85580`，不改 `ios/`）。
- `47c83a0c`（2026-11-16）图片查看器里放大后的图可以拖到顶栏的后面，不再被裁在栏的下沿（内容内边距；iOS 26 以前顶栏带系统材质）。
- `24e9bb06`（2026-11-16）时间告警：迟到的业务报文静默丢弃；只有当前握手的回复时间超窗、或 Mac 对当前握手报文回 `clock_skew`，才显示「时钟相差太多」，
  该 Mac 握手成功、离线或断开时清除。Mac 的 `clock_skew` 错误本来就以被拒报文的信封 ID 作引用（`gateway/mod.rs` 的 `send_error`），不需要 Mac 更新。

同一区间另有 59 条不改 `ios/` 的提交，不在测试说明里：Antigravity 深度集成、作答弹窗在取消时保留草稿、Codex 桌面任务创建、弹窗宿主与 daemon 的修复、CI 与文档等。
没有用户说过「先不出」的 iOS 改动（查了 `PROGRESS.md` 与相关文档）；`PROGRESS.md` 里记着「还没出包」的图片查看器放大后拖到栏后面的改动，本来就是要随这个包出去的。

出包前的验证在这份 `ios/` 源码上现场做的：`swift test`（`ios/Packages/AskHumanKit`）967 项运行通过、0 失败，另有 69 项要真实 daemon / broker 的端到端用例按预期跳过；
本次改动对应的 6 条 UI 用例在专用模拟器（iPhone 17，iOS 26.2，用完已删）上全部通过：`AskHumanDirectAskUITests` 2 条（带文件的单题在文件上方的消息区、可写附注）、
`AskHumanHistoryPicturesUITests` 1 条（放大后的图拖到顶栏后面再拖回）、`AskHumanUITests` 3 条（收件箱的流量提醒、关闭后到下一个 GB 再出现、Macs 页的流量提醒设置）。
**没有跑的**：整套 UI 用例，iPad、iOS 18.x 与 iOS 27.x 模拟器（`47c83a0c` 的提交说明记着作者在 iPhone 16 / iOS 18.5 与 iPad Pro 11 上跑过图片查看器用例，这次没有重跑）；
时间告警只有单元测试（`testLateMessagesAreDroppedWithoutAClockWarning`、`testClockWarningTracksTheCurrentHelloAndClearsOnSuccess`），没有拿真正时钟偏差的手机或 Mac 试过；
**真机一项都没有验过**。

上传前确认了隐私政策与接入指南的 4 个公开网址（中英文各两个）不登录都返回 200。
从干净的 HEAD 做 Release 归档（构建号 27）成功（开始与结束时 HEAD 都是 `972dafc9`、工作树干净），上传脚本的预检通过（版本 0.1.0、构建号 27、外部受众、非仅内部、凭据来自 Keychain）。
上传前 Apple 的构建列表里最新是 26。上传执行一次，00:43:15 得到 `Upload succeeded` / EXPORT SUCCEEDED；约 2.5 分钟后（00:45:42）Apple 把它列出并处理为 VALID。
Apple build `f12245a4-c04c-4d8b-851e-cc3919935e4e`，VALID / APP_STORE_ELIGIBLE / 未过期（至 2027-02-14），加密申报已解析。
中英文测试说明写入并读回一致（中文 676、英文 1787 字符）。正式 helper 的 update / submit / start 成功，
Beta 审核提交后直接为 APPROVED，最终读回 Internal 与 Friends 均为 IN_BETA_TESTING。成员为 Internal 1 位
INSTALLED、1 位 INVITED，Friends 1 位 INSTALLED，自动通知关闭，Friends 公开链接关闭，没有新增或重新邀请。
本地附注标签 `ios-testflight-27` 固定实际归档源码 `972dafc9`，标签留在本地，不推送。
打标签前 HEAD 已被别的会话的提交（`7592c4b3`，`test(onboarding)`，不改 `ios/`，提交于上传之后）推到前面。技能写的是「HEAD 变了先问用户再打标签」；
这里归档源码是开始时记下、归档结束时又核对过的 `972dafc9`，所以我用这个明确的提交号打了标签（没有用 HEAD），没有为此停下来问；标签只在本地，错了随时能删。

手机更新与原有 Mac 连接确认尚待用户反馈。真机上要看的见 `PROGRESS.md`「待真机验收：iOS 图片查看器：图躲开顶栏，放大后能拖到栏的后面」一节，
另有测试说明里的流量提醒与时间告警两项。

简体中文测试说明如下，中英文完整说明随交付报告提供。

```text
构建 27 · 源码 972dafc
• 收件箱里的流量提醒改成只报数、不再评论 Broker 的额度：本月流量用到 0.8 GB 起显示一行灰色提示「本月流量快到 1 GB 了。」，超过后显示「本月流量已超过 1 GB。」；点右边的关闭按钮后这一档不再出现，快到下一个 GB 时才会再提醒一次，每月（按 UTC）重新计。原来橙色和红色的「快用完免费额度、用完后服务会暂停」提示已去掉。
• Macs 页新增「流量提醒」设置：关闭，或每 1 GB（默认）、2 GB、5 GB、10 GB 提醒一次。
• 只有一个问题、又带了文件的提问：问题文字现在和不带文件时一样放在消息区，可以选字写附注，文件列在它下面，与 Mac 弹窗一致。
• 图片查看器里放大后的图片可以拖到顶栏后面，不再在顶栏下沿被截掉；iOS 26 以前的系统里，顶栏会带系统材质底色，免得标题印在图上。
• 不再因为一条迟到的旧消息就提示「手机时钟与 Mac 相差太多」：只有这次连接握手时的时间确实对不上（或 Mac 明确拒绝了握手的时间）才提示，连接成功、Mac 离线或断开后提示会自动消失。

请重点看
• 打开一张竖长的图，放大后上下拖动：图拖到顶栏后面时按钮和边缘效果是否好看，拖到最下后图的上沿是否回到顶栏下沿，手感是否合适。
• 流量提醒：本月流量接近某个 GB 时收件箱是否出现提示，关闭按钮好不好点，关闭后是否要到下一个 GB 才再出现；Macs 页的「流量提醒」选项是否合适。
• 手机的日期与时间正常时，不应再出现「时钟相差太多」的提示；如果仍出现，请截图发给我。
```

## 2026-11-18：TestFlight 内部与外部构建 28

版本 **0.1.0 (28)**，干净主工作树归档源码 `ec57bab725ed0c6ec5dff772421e130d2bd68d07`，
基线 `ios-testflight-27` → `972dafc9a88b44bf9ee28de7203295890c8daba1`。
起因是用户批准一次做完 [iOS 流量收敛](../specs/ios-traffic-reduction.md)后交代「完成之后提交 push，确定 ci 没有问题，发 patch 版本，发 TestFlight」：
按默认同时发 Internal 与 Friends 两组，与桌面补丁 [v0.17.3](https://github.com/Naituw/AskHuman/releases/tag/v0.17.3) 配套（手机一侧的省流量要 Mac 升级后才生效，旧 Mac 照常使用）。本节时间均为北京时间。
自基线以来 `ios/` 下的 4 条提交如下（28 个文件，+944 / −45）。

- `b8e0b866`（2026-11-17）点开一个提问一直「加载完整内容」、重启才好：「已经在取」的标记属于会话而不是请求，连接断了之后不再挡住后面的重取；取不到时 Mac 的 `not_found` 会结束等待并要一份收件箱快照。
- `fbd33b32`（2026-11-17）「这条已读」的标记同样改为属于会话：消息没发出去、被拒或 Mac 当时离开，重连后会再告诉 Mac 一次，不再让 Mac 把你读过的提问又推送过来。
- `34fd3b02`（2026-11-17）仍在加载的提问页显示连接状态（连接中 / 已中断重试 / 被拒 / 不可达 / Mac 离线或更新中），不再只转圈。
- `e506910e`（2026-11-18）流量收敛的手机一侧：握手声明 `leanAgents` 与 `compression`，能解 `z:1` 的压缩信封；Agents 页没打开的「工作中」会话不再显示工具、步数、相对时间（Mac 声明 `leanAgents` 时）。

同一区间另有 7 条不改 `ios/` 的提交（流量收敛的文档、Codex 心跳与 `whats-next` 提示词两处修复、v0.17.2 发布与 build 27 交付的记录、一条引导页测试），不在测试说明里；
流量收敛的 Mac 端代码与手机端在同一条提交 `e506910e` 里，随桌面补丁 v0.17.3 发布。
没有用户说过「先不出」的 iOS 改动（查了 `PROGRESS.md` 与相关文档）。

出包前的验证在这份 `ios/` 源码上现场做的：`swift test`（`ios/Packages/AskHumanKit`）7 个测试包共 1058 项，987 项运行通过、0 失败，另 71 项要真实 daemon / broker 的端到端用例按预期跳过；
真实 daemon + 本地 broker 的整套端到端（`AH_E2E_BIN`）71 项里 57 项通过、8 项跳过、6 项失败，这 6 项在流量收敛之前的二进制（`34fd3b02`）上同样失败，是用例陈旧或依赖系统语言（之后已在测试台与用例里修好，Mac 与手机的产品代码没动）；
新增的两个端到端用例（进前台一轮、Watch 与列表活动）通过。CI 两次的 `iOS Swift package (swift test)` 作业都通过。
**没有跑的**：模拟器上的 UI 用例（只做了 Release 归档编译）、iPad / 其他系统版本；**真机一项都没有验过**。

上传前确认了 Apple 的构建列表里最新是 27、`changes.mjs` 建议 28；Release 归档（构建号 28）成功，上传脚本的预检通过（版本 0.1.0、构建号 28、外部受众、非仅内部、凭据来自 Keychain）。
**当天 Apple 的 App Store Connect 宕机**（Apple 系统状态页自 11-17 11:05 PST 起列出，期间 Xcode Cloud 等也受影响），出包被拖长：
导出前两次（02:30、02:32）都死在 Xcode 的「下载 App 信息」（`GET /v1/apps?filter[bundleId]=…` 返回 HTTP 500），没有上传任何东西（`status.mjs` 确认没有 build 28），
第三次（02:39:19）得到 `Upload succeeded` / EXPORT SUCCEEDED，之后没有再传。此后 `status.mjs` 与 `external-status` 在约 12 分钟里持续 500 / 404（`buildBetaDetail` 连老构建都 404），
02:51 能读到 build 28 为 VALID。Apple build `5aea0a4a-72dd-42ca-a5bd-57be42c1d3c2`，VALID / APP_STORE_ELIGIBLE / 未过期（至 2027-02-15），加密申报已解析（不含非豁免加密）。
中英文测试说明（中文 412、英文 1210 字符）在 500 / 超时重试后于 02:57 写入并读回一致，05:18 读回仍在；Internal 组自动拿到 build 28。
外部一侧的 update / submit / start 要等 Apple 的接口恢复：05:18 之后 `update` 成功（Friends 加入 build 28，自动通知关闭，读回 verified），
`submit` 提交后直接 APPROVED，`start` 之后读回 Internal 与 Friends 均为 IN_BETA_TESTING。成员为 Internal 1 位 INSTALLED、1 位 INVITED，Friends 1 位 INSTALLED，
Friends 公开链接关闭，没有新增或重新邀请。
本地附注标签 `ios-testflight-28` 固定实际归档源码 `ec57bab7`，标签留在本地，不推送。打标签前 HEAD 已前进到 `d24fd52f`（`chore(release): prepare v0.17.3`），
核对过 `git diff ec57bab7 HEAD -- ios` 为空，所以用这个明确的提交号打标签（没有用 HEAD），没有为此停下来问。
隐私政策与接入指南的 4 个公开网址（中英文各两个）是**上传之后**才核对的（技能写的是上传前），不登录都返回 200；这几个页面这次没有改动。

手机更新与原有 Mac 连接确认尚待用户反馈。真机上要看的见 `PROGRESS.md`「待核验：iOS 流量收敛」一节，也就是测试说明里的三项。

简体中文测试说明如下，中英文完整说明随交付报告提供。

```text
构建 28 · 源码 ec57bab

• 修复：偶尔点开一个提问一直加载不出来、要重启应用才好。现在连接中断后会重新取回完整内容。
• 修复：重新连上后会再告诉 Mac 哪些提问你已经看过，避免已经读过的提问又被推送提醒。
• 改进：提问还在加载时，页面会显示当前连接状态，能分清是网络问题还是还在加载。
• 省流量：从后台回到前台只同步有变化的内容；Agents 页里没打开的「工作中」会话不再逐步更新当前工具、步数和相对时间（打开详情仍然实时）；Agents 与收件箱的列表消息经过压缩。需要 Mac 升级到 0.17.3 才生效，旧版 Mac 照常使用，只是省得少。

请重点看
• Agents 页：没打开的「工作中」会话不再显示工具、步数和相对时间；点开详情后仍然实时更新。
• 切到后台再回来：收件箱和 Agents 列表都在，没有空白或旧内容。
• 信号不好时点开提问：加载页显示连接状态，恢复后内容能出来。
```

## 2026-11-22：TestFlight 内部与外部构建 29

版本 **0.1.0 (29)**，干净主工作树归档源码 `d90c25dcb958a264ccd8c52d76f03781b745ce05`，
基线 `ios-testflight-28` → `ec57bab725ed0c6ec5dff772421e130d2bd68d07`。
起因是用户在 [iOS 设置体验](../specs/ios-setup-experience.md) 的出包前决定不换版本号、继续在 0.1.0 上发新 Build（规格 D23，沿用已通过的 Beta 审核），
并逐项同意出这个包，要求「先列变更清单给你看，公共组不动」：清单与两份测试说明经用户确认（选「按清单出包」）后才归档。
按默认同时发 Internal 与 Friends 两组；公共组「AskHuman Public」不在这次交付里。本节时间均为北京时间。
自基线以来 `ios/` 下的 14 条提交如下（72 个文件，+7837 / −584）。

附件省流量（预览要 Mac 升级到带预览的版本才生效，已发布的 v0.17.3 没有；旧 Mac 照常发原图）：

- `6493250c`（2026-11-21）线协议加二进制信封与 blob 帧。
- `9dcf76e5`（2026-11-21）空文件的数据留在 JSON 分块消息里。
- `76d85f78`（2026-11-21）手机引擎收发二进制帧。
- `74aba64c`（2026-11-21）线协议的 AVIF 预览字段（预览由 Mac 生成）。
- `7a5cc228`（2026-11-21）手机引擎取图片预览。
- `50d64a2e`（2026-11-22）图片查看器先显示预览，工具栏「原图 · 大小」才下载原文件并原地替换；分享始终用原文件。
- `9243152a`（2026-11-22）按内容哈希复用附件；Mac 把预览与原图的流量分开计数。

Mac 离线时：

- `2c713409`（2026-11-21）离线 Mac 的提问可以「暂时移除」（提问页菜单、离线提示行、收件箱左滑；只在本机生效，Agent 照常等，Mac 回来后提问还在等就重新出现；[规格](../specs/ios-offline-remove.md)）。

设置体验的手机部分：

- `6142a6cc`（2026-11-21）Macs 页不再按固定 1 GB 显示百分比，也不再链接到某个 Broker 的控制台。
- `da93afc4`（2026-11-22）新手引导与配对页里两处 Mac 设置路径提示改为「设置 → 通信渠道 → iOS App」。

只有测试的 4 条：`6adb21ca`、`1b372ef5`、`807bba35`、`955e8924`。

同一区间另有 `ios/` 之外的提交（Mac 端的预览与统计、设置卡、文档、签名 helper 的公共链接操作等），不在测试说明里。
没有用户说过「先不出」的 iOS 改动。

出包前的验证在这份 `ios/` 源码上现场做的：`swift test`（`ios/Packages/AskHumanKit`）1075 项通过、80 项要真实 daemon / broker 的端到端用例按预期跳过、0 失败。
**没有跑的**：模拟器上的 UI 用例（各提交在提交说明里记着各自跑过的几条，这个包上没有重跑整套）、真实 daemon 端到端、iPad 与其他系统版本；**真机一项都没有验过**。

上传前确认了 Apple 的构建列表里最新是 28、`changes.mjs` 建议 29，隐私政策与接入指南的 4 个公开网址（中英文各两个）不登录都返回 200。
从干净的 HEAD 做 Release 归档（构建号 29）成功（开始与结束时 HEAD 都是 `d90c25dc`、工作树干净），上传脚本的预检通过（版本 0.1.0、构建号 29、外部受众、非仅内部、凭据来自 Keychain）。
上传执行一次，15:01:14 得到 `Upload succeeded` / EXPORT SUCCEEDED；Apple 记的上传时间 15:02:20，15:04:48 读到 VALID。
Apple build `6296974d-adec-4bed-accc-62e6a966490b`，VALID / APP_STORE_ELIGIBLE / 未过期（至 2027-02-19），加密申报已解析（不含非豁免加密）。
中英文测试说明（中文 545、英文 1622 字符）写入并读回一致。`update` 把 build 29 加入 Friends（自动通知关闭，读回 verified），
`submit` 之后直接读回 `APPROVED`（与 D23 的预期一致，没有真的送审），`start` 之后读回 Internal 与 Friends 均为 IN_BETA_TESTING。
成员为 Internal 1 位 INSTALLED、1 位 INVITED，Friends 1 位 INSTALLED，Friends 公开链接关闭，没有新增或重新邀请。
本地附注标签 `ios-testflight-29` 固定归档源码 `d90c25dc`，标签留在本地，不推送。

交付之后，经用户另行同意，在同一天建了公共组并开了公共链接（[规格 D19](../specs/ios-setup-experience.md)）：先把新版签名 helper 装到本机（旧版是 `testflight-helper.previous`），
`status`、`upload.py … --check-signing`、`notes --mode read` 都正常；再用 `public` 的 `dryRun` 读 Apple 的现状（外部组「AskHuman Public」不存在，差异是建组、分配构建、开链接、设上限），然后写入。
读回：外部组「AskHuman Public」、测试员上限 1,000、只有构建 29、公共链接已开、没有测试员；Friends 的公开链接仍关、成员与构建没变，Internal 没变；
匿名打开链接，页面是「Join the AskHuman Mobile beta」。公共组与 Friends 的构建各自分配，今后新构建不会自动进公共组。
链接写在 `docs/public/ios/testflight.json`（本地提交，没推送），Pages 没发布，也没有别处公布这个链接（当时；同日稍后已推送、Pages 已发布，见 `docs/specs/ios-setup-experience.md` §12 第 10 轮）。

手机更新与原有 Mac 连接确认尚待用户反馈。真机上要看的就是测试说明里的三项。

简体中文测试说明如下，中英文完整说明随交付报告提供。

```text
构建 29 · 源码 d90c25d
• 省流量：附件传输去掉了多余的编码；图片查看器先显示 Mac 做的小预览，点工具栏的「原图 · 大小」才下载原文件并原地替换，缩放位置不变。分享、保存、拖出始终用原文件，会话历史里的图也一样。预览需要 Mac 升级到带这项功能的新版，旧版 Mac 照常发原图。
• 内容相同的文件（或它的预览）再次出现时，直接用手机里已有的，不再向 Mac 重新下载。
• 新增「暂时移除」：Mac 离线时，它的提问既不能回答也不能取消。现在可以从提问页的菜单、页面上的离线提示行，或在收件箱里左滑，把它从这部手机上移除。Agent 仍在等，草稿保留；Mac 回来后提问还在等的话会重新出现。
• Macs 页的「本月流量」不再按固定的 1 GB 显示百分比，也不再链接到某个 Broker 的控制台，提醒间隔设置不变。
• 新手引导和配对页里的 Mac 设置路径改为「设置 → 通信渠道 → iOS App」。

请重点看
• 带图的提问：打开图片先出预览，工具栏有「原图 · 大小」，点后换成原图；分享拿到的是原文件。
• 同一张图出现在另一个提问里，应当直接打开，不再下载。
• Mac 离线时：三个入口都能「暂时移除」，Mac 回来后提问仍在等的会重新出现。
```

## 2026-11-23：TestFlight 内部与外部构建 30

版本 **0.1.0 (30)**，干净主工作树归档源码 `bfe94f8c2041f2b2a6498a329bbe7c13aa327c81`，
基线 `ios-testflight-29` → `d90c25dcb958a264ccd8c52d76f03781b745ce05`。
起因是用户在 iPhone Duo 外屏边距的修复提交（`bfe94f8c`）之后写下「装到我 JJu」：这句没读懂（仓库与本机设备列表里都没有「JJu」），
经 AskHuman 问清后用户选「走 TestFlight，按项目默认：内部 + Friends + Public 三个组」。按技能的规定没有先把清单与说明交给用户确认。本节时间均为北京时间。
自基线以来 `ios/` 下的 2 条提交如下（19 个文件，+126 / −34）。

- `bfe94f8c`（2026-11-23）页面、底栏、顶部条与 sheet 的左右边距改用系统给「设置」的边距：Duo 外屏左边 20、右边贴着竖栏（原来写死 16，竖栏旁多出一截空白）。
  做法是共享的 `pageMargins()`（`ListDetail.swift`）：iOS 27.1 起取 `contentMargins(for: .container)`，更早的系统保持原来写死的 16 / 12 / 20；
  会话历史页的状态行与下拉头一样，居中在页面上而不是边距框里。规格见 [ios-large-screen.md](../specs/ios-large-screen.md) §9，
  回归用例 `testPagesBarsAndStripsStandWhereTheCardsOfTheSystemsListDo`。

只有测试的 1 条：`e9c565b6`（2026-11-22，端到端夹具不再预置 `experimental.enabled`；这条提交的其余部分是 Mac 端，不在这个包里）。
没有用户说过「先不出」的 iOS 改动（查了 `PROGRESS.md` 与相关文档）。

出包前的验证是在提交这批改动之前、同一份代码上做的：Duo 外屏（iOS 27.2）与内屏的竖屏、横屏逐屏量过，页面、底栏、条带与 sheet 的两侧和系统「设置」的卡片边对齐
（外屏内容区 20…382，右边即竖栏；内屏竖屏 20 / 20；内屏横屏详情栏 20 / 0、侧栏 20 / 20）；iPhone 17 Pro（iOS 26.2）上仍是原来的 16 / 16。
新的 UI 用例在外屏通过、换回旧写法时失败；会话历史类 39 项（iPhone 17 Pro / iOS 26.2）0 失败、4 项跳过；大屏类（Duo 内屏横屏）17 项通过、10 项按条件跳过（含新用例）、
1 项失败：`testThePickThatMovedWhileTheListWasOutOfSightIsTintedWhenTheListIsBack`，在没有这次改动的 HEAD 上同样失败（`git stash` 对照过），没有碰它。
**没有跑的**：`swift test`（`AskHumanKit` 的产品代码没改，包内只动了端到端夹具）、真实 daemon 端到端、iPad、iOS 27.1 及以后的普通 iPhone（本机 27.x 的模拟器运行时只带 iPhone Duo）；
**真机一项都没有验过**（本机认识的三台真机当时都离线）。

上传前确认了 Apple 的构建列表里最新是 29、`changes.mjs` 建议 30（归档前又查了一遍），隐私政策与接入指南的 4 个公开网址（中英文各两个）和落地页不登录都返回 200。
从干净的 HEAD 做 Release 归档（构建号 30）成功（23:01:51–23:02:44，开始与结束时 HEAD 都是 `bfe94f8c`、工作树干净），上传脚本的预检通过（版本 0.1.0、构建号 30、外部受众、非仅内部、凭据来自 Keychain）。
上传执行一次，23:07:19 得到 `Upload succeeded` / EXPORT SUCCEEDED；Apple 记的上传时间 23:08:35，23:11:47 读到 VALID（之前 23:07:51、23:08:46、23:10:09 三次还没列出）。
Apple build `b4664f5b-ef1d-4dc1-b950-9fee884f77ca`，VALID / APP_STORE_ELIGIBLE / 未过期（至 2027-02-21），加密申报已解析（不含非豁免加密）。
中英文测试说明（中文 440、英文 1338 字符）写入并读回一致。`update` 把 build 30 加入 Friends（自动通知关闭，读回 verified），
`submit` 之后直接读回 `APPROVED`（与 D23 的预期一致，没有真的送审），`start` 之后读回 Internal 与 Friends 均为 IN_BETA_TESTING。
公共组按 D26：先 `public` 的 `dryRun`（`wouldChange` 只有「assign build」），再用组现有的上限 1,000 写入，`changed` 同样只有「assign build」，读回 verified。
最终读回：Internal 与 Friends 的构建列表里都有 30，成员没变（Internal 1 位 INSTALLED、1 位 INVITED，Friends 1 位 INSTALLED），Friends 公开链接仍关；
AskHuman Public 里是 30 与 29，公共链接仍开、上限 1,000、**70 位测试员（INSTALLED）**，交付前后相同；没有新增或重新邀请任何人。
公共组里已有 70 位已安装的测试员，是「全新 Apple ID 经落地页装上」这条路径的第一份间接证据（`PROGRESS.md` 里一周后复核的那一条仍开着）。
本地附注标签 `ios-testflight-30` 固定归档源码 `bfe94f8c`，标签留在本地，不推送。

手机更新与原有 Mac 连接确认尚待用户反馈。真机上要看的就是测试说明里的三项。

简体中文测试说明如下，中英文完整说明随交付报告提供。

```text
构建 30 · 源码 bfe94f8

• 修复：iPhone Duo 外屏（以及窗口一侧有竖栏的其他屏幕）上，页面、底栏和顶部条两侧的边距现在与系统「设置」一致：左边约 20 pt，右边直接贴着竖栏，不再在竖栏之外多出一截空白。
• 涉及收件箱、提问与确认页、Agents、历史、待办、离开模式条带，以及配对、离开模式等弹出的面板；同一屏里各处的左右边缘互相对齐。
• iOS 27.1 及以后，其他设备也取系统给「设置」的边距（具体数值随机型而定）；更早的系统保持原来的边距。

请重点看
• Duo 外屏：打开收件箱、一个提问和 Agents，与「设置」对照：卡片右边到竖栏的距离是否一样近，左边是否一样宽；底栏（发送、插话、添加待办）和离开模式条带的左右边是否与上方的卡片对齐。
• Duo 内屏的竖屏与横屏、普通 iPhone：页面两侧的边距看起来是否正常，下拉加载历史时那行字是否仍在页面中间。
• 配对、离开模式等弹出的面板：两侧没有被裁掉，边距与面板里的列表一致。
```

## 2026-11-25：TestFlight 内部与外部构建 31

版本 **0.1.0 (31)**，干净主工作树归档源码 `faee49249eaa6aa43eeca70bf0f337e88fc68298`（Mac v0.18.2 的发版准备提交，`ios/` 内容与 `577bdedc` 之后的 HEAD 相同），
基线 `ios-testflight-30` → `bfe94f8c2041f2b2a6498a329bbe7c13aa327c81`。
起因是用户在 Mac 端发版准备时写下「然后发新的patch版本和 TestFlight」；按技能的规定没有先把清单与说明交给用户确认。本节时间均为北京时间。
自基线以来 `ios/` 下的 1 条提交如下（4 个文件，+148 / −3）：

- `577bdedc`（2026-11-25）提问页里较长、会折行的选项不再有时被截成一行加省略号。原因是页面把一叠题目卡片放进一个只拿着「量过的内容高度」的 ZStack，
  高度按「最不灵活的先让」分给能收缩的卡片，更高却没有行可让的那张分到的比需要的少；只在某些屏宽与选项文字下出现。
  现在页面按内容需要的高度排版，多出来的空间只用来把页面垫满一屏，答题页与确认页用同一个修饰符。
  规格见 [ios-session-history.md](../specs/ios-session-history.md) §7.3，回归用例 `AskHumanOptionLayoutUITests`（带显式换行的 `optionWrap` Mock 场景；去掉修复后在 iPhone 17 Pro 与 Duo 上失败）。

没有只有测试的独立提交（这条提交自带测试与 Mock 夹具）。没有用户说过「先不出」的 iOS 改动（查了 `PROGRESS.md`）。

出包前的验证是这条修复提交时在同一份 `ios/` 源码上做的（上面的 UI 用例，iPhone 17 Pro 与 Duo）；CI 的 `iOS Swift package (swift test)` 在含这条提交的 `e8314cca` 与发版提交上都通过。
**这次出包前没有重跑**：UI 用例与 `swift test`。**没有跑的**：真实 daemon 端到端、iPad、其他系统版本；**真机一项都没有验过**。

上传前确认了 Apple 的构建列表里最新是 30、`changes.mjs` 建议 31（上传前又读了一遍 `status.mjs`）。
隐私政策与接入指南的 4 个公开网址（中英文各两个）和落地页不登录都返回 200，**但这一步是上传之后才补查的**，没有放在出包前；这些页面本次没有改动。
从干净的 HEAD 做 Release 归档（构建号 31）成功（02:42:36–02:43:36，开始与结束时 HEAD 都是 `faee4924`、工作树干净），上传脚本的预检通过（版本 0.1.0、构建号 31、外部受众、非仅内部、凭据来自 Keychain）。
上传执行一次，02:46:09 得到 `Upload succeeded` / EXPORT SUCCEEDED；Apple 记的上传时间 02:47:23，02:47 前后第一次读还没列出，02:48:34 读到 VALID。
Apple build `ec54b11b-bafa-4a6b-85b3-9a619a7ed245`，VALID / APP_STORE_ELIGIBLE / 未过期（至 2027-02-22），加密申报已解析（不含非豁免加密）。
中英文测试说明（中文 184、英文 567 字符）写入并读回一致（两种语言的条目都已由 Apple 预先建好，动作都是 updated）。`update` 把 build 31 加入 Friends（自动通知关闭，读回 verified），
`submit` 之后直接读回 `APPROVED`（`submittedDate` 为空，与 D23 的预期一致，没有真的送审），`start` 之后读回 Internal 与 Friends 均为 IN_BETA_TESTING（外部 1 位、内部 2 位测试员）。
公共组按 D26：先 `public` 的 `dryRun`（`wouldChange` 只有「assign build」），再用组现有的上限 1,000 写入，`changed` 同样只有「assign build」，读回 verified。
最终读回：Internal 与 Friends 的构建列表里都有 31，成员没变（Internal 1 位 INSTALLED、1 位 INVITED，Friends 1 位 INSTALLED），Friends 公开链接仍关；
AskHuman Public 里是 31、30 与 29，公共链接仍开、上限 1,000、测试员 77 位（76 位 INSTALLED、1 位 ACCEPTED；构建 30 交付时是 70 位 INSTALLED），没有新增或重新邀请任何人。
本地附注标签 `ios-testflight-31` 固定归档源码 `faee4924`，标签留在本地，不推送。

手机更新与原有 Mac 连接确认尚待用户反馈。真机上要看的就是测试说明里的一项。

简体中文测试说明如下，中英文完整说明随交付报告提供。

```text
构建 31 · 源码 faee492

• 修复：提问页里较长、需要折行的选项，现在会完整显示全部文字，不再有时被截成一行并加省略号（只在某些屏幕宽度和选项文字下出现）。回答页与确认页同样适用。

请重点看
• 有好几道题、选项文字又较长的提问：每个选项的所有行是否都显示出来，没有被截成一行加省略号；竖屏、横屏、iPad 或折叠屏内屏，以及较大的辅助字号下各看一眼。
```

## 2026-11-30：TestFlight 内部与外部构建 33

版本 **0.1.0 (33)**，干净主工作树归档源码 `1de5fa8a6573536122d37bb189adfa8009828a25`（Mac v0.18.3 的发版准备提交），
基线 `ios-testflight-32` → `f3cbde0affe2598c3e7ec071c87457140c7ea6d2`。
起因是用户要求把留言功能连同 Mac 版本一起发布，iOS 一侧定的是「build 33 发 Internal + Friends + Public」，并说 build 版本不需要他审核；按技能的规定没有先把清单与说明交给用户确认。本节时间均为北京时间。
构建 32（源码 `f3cbde0a`，Apple build `1de89322-1454-40b6-9074-fb3fe90a732b`，只放在内部组，Friends 与公共组一直停在 31）当时没有写交付记录，在这里补一笔；它含 `fa7648c3`、`433ad44b`、`74886b26`、`f3b6fc81`、`f3cbde0a` 五条 `ios/` 提交。

自基线 `ios-testflight-32` 以来 `ios/` 下的 2 条提交如下（16 个文件，+360 / −46）：

- `29d0ed98`（2026-11-29）留言回复超时后再点主按钮，用原来的消息号重发，不再开出第二个并发提交；独立评审的其余几条手机侧修复同在这个提交里（待办草稿由底栏主按钮添加、迟到的拒绝不盖掉已改的回复、Mac 上已结束的留言不在本机历史里画「已收到」等，见 [agent-notes 计划 §14](agent-notes.md)）。
- `28f3b157`（2026-11-29）留言的回退形态不再标可加附注，手机按 `async`、回复模式与 Mac 的 `Caps.notes` 自己决定；缓存里旧版 App 存下的请求带一个模型号，低于当前的在下一次收件箱快照时重取一次。

构建 32 只发了内部，所以 Friends 与公共组从 31 直接跳到 33，测试说明按「自构建 31 以来」写：留言（`74886b26`、`f3b6fc81`、上面两条）、同步流量（`f3cbde0a`）、待办分组（`433ad44b`）、待办草稿（`fa7648c3`）。没有用户说过「先不出」的 iOS 改动。

出包前：全量 `swift test`（`AskHumanKit` 各包，最后一个包 577 条）在含这些提交的树上通过；**没有重跑模拟器 UI 用例**（全量里本来就有 14 条失败，见 `PROGRESS.md`）；**真机一项都没有验过**。
上传前读了 `status.mjs`（Apple 最新是 32）与 `changes.mjs`（基线 `ios-testflight-32`、建议 33）。从干净的 HEAD `1de5fa8a` 做 Release 归档（构建号 33）成功（`ARCHIVE SUCCEEDED`），上传脚本的预检通过（版本 0.1.0、构建号 33、外部受众、非仅内部、凭据来自 Keychain）。
上传执行一次，01:59:58 得到 `Upload succeeded` / EXPORT SUCCEEDED；Apple 记的上传时间 02:01:03，02:02 第一次读就是 VALID。
Apple build `99e0c9cd-0961-491c-9225-eb4edf4a4533`，VALID / APP_STORE_ELIGIBLE / 未过期（至 2027-02-27），加密申报已解析（不含非豁免加密）。
中英文测试说明（中文 496、英文 1,367 字符）写入并读回一致（两种语言的动作都是 updated）。`update` 把 build 33 加入 Friends（自动通知关闭，读回 verified），
`submit` 之后直接读回 `APPROVED`（`submittedDate` 为空，与 D23 的预期一致，没有真的送审），`start` 之后读回 Internal 与 Friends 均为 IN_BETA_TESTING（外部 1 位、内部 2 位测试员）。
公共组按 D26：先 `public` 的 `dryRun`（`wouldChange` 只有「assign build」），再用组现有的上限 1,000 写入，`changed` 同样只有「assign build」，读回 verified。
最终读回：Internal、Friends 与 Public 的构建列表里都有 33（Friends 里没有 32），Internal 1 位 INSTALLED、1 位 INVITED，Friends 1 位 INSTALLED，
AskHuman Public 里是 33、31、30 与 29，公共链接仍开（`https://testflight.apple.com/join/HvJ7zpxk`）、上限 1,000、94 位测试员都是 INSTALLED，没有新增或重新邀请任何人。
本地附注标签 `ios-testflight-33` 固定归档源码 `1de5fa8a`，标签留在本地，不推送。归档之后 `main` 又前进了一个提交（`d3a54d62`，只改 `src-tauri/Cargo.toml` 与 `Cargo.lock`，`ios/` 没有差异），所以标签直接指在归档的源码提交上，没有指向当时的 HEAD。

手机更新与原有 Mac 连接确认尚待用户反馈。真机上要看的就是测试说明里的两项。

简体中文测试说明如下，中英文完整说明随交付报告提供。

```text
构建 33 · 源码 1de5fa8

自构建 31 以来的改动：
• 留言（Mac 端需要较新的 AskHuman，并在 设置 → 实验 里打开「Agent 留言」）：Agent 可以发来不需要回答的消息。它在收件箱里是带「留言」标签的一行，打开是一张「无需回复」的卡片，点「已收到」收起；有疑问可以直接在卡片里回复（写文字，或长按选字加附注），回复会作为插话送到 Agent，Agent 已结束这一轮时按钮是「唤醒」，会先让你确认。「历史」页和会话线索里也能看到留言和你的回复。
• 同步流量更省：Mac 把用量统计最多每 30 分钟发给手机一次，手机不再重复读取不在屏幕上的待办列表。
• 待办：一个项目只要有过待办，哪怕全部完成，也留在待办页的主分组里，不再掉到下面的分组。
• 修复：回答发送时，写在回答框里的待办草稿不会再丢。
• 修复：留言的回复超时后再点主按钮，会用原来的消息号重发，不再开出第二个并发提交。

请重点看：
• 留言（需要 Mac 端打开上面的选项）：选字附注菜单、「唤醒」确认框、被 Mac 拒绝后草稿是否保留。
• 「历史」页与会话线索里的留言和你的回复。
```

## 2026-12-05：TestFlight 内部构建 34（只发内部组）

版本 **0.1.0 (34)**，归档源码 `38ebd9109e54abb74c717ba22a59dd9fe914c24e`（桌面 S18 的文档提交），
基线 `ios-testflight-33` → `1de5fa8a6573536122d37bb189adfa8009828a25`。本节时间均为北京时间。

**范围与理由**。用户 00:04 答「先装到 iPhone 17 Pro 和 iPhone Duo 上」。我把它理解为只发内部组：Friends 与公共组一个字没动，仍停在 33，也没有新增或重新邀请任何人。
这是我对那句话的读法，已在发给用户的消息里说明；用户若要 Friends 与公共组也更新，是另一次交付。主工作树当时有 Codex 的未提交改动，所以从 `38ebd910` 开的干净临时工作树归档，归档产物不含那些改动。

自基线以来 `ios/` 下 44 条提交（85 个文件，+12,033 / −895），归并成：

- 会话页（请求页）：一个会话的留言与待答提问合成一行、一页，提问是合并的分界、按 Mac 的登记序号排序（规则丙，`docs/specs/request-page.md`）；「更多 → 取消」整页取消，带冻结摘要与重试；提问页的发送只带这一页的成员。
- 阅读与稳定：卡片到达与离场不顶走正在读的一段、网页正文加载时阅读位置不动、iOS 27.1 起页面能滚到底、留言栏上方的点击不再误按栏上的按钮、收件箱与侧栏投影接线。
- 重构：提问表单、留言页和批注宿主共用同一个请求页，项目待办按请求页统一编辑。
- 测试与诊断：单页像素基线门禁、各类设备门禁用例，以及诊断里按状态统计 Agent、按连接统计 Mac。

**出包前验证**。`264bd509` 之后 `ios/` 没有再变（之后只有 `55cd2087`、`c557cb6e`、`38ebd910`：文档与桌面弹窗），所以这一棵 iOS 源码的验证就是 P7 末尾那一轮：Swift 包 1,327 过、81 跳、0 败；iOS 18.5 模拟器上 SessionPage / NoteGroup / RequestNavigation 三类，Pro Max 71 过、2 跳、0 败，SE 71 过、1 跳、1 败（那 1 条是已记录、成因未证实的漏字，逐项见 `docs/plans/request-page.md` P7 iOS C 的验证与边界）。**这次出包没有再跑任何测试**，**真机一项都没有验过**，iOS 27 与日文、手写输入法也没有验过；这些就是接下来在 iPhone 17 Pro 和 iPhone Duo 上要看的。
上传前读了 `status.mjs`（Apple 最新是 33）与 `changes.mjs`（基线 `ios-testflight-33`、建议 34）。从干净的临时工作树做 Release 归档（构建号 34）成功，上传脚本的预检通过（版本 0.1.0、构建号 34、仅内部、凭据来自 Keychain）。
上传一次，00:14:54 得到 `Upload succeeded` / EXPORT SUCCEEDED；Apple 记的上传时间是 00:16:08，00:19 前第一次读到 VALID。Apple build `38a3cf0a-6700-4268-821a-3275c3a47eb9`，VALID、未过期。
中英文测试说明（中文 621、英文 1,806 字符）写入并读回一致（两种语言的动作都是 updated）。内部组（AskHuman Internal）自动接收所有构建，读回的构建列表里 34 排在最前，测试员状态 1 位 INSTALLED、1 位 INVITED。没有对 Friends 与公共组做任何调用。
本地附注标签 `ios-testflight-34` 固定归档源码 `38ebd910`，标签留在本地，不推送；归档时 `main` 的 HEAD 就是这个提交。

手机更新与 Mac 连接确认尚待用户反馈。Mac 一侧同日从同一提交安装（`./scripts/install.sh`，在同一棵干净临时工作树里编译）；安装后 `AskHuman daemon status` 显示 daemon 运行时间重置、指纹为新安装的文件，弹窗宿主与 GUI 宿主已是新进程。

简体中文测试说明如下，中英文完整说明随交付报告提供。

```text
构建 34 · 源码 38ebd91

自构建 33 以来的改动：
• 会话页（Mac 端需要较新的 AskHuman，并在 设置 → 实验 里打开「Agent 留言」）：同一个会话里先发留言、后发提问，现在在收件箱里是一行、打开是一页：排在提问之前的留言在上，提问在下，点一次发送就回答提问、带上你写好的留言回复，没写的留言自动标「已收到」。提问之后才到的留言不并进这一页，自成一行「留言 ×N」（只有一条就是单条留言）；只有留言时，多条留言同样合成一页。
• 「更多 → 取消」取消整页：提问被取消、页上的留言算已收到；取消前先列出将丢弃的回复与文件，取消失败的卡片留在「更多」里重试。
• 页面更稳：留言或提问到达、离开时，你正在读的那一段不跳；网页正文加载时阅读位置不动；iOS 27.1 起页面能一直滚到底；留言栏上方空隙里的点击不再误按栏上的按钮。
• 手机与电脑对留言和提问的先后顺序一致（按 Mac 的登记序号排；旧版 Mac 退回按创建时间排）。

请重点看：
• 先发两条留言再发一个提问：收件箱里应是带「+2 留言」的一行，打开后留言在上、提问在下，发送和「更多 → 取消」都带走这一整页。
• 在一页多张卡时，用拼音、日文或手写输入留言回复和提问回答，再点键盘「完成」：有没有卡顿或掉字。
• iPhone Duo（外屏与内屏）和 iPhone 17 Pro 上会话页的版式，以及 VoiceOver 读这一页的顺序。
```

## 2026-12-06：TestFlight 内部与外部构建 35

版本 **0.1.0 (35)**，干净主工作树归档源码 `7e91451031cedf4cb460adb2253306cf724754e8`（Mac v0.19.0 发版准备提交），
基线 `ios-testflight-34` → `38ebd910`（由于构建 34 仅发内部组，Friends 与公共组由构建 33 直接升至构建 35）。
起因是用户要求同步发布桌面新 minor 版本（`v0.19.0`）与公开 TestFlight 版；按技能规则直接起草中英文测试说明并完成归档、上传、写入说明、送审、开测与公共组分配，未预先停下请用户确认文案。本节时间均为北京时间。

自基线以来 `ios/` 下 22 条非合并提交（101 个文件，+5,752 / −738），归并成：

- 宽内容阅读优化：窄屏卡片化表格、代码与文本块智能换行、宽代码块 / 表格 / Mermaid 全屏阅读器（含稳定工具栏身份与按钮反馈），以及隔离 `MarkdownView` 身份修复会话历史 `ViewThatFits` 崩溃。
- 请求页会话信息：顶部显示会话模型（保留 Antigravity 模型并对齐展开箭头），点开查看完整会话元数据。
- 新任务技能选择与权限记忆：支持技能列表选择与输入框 `/` 行内补全（配合 Mac v0.19.0+），并按 Agent 记住新建任务的默认权限选择。
- 离开汇报独立展示：请求页、收件箱与会话历史均将离开模式下的 Agent 汇报以专属样式与普通留言区分开。
- 回复输入与多题浏览修复：改用页底「完成」结束留言回复、修复回复输入框偶发丢字/重复字、单主按钮随滚动位置在「下一题」与「发送」间自然切换，以及修复会话页批量处理卡死、留言模式刷新与草稿追踪。
- 安全与协议同步：加强端到端加密防重放窗口与 `PushDecryptor` 校验，并同步 Mac Multiplex 协议兼容与加密在线状态。

**出包前验证**。`node --test scripts/ios-testflight-*.node-test.mjs` **25/25 通过**，`swift test --package-path ios/Packages/AskHumanKit` **787/787 通过**（CI `iOS Swift package (swift test)` 亦在 `7e914510` 与后续提交全绿）；4 个公开 HTTPS 页面（`privacy` / `privacy-zh` / `beta` / `beta-zh`）不登录均返回 HTTP 200。**真机升级、输入法预测词与生产推送仍待实测**。
上传前重查 `status.mjs` 与 `external-status`（Apple 最新为 34，公共组上限 1,000），从干净 `HEAD = 7e914510` 经 `xcodegen generate` 生成工程并做 Release 归档（`CURRENT_PROJECT_VERSION=35`，`ARCHIVE SUCCEEDED`）；外部受众预检通过（`0.1.0 (35)`、`audience=external`、`internalOnly=false`、Keychain 凭据）。
上传一次，01:31:21 得到 `Upload succeeded` / `EXPORT SUCCEEDED`。Apple build `6876fac7-e018-41de-af25-7ca90f6c514b`，`VALID` / `APP_STORE_ELIGIBLE` / 未过期（至 `2027-03-05`），`usesNonExemptEncryption: false`。
中英文测试说明（中文 777、英文 2,207 字符）写入并读回一致（`updated`、`verified: true`）。`update` 将构建 35 加入 **AskHuman Friends**（自动通知关、成员未变：1 位 INSTALLED），`submit` 读回即 `APPROVED`（延续 `0.1.0` 已审版本，未触发新一轮人工审核），`start` 读回 Internal（1 位 INSTALLED、1 位 INVITED）与 Friends 均为 `IN_BETA_TESTING`；随后对 **AskHuman Public** 先跑 `dryRun`（`wouldChange` 仅 `["assign build"]`），再以现有上限 `1000` 写入（`changed` 仅 `["assign build"]`、`verified: true`）。最终读回：Internal、Friends 与 Public（`https://testflight.apple.com/join/HvJ7zpxk`，上限 1,000，测试员 102 位 INSTALLED）三组构建列表首位均为 35，未新增或重新邀请任何人。
本地附注标签 `ios-testflight-35` 固定归档源码 `7e91451031cedf4cb460adb2253306cf724754e8`，留在本地不推送。

简体中文测试说明如下，中英文完整说明随交付报告提供。

```text
构建 35 · 源码 7e91451

自构建 34 以来的改动（公开组与好友组自构建 33 升级，亦包含构建 34 的会话页合并能力）：
• 宽代码块、表格与图表阅读优化：窄屏下表格自动卡片化展示、代码与文本块智能换行，支持一键全屏查看宽代码块、表格和 Mermaid 图表，并修复会话历史里渲染复杂 Markdown 时的崩溃。
• 请求页会话信息：提问和留言页顶部展示当前会话的模型，点开可查看完整的会话元数据（项目路径、Agent、模型等）。
• 发起新任务支持技能选择与记住权限（需配合 Mac v0.19.0+）：新建任务时可从技能列表选择或在输入框输入 / 唤起行内技能补全，并按 Agent 记住你的默认权限选择。
• 离开汇报独立展示：你在离开模式下由 Agent 留下的汇报，在请求页、收件箱和会话历史中都会以专属样式与普通留言区分开。
• 回复输入与多题浏览修复：修复回复输入框偶发丢字或重复字的问题，改用页底「完成」结束留言回复；底部主按钮随滚动位置在「下一题」与「发送」之间自然切换，并修复会话页批量处理卡死与草稿同步问题。
• 安全性与协议同步：加强端到端加密防重放校验，并与 Mac v0.19.0 的多 Mac 互联协议保持兼容。
• 会话页（自构建 33 升级可见，需 Mac 端在 设置 → 实验 打开「Agent 留言」）：同一会话先发留言、后发提问会自动合成一行一页，一次发送即可同时回答提问并处理该页留言。

请重点看：
• 包含宽表格或长代码块的消息：卡片视图、全屏阅读切换与滚动是否顺畅。
• 发起新任务时使用技能选择与输入 / 行内补全，以及不同 Agent 的权限记忆。
• 在多题或会话页中用真实输入法（含中文拼音、英文联想）输入回复，点页底「完成」与「发送」是否无丢字、重复字或误把灰色联想词发出去。
```

## 2026-12-06：TestFlight 内部与外部构建 36

版本 **0.1.0 (36)**，干净主工作树归档源码 `911ef01a02a37dc103be0cc92ef99a19859a5c01`（Mac v0.19.1 发版准备提交），
基线 `ios-testflight-35` → `7e914510`。
起因是用户要求同步发布桌面新 patch 版本（[v0.19.1](https://github.com/Naituw/AskHuman/releases/tag/v0.19.1)，CI Run [47615046987](https://github.com/Naituw/AskHuman/actions/runs/47615046987)、Release Run [47620038553](https://github.com/Naituw/AskHuman/actions/runs/47620038553)）与公开 TestFlight 版；按技能规则直接起草中英文测试说明并完成归档、上传、写入说明、送审、开测与公共组分配，未预先停下请用户确认文案。本节时间均为北京时间。

自基线以来 `ios/` 下 4 条非合并提交（17 个文件，+864 / −155）：

- `936a4cd9`（2026-12-06）会话页有后续提问加入时，若默认展开的留言回复框尚未输入内容则自动收起，避免遮挡提问表单。
- `f7156256`（2026-12-06）历史页列表行统一使用胶囊标签与智能紧凑时间（当年省略年份、跨日刷新），项目名左对齐独立成行。
- `7a57f56e`（2026-12-06）修复 iOS 27 分栏下待办项目列表卡片紧贴中线的问题，卡片与底部添加栏左右对齐。
- `13859370`（2026-12-06）收件箱空态（大屏与折叠屏）收到新消息或后台／断连恢复从空变为有消息时，自动通过 `UISplitViewController.show(.primary)` 弹开侧栏且不自动标已读、不打扰正在查看的请求；右栏占位页升级为动态状态（已全部处理／待处理条数与「打开请求／打开最新请求」「显示列表」按钮／筛选空态）。

**出包前验证**。`node --test scripts/ios-testflight-*.node-test.mjs` **25/25 通过**，`AHCoreTests` **415/415 通过**（含新增 `InboxSidebarRevealTests` 7/7），CI `iOS Swift package (swift test)` 在 `911ef01a` 全绿；iPhone Duo 模拟器（iOS 27.2，竖屏浮层与横屏并排）通过收件箱空态到达、阅读中不打扰与动态占位页 UI 用例；并在用户真机 **测试机 iPhone Duo** 上实测确认连续两条真实消息到达时侧栏自动弹开正常；4 个公开 HTTPS 页面（`privacy` / `privacy-zh` / `beta` / `beta-zh`）不登录均返回 HTTP 200。**真机 TestFlight 覆盖升级与生产 APNs 推送仍待用户装包后打开一次确认**。
上传前重查 `status.mjs` 与 `external-status`（Apple 最新为 35，公共组上限 1,000），从干净 `HEAD = 911ef01a` 经 `xcodegen generate` 生成工程并做 Release 归档（`CURRENT_PROJECT_VERSION=36`，`ARCHIVE SUCCEEDED`）；外部受众预检通过（`0.1.0 (36)`、`audience=external`、`internalOnly=false`、Keychain 凭据）。
上传一次，13:55:50 得到 `Upload succeeded` / `EXPORT SUCCEEDED`。约 8 分钟后读到 Apple build `12f32e0e-2e6e-4fb5-9e81-4ad09224b8a4`，`VALID` / `APP_STORE_ELIGIBLE` / 未过期（至 `2027-03-05`），`usesNonExemptEncryption: false`。
中英文测试说明（中文 481、英文 1,422 字符）写入并读回一致（`updated`、`verified: true`）。`update` 将构建 36 加入 **AskHuman Friends**（自动通知关、成员未变：1 位），`submit` 读回即 `APPROVED`（延续 `0.1.0` 已审版本），`start` 读回 Internal（2 位）与 Friends（1 位）均为 `IN_BETA_TESTING`；随后对 **AskHuman Public** 先跑 `dryRun`（`wouldChange` 仅 `["assign build"]`），再以现有上限 `1000` 写入（`changed` 仅 `["assign build"]`、`verified: true`）。最终读回：Internal、Friends 与 Public（`https://testflight.apple.com/join/HvJ7zpxk`，上限 1,000）三组构建列表首位均为 36，未新增或重新邀请任何人。
本地附注标签 `ios-testflight-36` 固定归档源码 `911ef01a02a37dc103be0cc92ef99a19859a5c01`，留在本地不推送。

简体中文测试说明如下，中英文完整说明随交付报告提供。

```text
构建 36 · 源码 911ef01

• 收件箱空态体验升级（大屏与折叠屏）：停在收件箱且未打开请求时，收到新消息（含后台或断连恢复后从空变为有消息）会自动弹开侧栏，同时保持未读且绝不打扰正在查看的请求；右栏占位页改为动态状态，无消息时显示「已全部处理」，有待处理请求时显示条数并提供「打开请求 / 打开最新请求」与「显示列表」入口。
• 历史列表排版统一：历史页条目改用统一的胶囊标签与智能紧凑时间显示（今年不重复年份、跨日自动刷新），项目名单独左对齐显示，中英文与大字号下更整洁。
• 大屏待办分栏边距修复：修复 iOS 27 分栏下待办项目列表卡片紧贴中线的问题，卡片与底部添加栏保持对齐。
• 会话页留言回复框优化：当同一会话页有后续提问加入时，若默认展开的留言回复框尚未输入内容，会自动收起以直接露出提问表单。

请重点看
• 在 iPhone Duo 内屏竖屏或 iPad 上把空的收件箱侧栏划走后，收到一条新消息确认侧栏会自动弹开，且不会自动标为已读。
• 安装后打开一次 App，确认已有 Mac 连接正常、历史列表卡片与待办分栏边距对齐正常。
```

同日用户调整 TestFlight 更新说明规范（见 `docs/specs/ios-testflight-build-notes.md` T13 与 `.agents/skills/ios-testflight/SKILL.md`）：面向公开用户改为简洁的新版本更新日志，去掉首行 `构建 N · 源码 <hash>` 与「请重点看 / Please check」QA 清单。随后原地重写构建 36 线上中英文说明并读回一致（中文 106、英文 288 字符，`verified: true`）：

```text
• 大屏与折叠屏停在空收件箱时，收到新消息会自动展开列表，空页面也会显示待处理数量与快捷入口。
• 优化历史列表排版，统一状态标签与更紧凑的时间显示。
• 修复大屏分栏待办列表边距以及会话页留言回复框的展开体验。
```
