# 在 AskHuman iOS 里预览 Mac 上的开发服务

2026-12-13 至 2026-12-14 · [待办 #3](askhuman://todo/dc3064a0-5be8-4664-bb9f-5a534926676c) · 已在独立工作树的 feat/ios-localhost-preview 分支实现并用隔离实例测试。已决定不增加新的中继或服务依赖。直连失败时附件沿用 broker，网页由用户在本次预览中单独授权。

## 已确认的体验

- 第一版从消息里的 localhost 链接进入。确认页显示消息来自哪台 Mac、要访问的地址和端口。用户点开后留在 AskHuman 内浏览，关闭后回到原消息。暂不添加端口输入框或自动列出服务。
- 保留路径、查询参数和锚点。相对资源、表单、Cookie、接口请求和 WebSocket 热更新需要正常工作。普通外链保留现有行为。
- 设备间可能已经通过 Surge 组网。普通用户也要能用，不能要求安装 Surge、Rex 或另一个 VPN。优先直连，Rex 仅作备选。
- 后续决策中，用户已有 broker 的配置负担，不再添加新的服务依赖。排除新增中继，包括由项目统一接入的免费或付费中继。保留已有配对、系统网络能力与现有 broker，不引入 Iroh 或 WebRTC SDK。
- 已确认把直连作为同一台已配对 Mac 的共用能力，覆盖附件下载、回复附件上传和 localhost。普通提问、推送、同步保持现有路径。直连失败时附件仍可经 broker 收发。大 HTML 附件压缩和跨版本复用已单列[待办](askhuman://todo/d2c58f5c-1c1c-48fa-b5f7-bbedf09bfd3a)，本轮先实现直连和网页转发。
- 用户需要在外网调试正在运行的应用、接口和热更新。网页直连失败后可以主动选用已配置的 broker。每次预览单独确认，顶部只显示累计用量，不设硬上限。关闭后授权失效。
- 先允许当前链接中的端口。若页面访问同一 Mac 的另一回环端口，先询问用户，仅对当前预览有效。第一版不增加私网地址设置，自动尝试 Mac 提供的地址。

## 2026-12-27 升级：通用全流量直连通道（Phase 1）

在基于 `main`（`e0115cc7`）重整 `feat/ios-localhost-preview` 后，将直连能力从“仅附件/网页分块”升级为与后续独立「直连模式（免 Broker）」共用的通用全流量加密直连通道：

- **全流量承载与边界**：直连建立后，除 `presence`、推送投递链路、`hello`/`hello.ack`、`direct.request`/`direct.offer`、`unpaired` 与用户按次授权走 broker 的 `preview.data` 外，其余所有上下行业务信封（提问、回答、批量留言、Watch、会话历史、待办、附件、直连网页流等）均经加密 TCP 直连传输，绕过 MQTT 令牌桶且完全不计入 broker 流量账本与 `AssetPart`。大 HTML 附件在直连下改走原始文件分块（`asset.get`/`asset.chunk`），仅走 broker 时启用内容块差异压缩（`asset.html.get`），并在直连建起后同步切换在途下载。
- **双栈单端口与竞速**：Mac 侧单端口双栈监听 `[::]:0`（`IPV6_V6ONLY = 0`，回退 `0.0.0.0:0`），候选地址覆盖 IPv4 私网、链路本地、CGNAT（`100.64.0.0/10`）及 IPv6 ULA（`fc00::/7`）；iOS 侧校验允许地址并并发竞速，双向 16 字节 AEAD 证明握手。
- **优先队列、心跳与快速回切**：Mac 侧 `DirectSender` 使用三级有界优先队列（`high` 256 / `bulk` 256 / `stream` 16，`biased` 抢占），消除原 16 帧静默溢出到 broker 的问题；iOS 侧 `DirectSocket` 使用两级串行写队列（`high` / `bulk`）。长度 `0x0000_0000` 作为零开销传输心跳（写空闲 10 秒发送，分片读空闲 25 秒超时与写卡死看门狗）。`preview.data` 依赖认证 `page.id` 与单调序号防重放（兼容 broker QoS 1 重复投递），避免耗尽 8,192 条会话去重表。
- **自动建连、状态可见与确定性恢复**：前台完成 `inbox.snapshot` 同步、切回前台或系统网络路径变化后自动后台试连；断线或切网时通过带链接 ID 的 `direct.request`（`close: true`）先通知 Mac 拆除旧链接，再统一恢复在途拉取、提交重放与状态流同步，且按 `sessionSeq` 防止会话重置后的误回发。`MacDetailScreen` 在线时展示「直连 / 经 Broker」，`AppStore.diagnosticSummary()` 与 `channel ios status --json`（`PhoneView.direct`）同步暴露实况。
- **验证结果**：三轮独立高档位评审收口后，Rust `ios::` 全量 754 项单测与 `cargo clippy --all-targets -- -D warnings` 均通过；AskHumanKit SwiftPM 完整测试套件（含真 TCP 单测与 887 项 `AHAppTests`）、仓库不变量、公开卫生及 3/3 本地化校验全通；真 Mac 守护进程 + 本地 Broker E2E 通过 `BinaryTransportE2ETests`（3/3，直连附件计费 0 字节）、`LocalPreviewE2ETests`（1/1）、`TrafficReductionE2ETests`（2/2）、`E2ETests`（19/19）、`SessionHistoryE2ETests`（5/5）、`TodoE2ETests`（10/10）；iOS 18.5 模拟器通过 `SimulatorLiveTests/testLocalPreviewFromMessage`。

## 2026-12-27 升级：独立「直连模式（免 Broker）」（Phase 2）

在 Phase 1 通用全流量直连底座之上，新增面向局域网及自有私网（Tailscale / Surge / WireGuard / 公司内网）用户的独立「直连模式（免 Broker）」选项，彻底免除 MQTT Broker 账号与 ACL 配置：

- **单机 5 选 1 互斥与多机混合共存**：桌面端 iOS 通道提供与 EMQX / Flespi / Cloudflare / 自定义并列的第 5 个选项「直连模式（免 Broker）」。选择前 4 项（Broker 模式）继续自带 Phase 1 自动全流量直连加速与蜂窝网无缝回落；选择直连模式则跳过 Broker 连接与相关账本/多 Mac 互联面板，保留已有 Broker 凭据不清空以便随时切回。iOS 端在 `PairingRecord` 增量保存可选 `direct: DirectEndpoint?` 及按 Mac 独立的 `relayUrl`，支持直连 Mac 与 Broker Mac 同时在线，且在零 Broker Mac 时独立工作并正常向推送中继注册通知。
- **常驻双栈监听、Bonjour 发现与固定地址**：Mac 侧直连模式通过 `NullBrokerTransport` 启动常驻双栈监听（默认 TCP 端口 `48791`，可自定义，占用时自动顺序回退 `+1..+16` 或临时端口），经 macOS 原生 `DNSServiceRegister` FFI 广播 `_askhuman._tcp.`（以不透明 `mac_id` 作为服务实例名，TXT `id=<macId>&v=1`，零新增 Rust crate 依赖），并支持用户选填固定域名或非回环 IP（如 `.ts.net` / `.sgponte`）。iOS 侧以原生 `NWBrowser`（`NSBonjourServices: ["_askhuman._tcp"]`）配合固定域名与缓存私网 IP 并发竞速，并在同轮内跳过未通过首帧认证的无效端点。
- **首帧认证直连配对与重连**：`ahpair1.` 增量扩展可选字段 `dm`、`dh`、`dp`、`df`（`u = "direct"`，`h/pw` 为空，`r` 保留 Push Relay 地址）。新入站 TCP 连接须在首帧提交可认证的 `pair.request`（票据密钥）或 `hello`（已配对设备密钥）；配对通过后在同一条连接完成 `pair.pending` → `pair.accept` → `pair.done` 并原地升级为常驻直连会话，断线或拒绝立即失效该票据；重配对期间对新密钥进行暂存与回滚保护，避免打断既有连接或丢失备注/图标。重连时 `hello` 携带 `foreground` 标记，`hello.ack` 增量刷新最新候选地址、端口与固定域名，并按 Mac 隔离后台附件导出保活。
- **验证结果**：三轮独立高档位评审（零 Blocker）及收口修复后，通过全部自动化与实机/模拟器回归：
  - **Rust**：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings` 零警告；`ios::` 772 项（含新增 `tests_direct` 16 项与 `bonjour` 单测，1 项忽略；另有 2 项主干 `40a4cf2e` 既有 `tokio::select!` 顺序竞态测试在未改动的 `main` `e0115cc7` 独立复现）、`config::tests::ios` 2/2、`cli::ios_cmd::tests` 13/13 全部通过。
  - **iOS SwiftPM & App**：`AskHumanKit` 完整测试套件（含新增 `DirectModeTests` 17 项、`PairingTests` 11 项、`PushTests` 16 项与 887 项 `AHAppTests`，总计 1,500+ 项）零失败；`xcodegen` + `xcodebuild build-for-testing` 与 iOS 18.5 模拟器 `SimulatorLiveTests/testLocalPreviewFromMessage` 通过。
  - **真 Mac 守护进程 E2E**：新增 `DirectModeE2ETests` 2/2（零 Broker 独立直连配对、问答、1 MB `localhost` 预览 `usage=0`、前后台断线重连与 Mac 侧撤销解绑；以及 Broker Mac + 直连 Mac 双真守护进程同时配对并发问答）、`BinaryTransportE2ETests` 3/3、`LocalPreviewE2ETests` 1/1、`TrafficReductionE2ETests` 2/2、`E2ETests` 19/19 全部通过。
  - **桌面前端与仓库规范**：桌面 Vitest 6 个测试文件 322/322、`vue-tsc` 新增代码零类型错误、仓库不变量、公开卫生与 `ios-catalog.node-test.mjs` 3/3 全部通过。

- **真机 iOS 27.3.1 本地预览代理绕过修复**：真机实测发现，不同于模拟器，物理 iOS 的 `Network.framework` / `CFNetwork` 会对裸主机名 `localhost` 及数字回环地址做硬绕过（无论 HTTP/HTTPS、HTTP CONNECT/SOCKS5 或 `URLSession`/`WKWebView` 均不走 `WKWebsiteDataStore.proxyConfigurations`），但 RFC 6761 `.localhost` 子域名可正常命中带 `Basic` 认证的 HTTP CONNECT 代理。现已将 `LocalPreviewTarget` 规范化目标主机更新为 `mac.localhost`（保留原端口、路径、查询参数、锚点与 W3C Secure Context），`LocalWebProxy` 与 `AHSetPreviewProxy` 同步收紧为仅匹配 `mac.localhost`，在 `ios/project.yml` 仅针对 `localhost` 子域名添加窄范围 ATS 例外（`NSExceptionDomains -> localhost -> NSIncludesSubdomains: true, NSExceptionAllowsInsecureHTTPLoads: true`，不放宽任何公网安全策略），并在 `WKContentRuleList` 一并拦截裸 `localhost` 子资源防误连手机回环。物理真机（iOS 27.3.1）实测通过标准 `localhost` 入口、数字回环 `127.0.0.1` 入口、同端口 POST API + Cookie 保持、跨端口 API 二次授权与 1 MiB 加密直连吞吐，同时通过 `LocalPreviewTests`（4/4）与 iOS 18.5 模拟器 `SimulatorLiveTests/testLocalPreviewFromMessage`。

## 2026-12-14 实现与验收

本次验收使用安装到独立工作树的 AskHuman v0.20.1。在临时目录复制并逐字节比对安装程序，使用独立的测试主目录、本机 Aedes broker 和测试服务。没有向日常 broker 发送测试内容，未改动真机。下文的流量对照、性能数字和 Iroh 实验是选型时的原型记录。

| 场景 | 观察到的结果 |
| --- | --- |
| 从消息点开开发网页 | iOS 18.5 模拟器展示来源 Mac、原始数字地址和端口。页面收到原路径、查询参数和锚点。关闭后回到原消息，继续提交回答。 |
| 跨端口 API | 同时向另一端口发送两次请求，弹出一次授权，两次都收到响应。代理单测还覆盖凭据不符、非 localhost 和拒绝访问，三种情况都没有把请求送到 Mac。 |
| Vite 开发服务 | 在相同的模拟器和安装版 Mac 上，用临时测试站点替换静态页面。两次跨端口请求后，POST 触发模块修改，WebSocket 收到更新，直连时页面从 v1 变为 v2。页面实例、Cookie 和 API 结果保留。指向数字回环地址的绝对子请求未到达测试服务。 |
| Vite 经 broker 转发 | 在隔离的 iOS 测试副本中将可用直连地址置空，模拟没有可达路线。确认界面先显示重试与本次通过 broker 打开。主动选择后才开始传输。首屏约 455 KB，两次 API 调用及模块从 v2 更新到 v3 后约 467 KB。Cookie 和页面状态保留，Mac 账本确认收到关闭命令。这是本机测试样本，不代表实际公网流量。 |
| 直连与按次授权的 broker | 同一测试服务返回 1,050,001 字节正文。两条路径收到的完整 HTTP 响应均与原件一致。直连没有累计网页用量，broker 路径累计双向估算。关闭后再发送会失败。 |
| 双向附件 | 下载 600,000 字节、上传 400,000 字节，直连和 broker 均逐字节一致。直连的 broker 账本中两种附件分块都为零。已有整文件缓存直接复用。 |
| 传到一半断线 | 下载和上传各用 2,050,003 字节的样本，在收到首段进度后中断各自的直连，后续分块经 broker 送达，最终文件逐字节一致。 |
| 暂无直连、网络切换与旧版 | 受控时钟测试覆盖握手超时、切换网络后重新尝试、网页未经确认不发送转发命令、对旧版 Mac 不发送新命令。Mac 测试覆盖错误会话、反向证明、直连缺失和迟到的关闭消息。 |

### 回归结果

首次完整回归基于本地 7cff51c6。为避免夹带尚未推送的其他工作，独立分支只在远端 main 的 7c9d0d01 上叠加本功能。换基线后已重装 Mac 程序，重建 iOS 模拟器 App，复测协议、代理、附件上传下载、断线续传以及两种网页传输。远端基线有 868 条本地化条目，校验通过。

- Rust 的 iOS 模块通过 657 项，忽略 1 项。Swift 包测试通过 1,542 项 XCTest 及 2 项 Swift Testing 用例。普通包测试按默认配置跳过 88 项需要外部运行环境的用例。
- 用安装包和本机 broker 单独跑了 10 项传输端到端用例，全部通过。安装版 Mac 和模拟器 App 还跑通了从消息打开到提交回答的 UI 流程。上述两轮 Vite 验证为单独的临时站点实验。未在生产代码中保留强制走 broker 的开关。
- 协议样本同时覆盖 Swift 和 Rust。新增消息已纳入流量明细的类型表。模拟器确认了网页开始和结束记录，直连时 broker 的网页数据帧为零，手动选择 broker 时大于零。
- 仓库约束检查、874 条本地化校验和空白检查通过。桌面前端套件有一项现存失败，在未经修改的基线 7cff51c6 独立复现。NewTaskForm.skills.test.ts 第 405 行期望独立的待办字段，当前桌面逻辑将其作为链接写进任务文本。本次没有修改该表单。

### 连接、授权和用量

- 新能力由配对 Mac 的 `localTransfer` 和已有二进制传输能力共同协商。旧版继续用现有的附件路径。来源取消息绑定的 Mac，找不到来源时不猜测。
- 手机先发加密的 `direct.request`，Mac 用 `direct.offer` 提供候选地址、随机端口和一次性密钥。Mac 端收集可用的私有、链路本地和共享 IPv4 地址。手机并发连接，双方以本次 ID 和不同方向的验证值握手。Mac 监听窗口最多 6 秒，成功后收起监听。手机等待直连最多 3 秒。附件复用同一条已建立的连接，网络变化、新会话或用户重新打开预览时可重新尝试。
- 直连套接字只承载现有配对密钥保护的二进制帧，含长度前缀。提问、同步、通知、附件请求与确认继续用现有通道。附件缓存和断点处理沿用原有流程，直连不可用时自动走 broker。
- 网页由 `preview.start`、`preview.ready`、`preview.data` 和 `preview.end` 管理。每次预览绑定唯一 ID、来源设备及用户选择的传输方式。帧按方向独立计序，按可用数据将多条连接合并为不超过 192 KiB 的批次。broker 路径使用已有速率限制，每次排入一个网页批次，给普通消息留出发送机会。网页断线后用户手动重新打开，应用不会自动重放表单。
- WebKit 使用独立非持久化数据存储和仅绑定手机回环地址的临时认证 CONNECT 代理。每条流记录包含网络字节序的流编号（4 字节）、打开端口（2 字节）、长度（4 字节）和数据。端口为 0 表示已存在的连接，此时空数据表示关闭。Mac 只连接固定的 IPv4 或 IPv6 回环地址。端口选择在手机本次预览内生效，关闭后释放网页连接、凭据和授权。共用附件直连可以继续使用。
- 估算值为网页数据帧密文收发量合计乘二，包含从手机到 broker 与 broker 到对端的两段。未计 MQTT 头、重传和预览控制消息。只显示用量，不设额度硬上限。日常账本仍由原有链路独立计数。

### 已知边界

- 数字回环地址作为入口时规范到 localhost，保留端口。WebKit 会绕过数字回环地址的代理，预览为此拦截绝对数字回环子资源。开发项目应使用相对地址或明确的 localhost。依赖原始数字 Host 的站点可能需要调整。HTTPS 保持系统证书校验。
- 当前直连以 Mac 提供的 IPv4 地址可达为前提，无法保证仅靠私网设备名或纯 IPv6 网络可用。局域网权限和路由都可能导致直连失败，界面提示检查两者。真实蜂窝网、Surge 私网、真机切网与生产 broker 的成功率尚未测量。文末保留选型时的热更新原型记录。
## 对照实验：附件与经 broker 打开的网页

以会话里的《iOS 收件箱留言对照》为例，原始 4,377,684 B，含 8 张内嵌图片。第一次打开原版，后四次依次在标题前加 V2 至 V5。Duo iOS 27.1 模拟器通过本机带认证的 CONNECT 代理访问临时 HTTP 服务。7 组各 5 次导航，35 次均核对了 8 张图全部加载。下表对 HTTP 响应体或附件内容求和再乘二，假设不额外转码。没有发送到真实 broker，不含报头、请求、加密、WebSocket、重传和日常消息。

| 五次各看一版，图片不变 | 合计约计 broker 流量 | 原因 |
| --- | ---: | --- |
| 当前 HTML 附件 | 43.78 MB | 不同版本的文件哈希不同，五次完整下载 |
| 同一份自包含 HTML 经网页传输，不压缩 | 43.78 MB | 五份 HTML 都带上全部图片 |
| 同一份自包含 HTML 经网页传输，gzip | 30.03 MB | 图片的 Base64 文本可压缩，每次仍要发送 |
| 图片按内容单独命名，网页 gzip，每次换缓存或禁止缓存 | 32.82 MB | 五次合计请求 40 张图 |
| 同样拆图，保留同一浏览器缓存 | 6.58 MB | 首屏约 3.28 MB，后四版各 1,949 B。图片累计只取 8 次 |
| 独立附件压缩与跨版本复用的离线试验 | 6.16 MB | 约 16 KiB 目标内容块，清单每块计 36 B，其余只发新块。每版重建后逐字节一致 |

同一份原件重复打开五次，手机已有整文件缓存时只需首次下载，合计约 8.76 MB。实验中单文件网页的 5 次同址导航即便带 ETag 和 no-cache 也没有命中 304，不能假设所有浏览器或开发服务器都会重用主文档。浏览器缓存应隔离到来源 Mac 与服务，不能为省流量而混用登录态。真实跨网的请求、热更新、开发服务轮询和接口返回还会另计。与静态附件相比，实时预览的独特价值是持续交互、联调和增量热更新。

## 不新增服务的方案

**Mac 和手机之间已有网络路径就直接传，已有 broker 负责交换连接信息。** Mac 在用户打开预览后为指定设备临时提供经过认证的连接入口，连接内部只通往本次确认的开发服务。保持调试服务器原来的回环监听，避免直接把开发端口暴露给整个局域网。iOS 用系统 Network 框架，Mac 用现有 Tokio。配对认证、加密和临时会话密钥可沿用项目已有能力，见 [crypto.rs](../../src-tauri/src/ios/crypto.rs)。不改系统最低版本。

用已配对的 Mac 提供的候选地址做实际加密握手，以成功建立连接作为可用依据。已有 Surge 私网是否可用取决于候选地址是否能到达，不能保证自动发现仅靠用户自定义设备名可达的 Ponte。不要仅凭同名主机、SSID 或 IP 地址就信任对端。直连的网页字节不进入 broker 账本。

蜂窝网络和办公网络之间没有可达路径时，无法保证直接连通。经本次明确授权，用既有端到端加密的 MQTT 通道转发网页。打开前说明流量影响，页面可见累计估算，不设硬上限。消息优先。既有二进制信封和流量统计可以复用，仍需给实时流处理连接标识、顺序、去重、背压和断连清理。现有附件按需拉取，不能直接代替长连接。没有授权就显示连接失败。

## 已比较的路线

下表保留选型依据。Iroh、WebRTC 和新增中继的原型与报价只作调研记录，已从本轮实施选项中排除。

| 路径 | 能解决什么 | 取舍 |
| --- | --- | --- |
| Surge Ponte | 现有用户可借助私网访问仅监听回环地址的服务 | [官方指南](https://kb.nssurge.com/surge-knowledge-base/guidelines/ponte)说明设备名加 `.sgponte` 在远端解析到 127.0.0.1。宜作为可选的连接目标，直接换网页域名会影响 Host、Cookie 和热更新。不能假设每台设备都有 Ponte，也不能假设它能承载任意 UDP 打洞。 |
| Rex | 由 Rex iOS 的内置浏览器消费 Mac 上的端口转发 | 已核对 Mac CLI 1.0.1 与 Duo 客户端 1.0.2（2376）。[iOS 更新说明](https://www.superlogical.com/rex/changelog?platform=ios)要求打开 Remote Control、连接相应主机并让 Rex 在前台。[CLI 的 forward open](https://www.superlogical.com/rex/docs/reference/cli)监听在执行命令的一端。在 Mac 执行不会自动给 AskHuman iOS 创建端口。未找到把 Rex 隧道交给另一款前台 App 的公开接口。 |
| Iroh | 加密、多路双向流、直连和中继切换，匹配开发服务的多条并发连接 | 已验证本机 Swift 调用、并发流和 Vite 热更新。要解决系统最低版本、Rust 编译器版本、国内网络表现与中继成本。 |
| WebRTC DataChannel | ICE 尝试直连，TURN 提供跨网后备 | [WebRTC 连接过程](https://webrtc.org/getting-started/peer-connections)可复用现有信令。要自行处理字节流分帧、背压、并发连接及中继票据。没有做同条件真机速度测试。 |
| MQTT 全量转发 | 沿用用户已有连接，可覆盖部分严格网络 | 同占提问和附件的配额，对大资源和持续传输代价高。用户已选择在网页直连失败后提供本次授权的选项。 |

## 经现有 broker 转发的性能实验

使用 iOS 18.5 模拟器 WKWebView、临时认证代理、Vite 8.1.4、本地 Aedes MQTT broker 和项目 broker-probe 的两个 MQTT 3.1.1 客户端。转发原型使用 QoS 1、ChaCha20-Poly1305、每端持续每秒 6 条且允许突发 10 条，按 [Mac](../../src-tauri/src/ios/wire.rs) 和 [手机](../../ios/Packages/AskHumanKit/Sources/AHProtocol/Wire.swift) 的现有限速对照。批量发送时将等候中的网页字节合并为不超过 192 KiB 的负载。消息入站后人为加入每方向 30 或 90 毫秒延迟。未限制带宽，未注入丢包。

| 实验 | 页面入口脚本运行 | 修改单个模块后显示 | 5 次串行 API | 4 MiB 文件 |
| --- | ---: | ---: | ---: | ---: |
| 本机回环对照，小页面，2 轮 | 29–80 ms | 87–138 ms | 8–25 ms | 8–12 ms |
| 经 broker，额外往返 60 ms，小页面，4 轮 | 215–221 ms | 163–254 ms | 333–350 ms | 4.90–5.16 s |
| 经 broker，额外往返 180 ms，小页面，3 轮 | 605–622 ms | 306–430 ms | 934–939 ms | 3.86–3.99 s |
| 经 broker，额外往返 60 ms，加 60 个模块，1 轮 | 1.75 s | 200 ms | 835 ms | 5.17 s |
| 经 broker，额外往返 180 ms，加 60 个模块，1 轮 | 3.73 s | 420 ms | 935 ms | 5.06 s |

- 表中 broker 组启用合并和小消息优先。把本机回环与其他对照组计入在内共 15 轮。每轮均验证页面实例不变、热更新内容生效、5 个接口响应正确和 4 MiB 文件 SHA-256 一致。页面时间从 WebKit 导航到入口脚本执行，未包含寻找 Mac、握手、用户确认。文件在串行 API 后立即发起，较长往返期间令牌恢复更充分，不能据此推断高延迟传文件更快。
- 普通消息排队对照用 60 ms 额外往返。开始发送文件 100 ms 后向同一队列加入一个小测试包，测入队到对端收到。逐块排队约 11.03 s，合并网页数据但仍按先后发送约 4.84 s，合并并让小包优先约 0.10–0.18 s。这里是同通道小包，未测正式提问 UI 或 APNs。正式实现应给交互消息留出发送机会，并按实际消费能力限制积压。
- 这些结果说明热更新和有限的交互可行。大量模块依赖、多轮串行请求、下载、日志推流会影响体验。测试用的是本机原型，回环仅代表开销下界。尚未验证真实 Wi-Fi、蜂窝网络、生产 broker、切网或断线恢复，不能据此给出公网成功率。网页连接断开时应提示用户重新打开，不能自动重发可能写入数据的请求。

## 流量到底有多大

按页面实际传输字节估算，一台 Mac 向一台手机发一份内容，broker 同时收到一份、发出一份。[EMQX Serverless 价目](https://docs.emqx.com/zh/cloud/latest/price/pricing.html)按公网流入和流出合计，月免 1 GB，超出 ¥1.50/GB。[消费限额为 0](https://docs.emqx.com/zh/cloud/latest/faq/deploy.html)时，用尽免费额度会影响正常消息。其他 broker 规则不同，见[项目配置说明](../wiki/ios-broker.md)。

| 单次加载传输量 | 100 次约计 broker 流量 | 只靠 1 GB 免费额度能加载的次数 |
| --- | ---: | ---: |
| 0.5 MB | 0.1 GB | 1,000 |
| 5 MB | 1 GB | 100 |
| 20 MB | 4 GB | 25 |

用十进制 MB/GB，未计 MQTT、加密、请求头、重传、订阅分发和日常消息。要给正常提问留额度，实际可用次数会更低。缓存命中、增量热更新只计新增传输。若日均 20 次、每次 5 MB、每月 30 天，约为 6 GB，按上述价目超额部分约 ¥7.50。核心风险是共享配额耗尽和大传输挤占消息带宽。

- 项目既有实测见提交 `bbe2ed2d` 的 `docs/specs/ios-attachment-traffic.md` 第 326 行。约 2 MB 原图含预览打开一次，两侧合计约 4.4 MB。项目已经支持二进制信封与 192 KiB 附件分块，不应再套两层 Base64 放大估算。见 [envelope.rs](../../src-tauri/src/ios/envelope.rs) 与 [wire.rs](../../src-tauri/src/ios/wire.rs)。
- 本次临时 Vite 页面首屏的 HTML、入口、Vite 客户端、环境模块和示例模块响应体合计约 216.6 KB。修改示例模块后只重新请求约 295 B 的模块，另有 WebSocket 控制消息。两者都未计协议头。这个最小示例不能代表大型开发项目。
- 本机 AskHuman 桌面构建的入口 HTML 和直接引用的 10 个脚本及样式文件，原始共 1,369,037 B，逐个 gzip 后共 353,261 B。单独的 Mermaid 包 gzip 后再加 1,005,301 B。这里是静态产物体积对照，不代表一次开发服务器的实际加载。

### 运营成本与隐私

- [Iroh 价格](https://www.iroh.computer/pricing)与[共享中继说明](https://www.iroh.computer/blog/shared-relays)列出社区网络按负载限速且无可用性承诺。Pro 每月 19 美元，含 100 GB 出站，超出每 GB 0.09 美元，还有并发计费和 5 MB/s 速率限制。社区网络适合评估，不建议直接承诺给所有用户。
- [Cloudflare TURN](https://developers.cloudflare.com/realtime/turn/faq/)与 SFU 每月共享 1,000 GB 免费额度，超出每 GB 0.05 美元。大陆流量接到境外节点。需由[服务端签发短期凭据](https://developers.cloudflare.com/realtime/turn/generate-credentials/)，长期密钥不进入客户端。价目有优势，延迟和可用性需实测。
- 例算 1,000 个用户每人每月打开 100 次、实际每次 5 MB，共 500 GB。若中继实际计费出站占 20%，约 100 GB。按这些假设，Iroh Pro 为基础月费，Cloudflare TURN 在尚有免费额度时流量费为 0。若全部 500 GB 计为中继出站，Iroh Pro 约 55 美元。两者计量口径不同，未计额外服务、重传与并发费用，20% 是场景假设。
- Iroh 用显式传入的短期端点信息，避免默认公共发现。中继可见连接端点、时间和流量，应用内容保持端到端加密。启用哪家中继、谁承担费用和如何限额需明确。现有推送 relay 继续只做推送。

## 从消息到页面

1. 从 [LinkPresenter](../../ios/AskHuman/Views/Markdown/LinkPresenter.swift) 统一处理原生和 WebMarkdown 点击，取当前消息的来源 Mac。没有来源时不猜测。只处理明确的 HTTP(S) 回环地址，含 localhost、127.0.0.1、[::1]。普通网址、附件、待办不变。禁止通过链接的用户名、后缀或其他主机名扩大目标范围。
2. 确认时展示 Mac、原始网址和端口。连接协商只需发送授权目标和临时凭据，查询参数与锚点无需写入信令或日志。手机按预览逐个确认端口并记住决定。Mac 检查配对设备和预览 ID，只向回环地址发起连接。不开放通用网络代理，不把调试服务改绑到局域网或公网。
3. 使用独立、非持久化的 WKWebView 数据存储，避免与正文渲染器共享脚本桥或不同 Mac 共用登录状态。为这一页设置带临时凭据的 HTTP CONNECT 代理，禁止失败后直接回退。拒绝未经授权的目标。连接只在预览期间有效，关闭、取消配对或过期时销毁。
4. 保留 URL 的编码、路径、查询和 fragment。localhost 原端口可借助代理保留。数字地址会绕过系统代理，建议顶层规范到 localhost 后再打开，另行限制绝对数字子请求。若项目依赖原始数字 Host、跨端口 API 或自签 HTTPS，先明确提示限制。不可静默误连手机服务，也不跳过证书验证。
5. 分别提示 Mac 连接失败、旧版不支持和直连不可用。直连失败时提醒检查本地网络权限和路由，服务与证书问题显示 WebKit 返回的错误。用户可主动重连。按 [Apple 本地网络说明](https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy)处理权限。没有自动重试或悄悄切换付费路径。

## 2026-12-13 原型实测

在临时目录使用隔离模拟器和本机示例服务，未改动正式应用、未开启公共发现或第三方中继。以下是两组分开的实验。

| 实验 | 观察与限制 |
| --- | --- |
| Iroh 直连 | Mac 和 iOS 模拟器使用 [Swift SDK v1.2.0](https://github.com/n0-computer/iroh-ffi/blob/v1.2.0/Package.swift)，显式本机地址、临时端点，相互验证身份。Duo 模拟器通过回环监听器和加密双向流连接 Mac Vite，localhost 和 127.0.0.1 均完成原地热更新，页面实例、Cookie、路径、查询和锚点未变。这个实验的本地端口是动态的。首次强制退出重开时，单连接测试服务等待旧连接超时。把各连接独立处理后重开通过。 |
| 浏览器代理 | 另用本机 HTTP CONNECT 验证保留端口，iOS 18.5 和 Duo iOS 27.2 在收到 407 后带凭据连接。Vite 的页面和热更新均经代理，两个模拟器同时从 version6 更新为 version7，页面实例和 Cookie 未变。127.0.0.1 在设置匹配域后仍直接访问本机，IPv6 回环也未到代理。 |
| 旧系统 | WKWebsiteDataStore 的 Swift 代理属性使测试 App 在 18.5 启动时缺少 libswiftWebKit.dylib。改用 WebKit 和 Network 的公开 Objective-C/C 接口后两端通过。遵守[项目 WebKit 约束](../architecture-invariants.md)。 |
| 并发与体积 | Mac 同机 6 条并发流各回传 1 MiB，逐字节一致。iOS arm64 最小程序使用 Osize、去除未使用代码和符号，链接前后 67,624 B 与 11,212,432 B，gzip 增量约 4.95 MB。[WebRTC M159](https://github.com/stasel/WebRTC/releases/tag/159.0.0) 预编译 arm64 动态框架 12,507,624 B，gzip 约 5.78 MB。测量对象不同，只说明体积量级，不等于 App Store 下载增量。 |

**已放弃的 SDK 路线**。官方 Iroh Swift 包最低 iOS 17.5，而项目最低 17.0。近期 [Iroh Rust crate](https://github.com/n0-computer/iroh/blob/main/iroh/Cargo.toml) 需要 Rust 1.91，项目声明 1.89。保留现有工具链。尚未把鉴权代理与 Iroh 合成正式版，尚未测试真实跨 NAT、蜂窝网、中继流量、网络切换、跨端口 API、真实登录或 HTTPS。

**真机验证建议**。同一 Wi-Fi、Surge 私网、关闭私网后的蜂窝网络各测首次打开、断线重开、热更新和关闭释放。记录首屏时间、实际路径和 broker 流量。另测两台 Mac 同端口、证书校验和系统局域网权限被拒的场景。
