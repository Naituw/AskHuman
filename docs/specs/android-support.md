# AskHuman Android 端支持架构设计方案

- 状态：**已定稿**（2026-12-27，经四轮 AskHuman 对齐 + 三轮独立 Codex 架构与规范交叉审查）
- 关联文档：[`../architecture-invariants.md`](../architecture-invariants.md)、[`../wiki/ios-setup.md`](../wiki/ios-setup.md)、[`../wiki/ios-usage.md`](../wiki/ios-usage.md)、[`../wiki/ios-broker.md`](../wiki/ios-broker.md)、[`../wiki/ios-self-hosting.md`](../wiki/ios-self-hosting.md)、[`../message-elements.md`](../message-elements.md)、[`session-marks.md`](session-marks.md)、[`ios-localhost-preview.md`](ios-localhost-preview.md)
- 范围：规划原生 Android 客户端（`android/`）、Mac 网关增量扩展、推送中继多 Provider 升级、桌面端中性化适配、跨端共享 Web 渲染与测试契约，以及 M1–M3 分期落地路线。

---

## 1. 背景与目标

AskHuman 已在 iOS 端建立了完整的移动端体验（约 57.6K 行生产 Swift 代码 + 离线 `WebMarkdown` 渲染套件 + 12 套跨语言测试夹具），允许用户在离开电脑时随时回答 Agent 提问、查看进展、插话、新建任务与管理待办。

本次设计目标是引入 **Android 端一等公民支持**，并围绕以下核心约束做根因级架构设计：

1. **受众与网络现实优先**：以**中国大陆常见国产 ROM（无 GMS 或不挂全局代理）**为主力场景，同时完整兼顾**海外 / GMS 机型**；不依赖需要企业主体与国产应用商店备案的厂商推送通道。
2. **安全与隐私底线不妥协**：端到端加密（E2EE）边界与 iOS 完全一致——MQTT Broker 与推送中继始终只能看到密文与必要路由元数据，绝不为了换取系统通知栏预览而向任何第三方推送服务暴露明文问题内容。
3. **长期与 iOS 完整对齐，分期稳健交付**：不因追求速成采用难以维护的套壳方案；按清晰里程碑（M1 → M2 → M3）先打通日常高频收答与推送闭环，再补齐深度交互与全生态能力。
4. **分发灵活且不自我破坏**：以 **GitHub Releases 直接提供 APK** 为首选分发渠道，同时从第一天起做好结构隔离，保证未来上架 **Google Play** 时不会因政策冲突被迫削弱大陆用户的送达能力，也不会发生商店静默覆盖侧载安装包的事故。
5. **对现有 Mac 与 iOS 生态零破坏**：保持 `wire-v1`、`proto=1`、现有主题、配置键与已配对 iOS 设备的完全向后兼容，且遵守跨语言夹具先行（Rust + Swift + Kotlin 同步通过）不变量。

---

## 2. 已对齐核心决策总表（D1–D16）

| # | 主题 | 已确认结论与核心依据 |
| --- | --- | --- |
| **D1** | 产出节奏 | 先完成本架构设计文档并达成共识，再决定立项与实施；不急于写脚手架。 |
| **D2** | 技术栈 | **原生 Kotlin + Jetpack Compose**，直接复用现有离线 `WebMarkdown` 渲染套件、12 套跨语言 `Fixtures` 及会话标记词表/矢量图标资产。协议与状态机用纯 Kotlin 镜像 iOS 分层，V1 跑通后再按真实维护成本评估是否抽取 Rust 共享协议 crate（UniFFI）。 |
| **D3** | 双端演进关系 | **不替代现有 iOS App**：iOS 继续保持原生 Swift / SwiftUI，Android 独立高质量原生实现，双端共享协议规范、夹具、词表与 Web 渲染资产。 |
| **D4** | UI 风格与系统版本 | 遵循 **Material 3** 设计语言与 Android 原生交互习惯（动态配色、系统返回手势、Edge-to-Edge），对齐 AskHuman 的信息密度与核心交互流；**`minSdk = 29`（Android 10）**，目标 SDK 跟随当年 Play 要求（API 36+）；M1 聚焦手机横竖屏，架构预留折叠屏/平板自适应双栏。 |
| **D5** | 不接国产厂商推送 | 保持个人开源零企业主体/备案门槛，不接入小米/华为/OPPO/vivo/荣耀厂商推送（亦排除第三方闭源聚合推送 SDK），避免明文降级与通道审核限流。 |
| **D6** | 大陆无 GMS 主力送达 | 采用**用户显式启用的 `FOREGROUND_SERVICE_SPECIAL_USE` 常驻单连接 MQTT** + **Mac 网关前后台分离轻量推送协议（`bgMqttPush` + `Hello.deferSync` + `push.deliver`/`push.ack`）**。严禁使用 Android 15 限 6 小时的 `dataSync` 与 Android 16 受配额限制的 WorkManager 保活。 |
| **D7** | 海外 / GMS 主力送达 | 升级现有**腾讯云香港（`ap-hongkong`）`askhuman-relay`** 支持多 Provider（APNs + FCM HTTP v1），采用高优 data-only 加密消息本地解密。保留现有大陆 Mac 无需代理直达香港中继的关键路径；上线前实测香港 SCF 到 Google API 的出网连通性。 |
| **D8** | 根治大陆假可用 FCM | **绝不因拿到 FCM Token 就自动切到纯 FCM**。必须由配对 Mac 发送带随机 `probeNonce` 的纯 FCM 加密测试推送，在后台锁屏下完成真机送达探针验证后方可激活为已验证推送；探针失败则保持或引导使用后台直连 MQTT（`play` 版提供重试或仅前台模式）。 |
| **D9** | UnifiedPush 定位 | 双风味（`direct` / `play`）均内置一等 `DeliveryMode.UNIFIED_PUSH`，采用 **Mac 直连 + RFC 8291 (`aes128gcm`) 外层加密包裹 `ah` 内层密文 + RFC 8030 头**，复用 `D8` 锁屏探针验活；公共中继绝不盲转任意外部 URL，Mac 侧执行 URL + DNS 后置 IP 校验 + 禁 30x 跳转防 SSRF，且不依赖公共中继即可工作。 |
| **D10** | 双构建风味与防覆盖包名 | 使用 Gradle Product Flavors 拆分 **`direct`**（GitHub Releases APK，`com.naituw.humaninloop.android`）与 **`play`**（Google Play AAB，`com.naituw.humaninloop.android.play`）。`play` 版在 Manifest 层剥离常驻 FGS、忽略电池优化与安装未知来源权限（M1 起即纳入 CI 编译与 Manifest 门禁）；**不同 `applicationId` 彻底杜绝 Google Play 静默把侧载 `direct` 版自动更新为无直连保活能力的 `play` 版**，两版共用同一 Firebase 项目与中继白名单。 |
| **D11** | 协议与后端零破坏 | 保持 `wire-v1`、`proto=1`、MQTT 主题、`r="phone"`、内部渠道 ID `ios`、`channels.ios` 配置键、`~/.askhuman/ios/` 路径及 CLI `AskHuman channel ios`（可增 `mobile` 别名）完全兼容；仅以可选增量字段扩展 `platform`、`deviceIcon`、`bgMqttPush`、`deferSync` 与推送注册/探针元数据。 |
| **D12** | 桌面端展示中性化 | 桌面端设置页「多设备互联」、安装引导（TestFlight + Android APK 双入口）、已配对设备列表（显示平台图标与真实送达通道状态）及历史来源文案升级为手机中性表达（中英文同步）。 |
| **D13** | Monorepo 目录布局 | 顶层新建 `android/` 与 `ios/` 并列，**不挪动现有 `ios/Fixtures/` 与 `ios/AskHuman/Resources/WebMarkdown/`**，避免破坏既有 Rust/Swift/Xcode 引用。Gradle 直接消费 `../ios/Fixtures/`；`WebMarkdown` 与 `HtmlAnnotator` 通过统一同步脚本 + `lint-repo-invariants.mjs` 漂移门禁保持双端字节一致。 |
| **D14** | 安全存储与备份边界 | 配对密钥与敏感凭据存放在 Credential-Encrypted 存储 + Android Keystore（AES-256-GCM 封装），全局禁用系统云备份与跨设备数据迁移（`allowBackup="false"` + `dataExtractionRules`）；重启首次解锁（`BOOT_COMPLETED`）后自动恢复直连服务，未解锁前不崩溃、不泄漏密钥。 |
| **D15** | 阶段非目标 | 以下能力明确不纳入本次主线承诺：`ios-localhost-preview`（独立分支推进，后续单独对齐 Android）、HarmonyOS NEXT (5+) 原生后台保活承诺、国产 ROM 厂商推送通道、首期 Rust UniFFI 协议抽离。 |
| **D16** | 三阶段里程碑 | **M1**：核心收答 + 富文本/基础附件 + 后台直连 MQTT 与香港 FCM 推送闭环 + 桌面端增量适配 + `play` 编译/Manifest 门禁；**M2**：Agents 列表/实时观察/插话/新建任务/离开模式 + 划词/HTML/图片附注 + 页内查找 + 内联文件预览；**M3**：待办（含 Mac 代理 iCloud 源）+ 本地/会话历史与标题历史 + 会话标记 + 平板/折叠屏双栏 + UnifiedPush + Google Play 正式上架。 |

---

## 3. Android 客户端总体架构

### 3.1 仓库与 Gradle 多模块分层

顶层新增 `android/` 目录，模块职责镜像 `ios/Packages/AskHumanKit/Sources/`，并将**纯 JVM 存储接口与文件实现**同 **Android Keystore 壳层**解耦，确保除 `android-store` 和 `app` 外全部领域层均可在纯 JVM 上秒级运行全部跨语言夹具与状态机单测：

```text
android/
├── settings.gradle.kts
├── build.gradle.kts
├── gradle/libs.versions.toml
├── core-protocol/          # 纯 JVM：wire-v1 编解码、X25519/HKDF/ChaCha20-Poly1305、
│                           # 信封与二进制帧、raw DEFLATE、能力协商、PreviewLimits、设备图标
├── core-markdown/          # 纯 JVM：PreviewLine、TodoRefs、InlineRefKey、轻量原生 Markdown 降级、
│                           # 链接策略、页内文本匹配辅助
├── core-store-api/         # 纯 JVM：Vault/LocalStore 接口、原子 JSON 文件持久化、
│                           # 内存实现（供单测与 Mock）、PushDecryptor、已解决墓碑
├── core-transport/         # 纯 JVM：MQTT 3.1.1 TLS/WSS 客户端、端口回退、记忆优选传输、
│                           # 有界抖动重连、令牌桶限速、环回测试 broker 适配
├── core-engine/            # 纯 JVM：RemoteBackend 接口、单 Actor 协程 PhoneEngine、
│                           # 多 Mac 会话状态机、分片上传下载、通知协调、SessionMarkVocab
├── core-mock/              # 纯 JVM：内存 MockBackend、样例场景、故障注入与 UI 预览夹具
├── android-store/          # Android Library：Android Keystore (AES-256-GCM) Vault 实现、
│                           # Credential-Encrypted 路径封装
└── app/                    # Android Application：Compose UI、WebView 桥、推送传输
    ├── src/main/           # 共享 UI、导航、WebMarkdown 资产、通用通知处理器
    ├── src/direct/         # GitHub APK：specialUse FGS、电池优化引导、BOOT_COMPLETED 恢复、
    │                       # 国产 ROM 保活向导、GitHub Releases 更新检查、延迟初始化 FCM
    └── src/play/           # Google Play：纯 FCM、无 FGS/电池优化/安装未知来源/开机自启权限
```

模块依赖关系严格单向无环（上层纯 JVM 零 Android Framework 依赖）：

```text
core-protocol (JVM)         独立
core-markdown (JVM)         独立
core-store-api (JVM)        -> core-protocol
core-transport (JVM)        -> core-protocol
core-engine (JVM)           -> core-protocol, core-store-api, core-transport, core-markdown
core-mock (JVM)             -> core-protocol, core-store-api, core-engine
android-store (Android)     -> core-protocol, core-store-api
app (main + direct | play)  -> 全部模块
```

### 3.2 核心依赖与 Android API 29+ 工程避坑

| 领域 | 推荐选型 | 关键理由与 API 29+ 避坑点 |
| --- | --- | --- |
| UI 与状态 | Jetpack Compose + Material 3 + Navigation Compose + Coroutines / Flow | 与 SwiftUI + `@Observable` 心智同构；`RemoteBackend` 暴露合并态 `StateFlow<EngineState>` 与离散事件 `SharedFlow<EngineEvent>`，完全隔离视图与网络。 |
| 序列化 | `kotlinx.serialization-json` | 无反射、R8 友好；严格控制默认/缺省字段省略（对齐 Swift `AHProtocol/Wrappers.swift`），确保未实现能力不提前向 Mac 误报。 |
| 密码学 | Google Tink（或经审计的 BouncyCastle `bcprov-jdk18on` 仅取所需原语）+ 标准 `javax.crypto` | **API 29 避坑**：Android 原生 JCA 的 `KeyAgreement("X25519")` 直到 API 33 才内置；选用跨 JVM/Android 一致的原语库，既覆盖 API 29–36，又使 `core-protocol` 的 23 个畸形帧与全量加解密夹具在纯 JVM 单测中直接跑通。 |
| 压缩 | `java.util.zip.Deflater` / `Inflater`（`nowrap = true`） | 标准 raw DEFLATE，配合严格 512 KiB 解压后字节预算上限（防 zip bomb）。 |
| MQTT 3.1.1 客户端 | **精简自研 Kotlin MQTT 3.1.1 客户端**（基于 `SSLSocket` + OkHttp `WebSocket`），或经评估的 HiveMQ MQTT Client | **避坑 1**：严禁使用 `org.eclipse.paho.android.service`（年久失修，Android 12+ 崩溃频发）。<br>**避坑 2（TLS 安全）**：使用原始 `SSLSocket` 建连时，**必须在发送 MQTT `CONNECT`（含 Broker 用户名密码）之前显式启用主机名校验**（`SSLParameters.setEndpointIdentificationAlgorithm("HTTPS")` 或 `HttpsURLConnection.getDefaultHostnameVerifier()`），且不接受自签证书（仅 loopback 测试配置例外）。 |
| 扫码与媒体 | CameraX + ZXing（无 GMS 运行时依赖）+ Photo Picker (`PickVisualMedia`) + `OpenDocument` | 在无 GMS 国产机型上扫码必须零 GMS 依赖；图片上传前按 iOS 规则缩放至最长边 2048 px JPEG。 |
| 生物识别 | `androidx.biometric.BiometricPrompt` | **API 29 避坑**：`BIOMETRIC_STRONG or DEVICE_CREDENTIAL` 组合在 API 29 会抛出 `IllegalArgumentException`（API 30+ 才原生支持组合）。因此 API 30+ 使用 `BIOMETRIC_STRONG or DEVICE_CREDENTIAL`，API 29 使用 `setDeviceCredentialAllowed(true)`（或 `BIOMETRIC_WEAK or DEVICE_CREDENTIAL` 兼容路径），确保锁屏密码/生物识别在全版本均可靠工作。 |
| 持久化 | `android-store`（Keystore AES-256-GCM 封装 `Vault`）+ 原子写入 JSON/SQLite（请求缓存、草稿与附件、发件箱、本地历史 ≤500 条/90 天、标题时间线 ≤300 会话/90 天、流量账本、已解决墓碑） | 沿用临时文件 + `fsync` + `rename` 原子替换；M3 历史搜索可平滑接入 Room FTS 或内存索引，保持与 iOS 一致的留存上限与清历史语义。 |

### 3.3 进程、连接所有权与安全边界

- **单一 MQTT 连接所有者**：整个进程只由一个 `ConnectionOwner` 持有当前 Broker 账号的唯一一条 MQTT 连接，多台已配对 Mac 共享该连接。前台退后台或后台回前台时**原地复用连接并切换 Presence**，绝不同时开启两条连接导致 Broker 踢号循环。
- **后台零重资产加载**：后台直连服务或 FCM 唤醒进程时，仅初始化 `Vault`、`core-protocol`、`PushDecryptor` 与轻量 `NotificationCoordinator`；绝不在后台路径初始化 `WebView`、`WebMarkdown`、大附件缓存或 Compose ViewModel 树。
- **禁用系统云备份与跨设备迁移**：`AndroidManifest.xml` 声明 `android:allowBackup="false"` 并配置 `android:dataExtractionRules` 排除密钥、配对记录、草稿与历史缓存，避免厂商云备份或换机工具带走设备绑定密钥。
- **重启与 Direct Boot（未首次解锁）边界**：
  - 配对密钥保存在 Credential-Encrypted 存储中（与 iOS `AfterFirstUnlockThisDeviceOnly` 一致），未完成首次解锁前不可读；
  - 冷启动恢复直连服务通过标准 `BOOT_COMPLETED` 广播触发（Android 系统保证该广播在用户完成首次解锁后投递；注意 `ACTION_USER_UNLOCKED` 仅支持动态注册，不能靠静态清单接收）；
  - 未解锁前的 FCM 策略：M1 默认不做 Direct Boot 预解密，待首次解锁后正常投递与对账；若未来需要未解锁前也弹出通用占位提醒（如“解锁设备查看新的 AskHuman 提问”），再显式为 `FirebaseMessagingService` 配置 `directBootAware="true"` + 服务端 `direct_boot_ok: true` 并在未解锁态仅发通用提示。

---

## 4. 协议演进与 Mac 网关设计（零破坏扩展 `wire-v1`）

### 4.1 保持不变的 `wire-v1` 基线

经对 `src-tauri/src/ios/` 完整审计，Android 可直接按现有规范互通，**不升级 `proto`、不改主题、不改加密构造**：

- **密钥与信封**：`ahpair1.` 配对码、X25519 + HKDF-SHA256：
  - Ticket key（`kid=0`）：IKM = 32 字节随机 ticket secret，salt = `"ah1-ticket"`，info = UTF-8 `ticketId`，输出 32 字节；
  - Pair keys（`kid=1`）：IKM = X25519 共享密钥，salt = ticket secret，info = **`"ah1-pair\0" || macId || "\0" || phoneId || "\0" || ticketId || "\0" || macEphemeralPubKey(32B) || phoneEphemeralPubKey(32B)`**（Mac 公钥在前、手机公钥在后，与 `crypto.rs:173–192` 和 Swift `Crypto.swift:61–71` 逐字节一致），输出 96 字节依次切分为 `m2p`、`p2m`、`sas`（各 32 字节）；
  - 6 位 SAS：`BE_u32(HMAC-SHA256(sas, "ah1-sas")[0..4]) % 1_000_000` 左侧补零；
  - AEAD：ChaCha20-Poly1305（12 字节随机 nonce + 16 字节 tag）、MQTT AAD `ah1|<topic>|<senderId>|<kid>[|z1]`、Push AAD `ah1|push|<senderId>|<kid>`、JSON / 协商二进制信封（`0xA1`）、900,000 B 信封与 512 KiB 明文上限。
- **传输与路由**：MQTT 3.1.1、clean session、QoS 1、`ah/<user>/{p,d,u,s,t}/...`、保留 Presence `{o,t,r,fg,e?,u?}` 中 Android **必须发布 `r="phone"`**，流量统计沿用 `deviceKind="phone"`（不向封闭枚举塞入破坏旧解码器的值）。
- **幂等与防重放**：严格满足 ±5 分钟时钟偏移、独立信封 `i` 与逻辑操作 `clientMsgId` 分离、192 KiB 附件分片（下载 8 块窗口、上传每 4 块 ACK）、5 个回复附件各 ≤10 MiB。
- **夹具先行不变量（`architecture-invariants.md`）**：任何新增消息类型或字段都必须**先更新 `ios/Fixtures/wire-v1/messages.json`**（现有 219 个样本覆盖 85 个注册类型 + 3 个独立 `traffic.usage` 样本），并**同步更新 Rust (`fixtures.rs`)、Swift (`AHProtocol` + `MessageFixtureTests.swift`) 与 Kotlin**，保证三端测试全绿。

### 4.2 增量设备身份、图标与推送状态字段

遵循现有 Serde/Codable 忽略未知字段、缺省省略的兼容原则：

| 字段 / 消息 | 承载位置 | 语义与兼容策略 |
| --- | --- | --- |
| `platform?: "ios" \| "android"` | `PairRequest`、`Hello`、`PhoneRecord`、`PhoneView`、`IosPhone` | 独立于已有角色语义的 `deviceKind`；旧版 iOS 缺省时 Mac 默认视为 `"ios"`。 |
| `deviceIcon` 新增预设 | `src-tauri/src/ios/device_icon.rs`、`src/lib/deviceIcons.ts`、`AHProtocol/DeviceIcon.swift`、`core-protocol` | 新增 `"android-phone"`、`"android-tablet"`；未升级旧端按现有规则自动忽略未知图标值。 |
| `PushRegister` 扩展与注销 | `push.register` 增加可选 `provider?: "apns" \| "fcm" \| "unifiedpush"`、`verified?: bool`（缺省 APNs 视为已验证）、以及 UnifiedPush 专用 RFC 8291 公钥与鉴权密钥 `p256dh?: string`、`auth?: string`；`Caps` 增加可选 `unifiedPush?: bool`；`push.state` 增量返回 Mac 单调递增的 `regGeneration?: u64`；新增 `push.unregister`（手机 → Mac） | 解决当前 `gateway/mod.rs:2441–2459` 一收到句柄就标 `ok` 且忽略空句柄的问题：**Android 在 `pair.done` 中不携带未验证的外部推送句柄**，FCM 仅对具备 `Caps.pushProbe == true` 的 Mac 发送 `push.register(provider="fcm", verified=false)`，UnifiedPush 仅对具备 `Caps.unifiedPush && Caps.pushProbe` 的 Mac 发送 `push.register(provider="unifiedpush", verified=false, p256dh, auth)`（Mac 注册时即校验 endpoint URL 与密钥，非法时返回 `invalid_push_registration`）；未升级旧 Mac 按缺省能力禁用并提示升级。用户切到其他模式或关闭推送时发 `push.unregister` 明确清除 Mac 侧句柄。 |
| `push.probe` / `push.probe.ack` | `Caps.pushProbe`（Mac → 手机）协商；手机 → Mac `push.probe{probeNonce, regGeneration, delaySecs}`；手机实收后回 `push.probe.ack{probeNonce, regGeneration}` | 同时适用于 **FCM** 与 **UnifiedPush**。手机点击开始测试后发送 `push.probe`（附带如 `delaySecs: 10–15` 缓冲窗口，提示用户立即切后台并锁屏）；Mac 在延迟后（或检测到手机退后台/断连后）仅在 `regGeneration` 匹配当前句柄时经对应通道（FCM 中继或 UnifiedPush 直连端点）发一条加密探针（`k="probe"`，不走 MQTT 兜底），并在内存保留 5 分钟待确认窗口。**Android 仅在收到探针时处于后台且锁屏态（`!isForeground && keyguardManager.isDeviceLocked`）才认可通过**并落盘 `pendingProbeAck`（前台收到则提示“请先锁屏再重测”，防止前台假阳性）；随后在后台直连在线或点开通知/回到前台重连时回发 `push.probe.ack`，Mac 校验后将该 `regGeneration` 置为 `verified=true`。 |
| `pushTransport`（派生展示态） | `PhoneView`、`IosPhone` | 由 Mac 派生并供桌面端展示真实送达状态：`apns` / `fcm_verified` / `fcm_unverified` / `unifiedpush_verified` / `unifiedpush_unverified` / `bg_mqtt` / `hybrid` / `none`。 |

### 4.3 后台轻量推送协议（`bgMqttPush` + `Hello.deferSync`）

#### 为什么不能在后台假装前台（`fg=1`）？

Mac 网关中 `gateway/requests.rs::is_looking` 将任何 `o=1, fg=1` 的手机视为“用户正盯着手机看”，会立刻跳过 `alertAfterSecs`（默认 15 分钟空闲延迟）与「多 Mac 在席自动避让」，并持续下发 128 KiB 级内联请求、全量 `agents.delta` 与 `marks.state`——在活跃编码期间按高频 Agent 变更计，单月即可耗尽 EMQX 1 GB 免费流量，同时显著增加耗电与误打扰。因此必须采用**诚实 `fg=0` + 能力协商轻量后台推送**。

#### 新增能力与握手字段（均默认 `false`、为 `false` 时省略）

| 字段 | 方向 | 含义 |
| --- | --- | --- |
| `Caps.bgMqttPush` | Mac → 手机 | Mac 网关支持后台 MQTT 轻量推送与延迟同步握手。 |
| `Hello.bgMqttPush` | 手机 → Mac | 手机支持接收并确认 `push.deliver`。 |
| `Hello.deferSync` | 手机 → Mac | 本次握手仅建立后台通知通道，**禁止下发** `inbox/agents/follow/slot/away/marks/traffic` 全量快照。 |
| `Hello.displayedRequestIds?: string[]` | 手机 → Mac | 仅配合 `deferSync=true` 可选携带（按目标 Mac 过滤、上限 64 条；超限时携带 `displayedOverflow: true` 并在下次前台全量对账）；长断连恢复后，Mac **必须等待 `inbox_ready() == true` 后**再比对当前权威收件箱，对已结束请求回发 `push.deliver(resolved)`，严禁在守护进程恢复期误撤回活请求。 |
| `HelloAck.syncDeferred` | Mac → 手机 | 确认本次握手进入延迟同步态（通知就绪，但未建立全量同步基线）。 |

> **关键不变量**：现有 `gateway/mod.rs::on_hello → send_hello_sync` 无论 `fg` 取值都会发快照（因为 iOS 先发 `hello`，同步完再发 `fg=1`）。因此**绝不能按 `fg==0` 一刀切跳过快照**，必须由显式 `Hello.deferSync` 驱动，从而对现有 iOS 零影响。

#### 连接与前后台状态机

| 场景 | Android 动作 | Mac 网关动作 |
| --- | --- | --- |
| 前台冷启动建连 | 订阅主题 → 发送 `hello(bgMqttPush=true, deferSync=false)` → 收到 **`hello.ack(syncDeferred=false)`** 后即发布 `o=1, fg=1`（不等收件箱快照，避免 Mac 恢复期互等死锁） | 现有完整全量同步流程，建立 `sent_streams` 基线；若处于恢复期，就绪后自动补发快照 |
| 前台退入后台（直连模式开启） | 保持同一条 MQTT 连接，发布 `o=1, fg=0` | `PhoneRt` 保留 `hello_at`、协商能力与 `sent_streams` 基线；停止实时流推送，转入后台通知调度 |
| 不断连暖回前台（已有完整基线） | 仅发布 `o=1, fg=1`（按需重开 `todo.watch` / 可见 `watch.open`） | 触发既有 `catch_up()`，仅发送变更流增量，**无需重发 `hello`** |
| 后台冷重连（断网恢复 / 进程重建） | 订阅主题 → 发布 `o=1, fg=0` → 发送 `hello(bgMqttPush=true, deferSync=true, displayedRequestIds?)` | 回复 `hello.ack(syncDeferred=true)`，设置 `PhoneRt.sync_deferred = true`，**跳过所有全量快照**；武装后台通知，并将 `displayedRequestIds` 排入**待 `inbox_ready()` 就绪后**执行的清理队列（独立于前台专用 `sync_at` 路径） |
| 延迟握手态回到前台 | **先发**完整 `hello(bgMqttPush=true, deferSync=false)`，收到 **`hello.ack(syncDeferred=false)`** 后立即发布 `o=1, fg=1` | 清除 `sync_deferred`，下发完整快照并建立基线；若 Mac 正处恢复期（`!inbox_ready()`），借助新收到的 `fg=1` 在恢复完成后自动推送首帧快照，彻底杜绝互等死锁 |
| 前台退入后台（纯 FCM 模式） | 发布 `o=0, fg=0` 并干净 `DISCONNECT` | 清除 `hello_at`，后续按正常策略走 HTTP 中继 FCM 推送 |
| Mac 重启（`epoch` 变化） | 按当前前/后台态对应重发普通 `hello` 或 `deferSync=true` 的 `hello` | 重建认证会话与通知通道 |
| 面对未升级的旧版 Mac | 收到 `hello.ack` 不含 `Caps.bgMqttPush` 时缓存能力，避免后台反复握手；若有有效中继句柄走中继，否则在 Mac 列表提示“升级该 Mac 端 AskHuman 以启用后台直连通知” | 忽略未知字段，前台功能完全可用 |

#### 新增两条线协议消息与跨通道 `eventId` 规范

1. **在既有 `PushPlain`（`wire.rs:2854`）新增可选认证字段 `eid?: string`（16 字节随机 base64url）**：
   - `eid` 位于**已加密载荷内部**，中继与 Broker 均不可见；
   - 同一逻辑通知（无论是经 MQTT `push.deliver` 还是降级经 FCM 中继发送）携带**完全相同的 `eid`**，Android 解密后按 `eid` 精确跨通道去重；
   - 面对不含 `eid` 的旧 Mac，Android 按 `(macId, collapseId, k, ts)` 做兼容去重；
   - `resolved` 撤回通知拥有自己独立的新 `eid`，但沿用相同的 `collapseId`（`rq-<requestId>`）。

2. **Mac → 手机 `push.deliver`**（走常规 `d/<phoneId>` MQTT E2EE 信封与主题 AAD，经 `Outbox::send_priority` 优先出队）：

```json
{
  "eventId": "<同 payload.eid>",
  "kind": "alert",
  "collapseId": "rq-<requestId>",
  "payload": {
    "eid": "<16字节随机base64url>",
    "k": "ask",
    "rid": "<requestId>",
    "mac": "Home Mac",
    "agent": "Codex",
    "project": "SampleApp",
    "session": "Review changes",
    "text": "Choose a deployment option",
    "ts": 1798358400000
  }
}
```

3. **手机 → Mac `push.ack`**：

```json
{
  "eventId": "<同上 eventId>"
}
```

- `push.ack` 仅代表 Android 完成解密、去重并完成本地通知投递或撤回，**严格独立于 `request.ack` 和 `request.seen`**（不代表用户已阅读请求）。

#### Mac 网关关键改造与既有隐患修复

1. **门控补全**：在 `PhoneRt` 增加 `bg_mqtt_push: bool`、`sync_deferred: bool` 与待执行的 `pending_displayed_reconcile: Option<Vec<String>>`。所有实时流下发及 `gateway/mod.rs::tick` 的 `sync_at` 恢复路径均门控 `!sync_deferred`；当 `inbox_ready()` 变为 `true` 时执行一次 `pending_displayed_reconcile` 对账清理并清空队列。
2. **解耦“保留资格”与“瞬时可达性”**：
   - **请求通知**：拆分为 `can_relay_push(phone)`（有效且已验证中继句柄）、`can_bg_mqtt(phone)`（在线 + `fg=0` + 有效握手 + 协商 `bgMqttPush`）与 `can_notify(phone) = can_bg_mqtt || can_relay_push`。
   - **Follow 完成通知（`gateway/agents.rs:831–845, 923–926`）**：现有逻辑仅在瞬时可推送时入队，并在状态变为不可推送时丢弃队列——会导致纯 MQTT 手机在 Wi-Fi↔5G 短暂切换的几秒内永久丢失完成提醒。必须将**保留资格（`wants_follow_notify`: 手机持久配置了 `bgMqttPush` 或存在有效中继句柄）**与**瞬时传输可达性（`can_notify`）**彻底分离：只要满足保留资格就入队保留，待下次认证重连且仍未失效（用户未回到电脑、手机未进前台、未被更新结果覆盖）时立即投递。
3. **统一投递、3 秒降级与失确认撤回保护**：
   - 到达通知时机时，若 `can_bg_mqtt` 成立，先经 `Outbox::send_priority` 发 `push.deliver` 并起 3 秒（端到端含出队耗时）ACK 定时器；**MQTT `PUBACK` 不视为手机送达**。
   - 收到匹配 `eventId` 的 `push.ack` 即取消降级；超时或断连且 `can_relay_push` 成立且事件仍有效，触发一次已验证 FCM 降级；无中继时保留待通知状态，待下次后台认证重连后补发（不做周期盲发）。
   - **防遗留通知与旧恢复数据迁移（修复 `requests.rs:2151` 边界）**：将每条请求的发送记录拆分为 `alert_attempted`（只要曾尝试经 MQTT 或中继下发即置位）、`alert_acked` 与 `last_alert_eid`，三者随 `PhoneDelivery` 持久化到守护进程恢复点；加载旧版 v1 恢复文件时将既有的 `pushed == true` 自动迁移为 `alert_attempted = true`。在 `resolve_internal` 判定是否发送 `resolved` 撤回时以 **`alert_attempted && !seen`** 为准，避免“手机已收到但 `push.ack` 丢失”或重启恢复后遗留孤儿通知。
   - **前后台切换竞态**：前台刚发 `request.new` 未收 `request.ack` 时手机切入后台，对已协商 `bgMqttPush` 的手机交回正常后台延迟调度，避免 3 秒后绕过 `alertAfterSecs` 误推。
4. **抑制后台流式 `request.resolved`**：对协商了 `bgMqttPush` 的 `fg=0` 手机，抑制流式 `request.resolved`（防止后台端检测 revision 缺口误触发全量 `resync`），统一由 `push.deliver(k="resolved", kind="replace")` 驱动手机撤回通知。
5. **既有推送缺陷一并收口**：
   - 异步中继回调绑定 `regGeneration`，防止旧句柄的迟到错误覆盖刚轮换的新句柄；
   - 客户端中继句柄缓存键纳入归一化 `relayUrl`（Android 首期即做，并建议同步回补 iOS）；
   - 规划将 `fw-{agentKey}` 的明文 sessionId 替换为有界不透明哈希 collapse 标识（在兼容老版本的前提下演进）。

### 4.4 24/7 后台 MQTT 对四类 Broker 的成本与配额核算

按单部手机 24/7 后台在线（30 天、60s 协商心跳）估算：

| Broker | 关键配额（官方免费档） | 1 台 Mac + 1 部 24/7 后台手机消耗 | 评估结论 |
| --- | --- | --- | --- |
| **EMQX Cloud Serverless（杭州）** | 100 万连接分钟/月、1 GB 公网流量/月 | 连接分钟：86,400（占 **8.64%**）；60s 心跳纯 MQTT 帧 < 0.5 MB/月，加轻量通知仅数 MB | **大陆默认首选**；轻量后台协议避开了最大风险（1 GB 流量耗尽停服）。 |
| **自建 Mosquitto** | 仅取决于自有服务器带宽 | 可忽略 | **大陆自建首选**，TLS 8883 延迟极低且无第三方配额限制。 |
| **flespi Free** | 25 活跃会话、无月流量上限、60 天无活动清理 | 2 会话 | 适合开发测试；欧洲节点跨境延迟高，仅作备选。 |
| **Cloudflare Workers DO** | 10 万请求/天、10 万 SQLite 行写/天、无月流量上限 | 源码核验：MQTT `PINGREQ` 走 `webSocketMessage` 计入入站（20:1），60s 心跳约 72 req/天 + ~1,440 alarm/天，远低于 10 万/天上限 | 适合海外或稳定国际路由，不适合大陆无代理直连。 |

> **Mac 后台常驻提示**：`src-tauri/src/daemon/runtime/mod.rs::idle_exit_due` 默认在无 Agent 活动 300 秒后空闲退出，后台手机在线不会阻止其退出。配置向导应明确引导需要随时查收/新建任务的用户开启 `general.daemonLifecycle = keepalive`（「保持此 Mac 随时可连接」）。

---

## 5. 推送与后台送达全链路架构

### 5.1 客户端统一抽象与共享通知处理器

Android 端不把业务逻辑分散到各推送通道，所有通道统一汇入一套认证通知管线：

```text
  [BgMqttTransport (direct)] ────────┐
  [FcmTransport (direct/play)] ──────┼──► NotificationIngress (Decrypt + Freshness + Dedup + Tombstone)
  [UnifiedPushTransport (direct/play)]┘          │
                                                 ▼
                                    AndroidNotificationPresenter
                          (分频道展示 / 按 (macId, rid) 更新与 cancel / 深链路由)
```

关键处理规则：
- **本地解密与新鲜度校验**：复用 `PushDecryptor` 逻辑（校验 `kid`、`macId`、拒收早于 1 小时或超前 5 分钟的预览）；解密失败仅展示通用脱敏文案，不暴露异常细节。
- **稳定通知 ID、去重与墓碑**：通知 ID 由 `(macId, rid)`（Follow 对应 `(macId, agentKey)`）确定性派生；优先按加密内的 `eid` 去重（旧 Mac 回退 `(macId, collapseId, k, ts)`）；已收到 `resolved` 的请求写入短期本地墓碑（24 小时），防止迟到的 FCM 警报复活已处理通知。
- **通知权限门控**：Android 13+（API 33+）下，**无论是直连 MQTT 还是 FCM 模式**，若用户未授予 `POST_NOTIFICATIONS` 或关闭了对应通知频道，App 健康页必须明确提示“通知权限未开启，无法弹出提醒”。
- **独立通知频道（NotificationChannel）**：
  1. `requests_urgent`（`IMPORTANCE_HIGH`：新提问、确认、需关注留言、Follow 结果；默认锁屏 `VISIBILITY_PRIVATE`，解锁后显示完整预览，用户可自调）；
  2. `requests_quiet`（`IMPORTANCE_LOW` 静默：安静异步留言）；
  3. `background_connection`（**`IMPORTANCE_LOW`**，仅 `direct` 版：避免 `IMPORTANCE_MIN` 触发系统前台服务告警；展示连接状态、最近心跳、一键重连/暂停/打开设置）。
- **全量同步对账**：每次进入前台完成 `inbox.snapshot` 同步后，自动核对当前通知栏中所有活跃通知，清理已不在收件箱中的过期条目。

### 5.2 大陆无 GMS 主力：直连后台常驻 MQTT（仅 `direct` 风味）

#### 前台服务类型与 Doze 真实边界

- **服务类型**：声明 `FOREGROUND_SERVICE`、`FOREGROUND_SERVICE_SPECIAL_USE` 及 `android.app.PROPERTY_SPECIAL_USE_FGS_SUBTYPE`。API 34+ 启动时显式传入 `FOREGROUND_SERVICE_TYPE_SPECIAL_USE`。
- **Doze 前置条件（必须诚实呈现）**：前台服务可显著降低进程被杀概率，但**单靠 FGS 无法豁免 Android Doze 断网**。因此**忽略电池优化（`PowerManager.isIgnoringBatteryOptimizations`）是息屏后台稳定送达的显式前置条件**；未授予时，状态页与通知栏必须明确标记为「降级运行（锁屏后可能延迟收推）」而非显示“已就绪”。
- **严禁反模式**：禁用 Android 15 限 6 小时的 `dataSync`；禁用受 Android 16 配额限制的 WorkManager 保活；绝不长持 `WakeLock`（仅入站解密/握手期短超时局部持锁即释放）；尊重用户手动停止与强行停止，不做隐蔽复活。

#### MQTT 3.1.1 Keep Alive 协商约束（关键避坑）

- **MQTT 3.1.1 §3.1.2.10 硬约束**：Keep Alive 在 `CONNECT` 握手时协商固定，**不能在不断开同一连接的情况下把心跳从 30s 调慢到 60s**——否则 Broker（包括仓库自研的 Cloudflare Broker `index.ts:271–276`、EMQX 与 Mosquitto）会在 1.5×30s = **45 秒**静默时主动踢断连接并发布离线遗嘱！
- **正确做法**：
  - 开启后台直连模式时，`CONNECT` 阶段即按**后台档 Keep Alive** 建连（首期默认 `60s`，真机门禁实测对比 `60s / 120s / 240s` 在大陆运营商 NAT 下的断连与耗电后再定稿）；
  - 前台活跃期间如需更快探活，可在同一连接上按更短间隔（如 30s）主动发 `PINGREQ`（允许比协商值更频繁，绝不可更稀疏）；
  - 仅在用户显式开关“后台直连模式”或切换纯 FCM 模式时重建连接。
- **网络恢复、Doze 保活与重启**：
  - 心跳时钟基于 `SystemClock.elapsedRealtime()`（跨 CPU 深度休眠持续走表），`PINGREQ` 后严格 10 秒内等待 `PINGRESP`，收帧与探活期间包裹短时 `PARTIAL_WAKE_LOCK` 并开启 TCP `SO_KEEPALIVE`；
  - 后台连接态下通过 `AlarmManager.setAndAllowWhileIdle(ELAPSED_REALTIME_WAKEUP)` 按协商 Keep Alive 的 **70%** 调度保活唤醒（即便叠加 Android 75% 非精确闹钟批处理窗口，最晚触发点 `1.225×` 仍稳妥落在 Broker `1.5×` 超时线之前）；暖切回前台自动做 6 秒非阻塞僵死连接探活；
  - 通过 `ConnectivityManager.registerDefaultNetworkCallback` 监听切网与 `NET_CAPABILITY_VALIDATED`（Captive Portal 放行即重连），断网时立即释放死连接、恢复在线即打断退避；服务返回 `START_STICKY`，同时监听 `BOOT_COMPLETED`（可选开关）与 `MY_PACKAGE_REPLACED`（覆盖升级后自恢复）。

#### 国产 ROM 保活向导（M1 一等公民功能）

M1 内置中文保活配置向导与健康诊断页：

| ROM 体系 | 需引导的真实设置项 | 实现约束 |
| --- | --- | --- |
| **小米 HyperOS / MIUI** | 自启动、省电策略「无限制」、后台联网权限、可选最近任务加锁 | 优先调用公开系统 Intent，辅以分步图文回退；**绝不虚报**无法通过 Android API 检测的厂商私有开关状态。 |
| **华为 EMUI / 兼容 Android 的 HarmonyOS 4** | 应用启动管理改为手动管理（允许自启动 / 关联启动 / 后台活动）、休眠时始终保持网络连接 | 同上；**HarmonyOS NEXT (5+)** 显式排除在原生 Android 后台保活承诺之外。 |
| **OPPO ColorOS** | 允许自启动、应用耗电管理「允许后台运行」、睡眠待机优化 | 同上。 |
| **vivo OriginOS** | 自启动、后台耗电管理「允许后台高耗电」、可选后台锁定 | 同上。 |
| **荣耀 MagicOS** | 应用启动管理手动允许后台活动、电池与通知权限 | 同上。 |

向导末尾必须包含**真实锁屏送达测试**：引导用户退后台锁屏，由 Mac 发测试通知并以实际到达为准。

### 5.3 海外 / GMS 主力：香港 `askhuman-relay` 升级 FCM HTTP v1

#### 为什么复用现有腾讯云香港中继？

```text
大陆无代理 Mac ──(HTTPS 直连)──► askhuman-relay.maipo.me (腾讯云香港 ap-hongkong)
                                       │ OAuth2 + FCM HTTP v1
                                       ▼
                                 Google FCM ──► 海外 / 国际路由 Android 手机
```

- 大陆无代理 Mac 无法稳定访问 `*.workers.dev`，但可直连香港中继域名；香港节点同时可直接出网对接 APNs 与 Google FCM。
- **上线前硬前置验证**：在真实香港 SCF 运行时内实测访问 `oauth2.googleapis.com/token` 与 `fcm.googleapis.com`（覆盖冷启动、Token 刷新、并发 APNs/FCM 下发与 `validate_only`）；若实测出现出网不稳定，保留同一可达域名后挂独立 FCM 后端的演进路径。
- **运行时运维约束与平滑灰发**：
  - 严守 `relay-release` 门禁（256 MB 预留配额、单实例并发 8 = 16 槽位，绝不降回 128 MB），同时修复 `console-readback.js` 缺失监控点按 0 处理的盲区，并将发布探针扩展至同时检查 `apns` 与 `fcm`；
  - 留意腾讯云 SCF **4 KB 环境变量总上限**（Firebase 仅配置精简后的 `project_id`、`client_email`、`private_key`，不放整份 JSON），并规划脱离已达 EOL 的 Node 20 运行时；
  - **零中断双版本滚动上线（关键）**：旧版中继遇到 `v2.` 句柄会返回 `401`（Mac 会立刻把该手机标为 `Gone`）。因此采取两步策略：既有 APNs 注册可继续签发 `v1.`（或在 `live` 与 `$DEFAULT` 全部升级为双版本解码器并确认不再回滚后，再开启 `v2.` 签发），确保任何回滚或混布阶段都不伤及存量 iOS 用户。

#### 中继 HTTP 契约的向后兼容扩展

| 端点 / 组件 | 现有行为（APNs v1） | 升级后行为（APNs + FCM 多 Provider） |
| --- | --- | --- |
| `GET /v1/health` | `{ok:true, v:1, apns:bool}` | 保持 `v:1` 与 `apns`（`src-tauri/src/ios/push.rs` 强校验 `v == 1`），增量返回 `fcm:bool` 与可选 `providers:["apns","fcm"]`。 |
| `POST /v1/register` | `{deviceToken, env, bundleId}` → `v1.` 句柄 | 缺省 `provider` 完全沿用旧 APNs 逻辑；新增 `provider: "fcm"` 接收 `{provider:"fcm", token, tokenKind:"fid"\|"fcm_token", packageId, env}`，校验 `packageId` 命中白名单（同时放行 `direct` 与 `play` 包名），保留大小写。解除 `core.js:137` 的全局 APNs 校验耦合。 |
| 不透明句柄 | `v1.` AES-256-GCM，上限 1024 字符 | 兼容解密旧 `v1.`；FCM（及新多 Provider 注册）签发 `v2.`（AAD `ah-relay-handle-v2`），内含 `{p, tk, dt, e, b, i, x, r}`，统一中继与 Mac 网关上限为 **2048 字符**。解除 `core.js:164` 硬编码 APNs `topic` 校验，改为按句柄 `p` 分支校验。 |
| `POST /v1/push` | `{handle, kind, locKey, threadId, collapseId, ah}` | **Mac 请求体零改动**。先解码句柄识别 `provider` 再执行对应配置校验（解除 `core.js:172` 全局要求 `cfg.apns` 的限制）；APNs 与 FCM 维护独立上游并发预算与限流桶。 |
| FCM 发送细节 | — | 零依赖 Node `crypto` 签发 Service Account RS256 JWT，实例内单飞缓存 OAuth Access Token；调用 `POST https://fcm.googleapis.com/v1/projects/{project}/messages:send`；字符串型 `data` 字段承载加密 `ah` 信封（内含已认证 `eid`）与 `kind`/`collapseId`，校验序列化后 ≤ 4,096 B；设置显式 `android.ttl` 且**撤回消息 TTL 不得短于对应提醒 TTL（均对齐为 3600s）**，避免撤回消息先于排队中的提醒过期而复活已解决通知；紧急提醒用 `priority: "HIGH"` data-only，静默更新/撤回用 `NORMAL`（注：纯 FCM 设备处于深度 Doze 时 `NORMAL` 撤回可能延迟，依赖前台对账兜底；直连 MQTT 可即时撤回）；不机械把每请求 `collapseId` 映成 FCM `collapse_key`（每设备上限 4 个），改由 Android 本地按 `(macId, rid)` 精准覆盖与撤回。 |
| 错误语义与超时 | 401/410 → `Gone`；6.5s 超时 + 500ms 重试 | FCM `UNREGISTERED` 映射 `410 gone`；中继无效句柄保持 `401 bad_handle`；**严禁将 Google OAuth `401` 或 Sender 不匹配透传为 `401`**（否则 Mac 误标句柄失效），统一映射为 `502/503` Provider 错误；Mac 侧按 Provider 区分超时与退避（FCM 放宽至 10s+，避免中继与 Mac 双层重复重试）。 |

> **Firebase 新注册接口**：Android 新客户端采用 Firebase 推荐的 Registration API（`register()` / `onRegistered()` 与 Firebase Installation ID），并在句柄模型中通过 `tokenKind` 显式区分；同时保持通知渲染层模块化，便于未来 `AndroidConfigV2` 正式 GA 后平滑评估迁移。

#### 端到端 FCM 真机送达探针（根治“有 GMS 但收不到 FCM”）

中国大陆大量已装 GMS 的设备注册可走代理，但 GMS 长连接绕过代理导致推送静默丢失。因此设计严格状态分离的 6 步验证流：

1. 检查 GMS 可用性与 `POST_NOTIFICATIONS` / 通知频道权限；
2. 注册 FCM 拿到中继 `v2.` 句柄；**`pair.done` 中不附带未验证的 FCM 句柄**，仅对握手确认具备 `Caps.pushProbe == true` 的 Mac 发送 `push.register(provider="fcm", verified=false)` 并从 `push.state` 获取单调 `regGeneration`（旧 Mac 无 `Caps.pushProbe` 时严格保持 FCM 禁用并提示升级 Mac）；
3. 用户点击验证，Android 发送 `push.probe{probeNonce, regGeneration, delaySecs: 12}` 并立即引导用户切后台锁屏；Mac 待延迟结束（或检测到手机退后台/断连）后发送一条携带加密 `probeNonce`、**强制仅走 FCM**（绝不走 MQTT 兜底）的探针，并在内存保留 5 分钟待确认窗口；
4. Android `FirebaseMessagingService.onMessageReceived()` 收到并解密校验 `probeNonce` 后，**校验此时确已处于后台且锁屏态**（若误在前台收到则判未验证并提示“请锁屏后重测”，杜绝前台假阳性），随后本地持久化 `pendingProbeAck` 并弹出测试通知；后台直连在线时立即回发，已断开 MQTT 的 `play` 模式在用户点击测试通知或回前台重连后立刻回发 `push.probe.ack{probeNonce, regGeneration}`，Mac 校验通过后将该 `regGeneration` 提升为 `verified=true`；
5. 页面展示四段独立状态：**已向中继注册 → 中继已受理 → 手机已收到 → 通知已展示**；
6. 60 秒窗口未到达即标记为 **「FCM 未验证（当前网络可能无法直连 Google 推送）」**：
   - 在 **`direct` 版**上：保持或一键切回「后台直连 MQTT」，绝不静默丢消息；
   - 在 **`play` 版**上（无常驻 MQTT FGS）：提供网络排查、重试探针或显式切至「仅前台同步」模式，不误导用户去开启不存在的直连开关。

### 5.4 UnifiedPush 端到端实现（RFC 8291 直连，`direct` / `play` 均支持）

已运行 **ntfy（公有或自建）、Sunup（Mozilla Autopush）、NextPush、Conversations、UP-FCM** 等 UnifiedPush 分发器的用户，可将多款开源 App 的后台长连接收敛到单一分发器进程，**同时无需 Google Play 服务、无需 AskHuman 公共推送中继**。由于 UnifiedPush 仅通过标准广播与用户自选分发器交互，不引入任何 Play 受限后台权限，因此 `direct` 与 `play` 双风味均可原生支持。

- **密钥托管与双层端到端加密**：
  - Android 端通过 `WebPushCrypto` 生成 P-256 订阅密钥对（`p256dh` 65 字节非压缩公钥 + PKCS#8 私钥）与 16 字节 `auth` 密钥，全部加密存入 Android Keystore 保护的 `Vault`（随「忘记全部电脑」自动销毁，绝不落盘明文 `SharedPreferences`）；
  - 分发器通过 `NEW_ENDPOINT` 广播下发专用 endpoint 后，Android 自动向所有在线且宣告 `Caps.unifiedPush == true` 的电脑发送 `push.register(provider="unifiedpush", handle=endpoint, p256dh, auth, verified=false)`；
  - Mac 守护进程（`src-tauri/src/ios/webpush.rs`）用内层已认证加密的 `ah` 信封组装 `{"ah": ..., "collapseId": ...}`，再按 **IETF RFC 8291 / RFC 8188 (`Content-Encoding: aes128gcm`)** 用接收方 `p256dh` + `auth` 做外层加密（Rust 加密与 Kotlin 解密均通过 RFC 8291 §5 Appendix A 官方测试向量互操作验证），使强校验 `aes128gcm` 的 Mozilla Autopush / Sunup 也能直接通过，同时推送服务器对内容与元数据完全不可见。
- **RFC 8030 请求头与状态语义**：
  - Mac 直接 HTTP POST 到 endpoint，携带 `Content-Type: application/octet-stream`、`Content-Encoding: aes128gcm`、`TTL`（探针 300s / 撤回 3600s / 通知 86400s）、`Urgency`（紧急请求与探针 `high`、普通留言 `normal`、撤回 `low`）及合规 32 字符 `Topic`（探针不设 Topic 防折叠）；
  - `2xx` 记为 `Accepted`，`401/404/410` 记为 `Gone` 并推送 `push.state(status="gone")` 提示手机重新注册，`5xx` 短间隔重试一次。
- **SSRF 与 DNS Rebinding 防护**：
  - **公共中继绝不转发 UnifiedPush URL**；所有直连请求均由已配对的 Mac 发出；
  - 手机注册前与 Mac 发送前双端校验 URL：允许 `https://` 与私有局域网 / Tailnet 网段 `http://`（RFC 1918、RFC 6598 CGNAT / Tailscale、IPv6 ULA），严格拦截 `localhost`、`127.0.0.0/8`、`::1`、云元数据与链路本地段（`169.254.0.0/16`、`fe80::/10`）、IPv4 映射回环、内嵌凭证及公网明文 `http://`；
  - Mac 发送前通过 `lookup_host` 校验全部解析 IP 并以 `resolve_to_addrs` 绑定连接目标，同时配置 `redirect::Policy::none()` 禁止 HTTP 30x 跳转，从根源阻断 DNS Rebinding 与跳转 SSRF。
- **锁屏验活与桌面展示**：
  - 注册完成后默认处于 `verified = false`（`unifiedpush_unverified`），通过与 FCM 相同的 **D8 锁屏 `push.probe` / `push.probe.ack` 6 步验证流** 实测确认锁屏真送达后激活为 `verified = true`（`unifiedpush_verified`）；
  - 桌面端「多设备互联」展示 `UnifiedPush（已验证 / 未验证）`，且对仅配对 UnifiedPush 手机的 Mac 豁免公共推送中继连通性检查。

---

## 6. 双构建风味、包名与分发策略

### 6.1 `direct` 与 `play` 双风味能力矩阵

| 维度 | `direct`（GitHub Releases APK，M1 首发） | `play`（Google Play AAB，M1 建编译/清单门禁，M3 上架） |
| --- | --- | --- |
| `applicationId` | `com.naituw.humaninloop.android` | `com.naituw.humaninloop.android.play` |
| 核心业务、UI、WebMarkdown、Fixtures | 100% 共享 | 100% 共享 |
| 前台 MQTT 同步 | 支持 | 支持 |
| `FOREGROUND_SERVICE_SPECIAL_USE` 常驻直连 | **支持**（用户显式开启） | **编译期剥离** |
| `REQUEST_IGNORE_BATTERY_OPTIMIZATIONS` | **支持**（仅开启直连时按需引导） | **编译期剥离**（仅跳转普通系统电池页） |
| `BOOT_COMPLETED` 自动恢复直连 | **支持**（可选开关） | **编译期剥离** |
| `REQUEST_INSTALL_PACKAGES` 应用内更新 | **支持**（GitHub Releases 版本检查 + SHA-256 校验） | **编译期剥离**（走 Play 商店更新） |
| 国产 ROM 保活向导 | **支持** | 精简为常规通知/电池排查提示 |
| FCM 推送 | **支持（延迟初始化）**；无 GMS 机型零崩溃、零启动开销；探针通过后可切纯 FCM 或混合兜底 | **主力推送**（含探针验证；失败时提供重试/网络排查/仅前台） |
| 推送模式选项 | 后台直连 MQTT（大陆推荐）/ FCM（海外推荐）/ 混合兜底 / UnifiedPush / 仅前台 | FCM / UnifiedPush / 仅前台 |

### 6.2 为什么必须使用不同 `applicationId` + 统一签名策略

- **防止 Google Play 静默覆盖**：如果 `direct` 与 `play` 共用相同 `applicationId` 与签名密钥，装有 Play 商店的设备在侧载 GitHub `direct` APK 后，Google Play 可能将其**静默自动更新为 `play` 版**，直接移除大陆用户唯一可用的后台直连 MQTT 服务。采用独立 `.play` 后缀从根源消除跨商店静默降级，且允许两版并存调试。
- **共享同一套 Firebase 与中继基础设施**：Firebase 允许在同一个项目下注册多个不同包名的 Android 应用；`askhuman-relay` 的 Android 包名白名单同时放行 `com.naituw.humaninloop.android` 与 `com.naituw.humaninloop.android.play`，运维零翻倍。
- **密钥所有权与合规门禁**：
  - 从首个发布版起由项目方离线自持 release App Signing Key，未来接入 Play App Signing 时使用独立 Upload Key；
  - M1 起 CI 即对 `play` 风味的 merged `AndroidManifest.xml` 执行自动断言，确保上述高敏权限零残留；
  - 提前关注 Android 面向侧载分发的开发者验证要求（Developer Verification），保持签名与包名长期稳定。
- **自编译门槛优于 iOS**：个人从源码编译 `direct` APK 后，若使用后台直连 MQTT，**完全无需申请 Firebase 项目、无需任何开发者账号、无需自建推送中继**即可开箱即用；仅当自编译用户希望使用 FCM 时才需配置自己的 Firebase 项目与自建中继。

---

## 7. WebView 渲染、共享资产与安全隔离设计

### 7.1 单一真源资产复用与共享宿主适配

`ios/AskHuman/Resources/WebMarkdown/` 与 `ios/AskHuman/Resources/HtmlAnnotator/` 已包含完整的离线经典脚本渲染栈（`markdown-it 14.3.0`、`mermaid 11.16.1`、`@pierre/highlights 0.7.0` 含内联 WASM、`markdownHtml.js`、`annotations.js`、`notes.js`、`find.js`、`htmlFindScript.js`、`annotator.js`、`render.js`、`style.css`、`link-icons.css`）。

**源码实证的关键适配点**：经检查，现有 `render.js`、`notes.js`、`find.js` 直接调用 `window.webkit.messageHandlers.*`（含返回 Promise 的 `drawDiagram` / `documentThumbnail`），`render.js` 中 `AH.mountHtml()` 硬编码了 `ah-html://sandbox/<token>`，图片渲染硬编码了 `ah-inline://img/<assetId>?v=...`，且 `index.html:7` 的静态 CSP 限定 `img-src data: ah-inline:; frame-src ah-html: blob: data:`；此外 `HtmlAnnotator/annotator.js:709` 以 `IS_IOS` 判断触控角标尺寸（24px vs 20px）。

因此不能假设原文件不做任何适配就能直接跑在 Android 上，正确方案是**一次轻量、平台中立的上游收口 + 单向镜像同步**：

1. **在 `WebMarkdown` 内引入薄宿主适配层**（极小增量，对 iOS 保持 100% 行为等价）：
   - 统一封装 `AHHost.post(name, payload)` 与 `AHHost.invoke(name, payload): Promise`（iOS 默认直通 `window.webkit.messageHandlers`，Android 由 `WebViewCompat.addDocumentStartJavaScript` 注入受控桥接对象，通过 `WebMessageListener` + 关联请求 ID 实现双向与 Promise 返回）；
   - 将内联图片与沙箱 HTML 的 URL 构造改为可配置前缀（默认保持 iOS 的 `ah-inline://img/` 与 `ah-html://sandbox/`，Android 端配置为独立虚拟 HTTPS 源），并在 `index.html` 的 CSP 中兼容放行该受控虚拟源（依然保持 `default-src 'none'` 严格离线约束）；
   - 将 `HtmlAnnotator/annotator.js` 中的 `IS_IOS` 触控尺寸判断扩展为 `IS_TOUCH`（覆盖 Android 触屏 24px 命中区）。
2. **镜像同步与自动化门禁**：
   - 保持 `ios/AskHuman/Resources/{WebMarkdown,HtmlAnnotator}` 原位不动（零扰动 Xcode 工程），新增 `scripts/sync-mobile-web.mjs` 将其镜像同步至 `android/app/src/main/assets/{WebMarkdown,HtmlAnnotator}`（保留相对路径与所有 LICENSE / NOTICE）；
   - 在 `scripts/lint-repo-invariants.mjs` 新增 `android-web-markdown-sync`、`android-session-mark-vocab`、`android-mark-icons` 门禁；
   - 将 `ios/Tools/web-markdown/*.test.cjs` 正式纳入 `pnpm test`；
   - 扩展英文新增源码注释 lint 覆盖 `.kt` / `.kts`。

### 7.2 Android `WebView` 安全隔离与能力映射

| iOS `WKWebView` 机制 | Android `WebView` 对等设计 | 强安全与工程约束 |
| --- | --- | --- |
| `loadFileURL` 加载 `WebMarkdown` | `androidx.webkit.WebViewAssetLoader` 映射到主文档虚拟源 `https://appassets.askhuman.invalid/web-markdown/` | 规避 `file://` 下 WASM（`codeHighlight.js`）受限，支持精确源隔离。 |
| `WKScriptMessageHandler`（15 事件 + 2 带返回处理器） | `WebViewCompat.addWebMessageListener`（`allowedOriginRules = setOf("https://appassets.askhuman.invalid")`） | **严禁使用 `@JavascriptInterface`**。因 `addWebMessageListener` 会注入所有匹配源的 frame，原生回调**必须同时断言 `isMainFrame == true` 且 `sourceOrigin == "https://appassets.askhuman.invalid"`**；运行前检测 `WebViewFeature.isFeatureSupported(...)`，不支持时优雅降级至原生 `core-markdown`。 |
| `ah-html://sandbox/<token>` 沙箱 HTML 预览 | 独立不可信虚拟源 `https://sandbox.askhuman.invalid/<token>` 经 `shouldInterceptRequest` 内存伺服 + `iframe sandbox="allow-scripts"` | 完整保留 `registerHtml → mountHtml` 握手、租约/revision 校验、以及 `WebPage.swift:811–870` 的严格离线响应 CSP 头与 `Cache-Control: no-store`；与主文档不同源，天然隔离原生桥且禁止任何外网/回环访问。 |
| `ah-inline://img/<assetId>` 内联图片 | 独立受控路径 `https://inline.askhuman.invalid/img/<assetId>` 经 `shouldInterceptRequest` 从 `core-store` 本地缓存伺服 | **按已授权 `assetId` 白名单校验**（与 `render.js` 实际请求路径一致，而非仅按 `inlineRefKey`）；其余全部 URL 在 `shouldInterceptRequest` 与 `shouldOverrideUrlLoading` 中**默认拒绝（deny-by-default）**，阻止任何非预期导航与网络请求。 |
| 独立 Mermaid 渲染器（`MermaidRenderer.swift`） | 独立的轻量离屏 `WebView` 加载 `diagram.html` 串行渲染 SVG（严格模式，失败回退源码） | 完整复刻 iOS 隔离边界，避免大型图表阻塞或拖垮主消息页面。 |
| `WKWebView` 页面池与高度回传 | 预热 1 个空闲 `WebView`（分组消息页上限 4 个活跃实例），`AH.reset()` 复用重置，监听内容高度驱动 Compose 容器自适应 | 处理嵌套滚动与宽表格/代码块横向手势冲突。 |
| 原生划词菜单「添加附注」 | 自定义 `WebView.startActionMode(callback, type)` 注入「添加附注」（M2） | 保持与 `annotations.js` / `notes.js` 相同的 DOM 选区锚点规则（20 条消息附注 / 50 条附件附注 / 300 条总计 / 2000 字符上限）。 |
| 表格布局回归验证 | 沿用 `scripts/table-layout-lab.mjs` 的 13 组用例 × 5 宽度，补充 Android Chromium `WebView` 仪器化验证 | 遵守 `AGENTS.md`：共享表格 CSS/宽度改动必须产出 before/after 对比报告。 |

### 7.3 跨语言共享契约清单

Android 工程通过 Gradle 直接读取并验证以下既有仓库单一真源：

| 资产 / 夹具 | 路径 | Android 消费方式 |
| --- | --- | --- |
| 加密与信封夹具 | `../ios/Fixtures/wire-v1/crypto.json` | `core-protocol` JVM 单测全量通过（含 23 个畸形帧） |
| 85+1 消息样本 | `../ios/Fixtures/wire-v1/messages.json` | `core-protocol` JVM 单测全量往返校验（219 个类型样本 + 3 个独立 `traffic.usage` 样本） |
| 预览截断 / 附件限制 | `../ios/Fixtures/preview-line/cases.json`、`preview-limits/cases.json` | `core-markdown` / `core-protocol` JVM 单测零偏差 |
| 内联引用 / 间距 / HTML / Todo 链接 | `../ios/Fixtures/wire-v1/{inline_ref_keys,inline_spacing,markdown-html,todo_refs}.json` | `core-markdown` JVM 单测 + WebView 集成测试 |
| 消息元素注册表 | `docs/message-elements.json` | 遵循 `phone` 表面契约；`askhuman://todo/` 仅应用内跳转，绝不交由系统 Intent 打开 |
| 会话标记词表、用例与矢量图 | `src/lib/sessionMarkVocab.json`、`sessionMarkCases.json`、`sessionMarkIcons.ts` | 新增 `scripts/gen-session-mark-vocab-kotlin.mjs`（含 `--check`）与矢量图标转换脚本，按 Unicode 标量值精确校验（M3） |
| Agent Logo 与中英文文案 | `ios/Tools/agent-logos/`、`ios/Tools/make-catalog.py` | 复用 SVG 矢量原稿与全部第三方 NOTICE；复用既有双语术语表生成 Android `values/strings.xml` 与 `values-zh-rCN/strings.xml` |

---

## 8. 桌面端、CLI 与文档增量改造清单

遵循 **D11（底层零破坏）** 与 **D12（展示中性化）**：

1. **后端与配置（`src-tauri/src/`）**：
   - 保持 `config.rs` 的 `ChannelsConfig.ios`、`~/.askhuman/ios/`、`channels/ios.rs`（`CHANNEL_ID = "ios"`）、IPC v7 `IosOp` 变体名称与既有回执格式不变。
   - `ios/wire.rs`、`ios/store.rs`、`ios/gateway/mod.rs`：新增可选 `platform`、`bgMqttPush`、`deferSync`、`displayedRequestIds`、`push.deliver`、`push.ack`、`push.unregister`、`push.probe`、`push.probe.ack`；空设备名回退按 `platform` 区分（`Android` / `iPhone` / `Phone`）。
   - `ios/device_icon.rs`：增加 `"android-phone"`、`"android-tablet"`，同步更新 `src/lib/deviceIcons.ts` 与 `AHProtocol/DeviceIcon.swift`。
   - `ios/push.rs` 与 `commands.rs::ios_test`：`RelayHealth` 增量解析 `fcm: bool`；连接测试改为 Provider 感知——当仅启用了 FCM 或仅使用直连 MQTT 时，不再因为缺少 APNs 配置而误报阻断错误。
   - `cli/ios_cmd.rs`、`cli/channel_cmd.rs`：保留 `AskHuman channel ios ...` 全部既有子命令，按需增加 `mobile` 别名并更新帮助文案。
2. **桌面前端（`src/`）**：
   - `src/views/settings/IosJoinApp.vue` / `src/views/setup/IosTile.vue`：安装引导升级为 **iOS（TestFlight） / Android（GitHub Releases APK 二维码与直链）** 双标签；
   - `src/views/settings/IosPairing.vue` / `DeviceIcon.vue`：展示 Android 手机/平板图标，并在设备状态行明确显示真实送达方式（`APNs` / `FCM（已验证）` / `FCM（未验证）` / `后台直连 MQTT` / `混合兜底` / `仅前台`）；
   - `src/i18n/{en,zh}.{secondary,popup}.ts` 与 `src-tauri/src/i18n.rs`：将面向用户的“iPhone / iOS App”文案升级为中性表达（如「手机 App（iOS / Android）」），并在历史记录来源中按实际 `platform` 或设备名展示。
3. **文档（`docs/wiki/`）**：
   - 补充 `android-setup.md` / `android-usage.md`（或升级现有移动配置指南），包含国产 ROM 保活配置要点、APK 安装验证与自编译零中继说明。

---

## 9. 分期里程碑路线（M1 → M2 → M3）

### M1 · 核心收答、富文本渲染与双通道推送闭环（首期可用 APK）

目标：中国大陆与海外 Android 用户都能从 GitHub Releases 安装 `direct` APK，稳定接收加密推送并高质量回答所有提问与确认；同时 `play` 风味编译与权限门禁从 M1 起同步建立。

- **基础设施与协议**：搭建 `android/` 多模块 Gradle 工程（含纯 JVM 核心与 `direct`/`play` 双风味编译及 Manifest 门禁）；实现 `core-protocol`、`core-markdown`、`core-store-api`、`core-transport`、`core-engine` 核心子集与 `android-store`，**100% 通过 `wire-v1` 加密、消息、预览截断与附件限制夹具**。
- **M1 能力协商边界（极其重要）**：严格区分手机上报的 `Hello` 能力位与 Mac 下发的 `Caps` 能力位：
  - M1 手机在 `Hello` 中仅开启已真实实现的能力：`binary`、`compression`、`inlineSnapshot`、`trafficUsage`、`bgMqttPush`（后台冷重连时才置 `deferSync=true`）；**明确保持 `inlineAssets`、`messageRefs`、`sessionMarks`、`leanAgents`、`leanWatch`、`lifecycleResults` 为 `false`/省略**，确保 Mac 网关按既有兼容规则自动做纯文本降级（例如 `todo_refs::flatten`），绝不发 Android M1 尚未实现的交互元素；
  - M1 手机按 `hello.ack.caps` 读取并消费 Mac 下发的 `notes`、`batchNoteAck`、`assetPreview`、`bgMqttPush`、`pushProbe`，对其余 M2/M3 专属 `Caps`（如 `annotations`、`todos`、`newTask`、`watch`、`interject`、`sessionHistory`）暂不暴露入口。
- **配对与多 Mac 管理**：CameraX + ZXing 扫码与粘贴 `ahpair1.` 配对、6 位安全码核对、Keystore 凭据存储、多 Mac 列表/状态/重命名/解绑、本月流量统计与阈值提醒。
- **收件箱与作答**：多 Mac 混排收件箱（项目分组、筛选、未读/草稿标识、Mac 离线时暂时移除）、普通单/多题垂直表单（推荐星标、底部「下一题 → 发送」防误发闸门、答完自动跳转）、权限/Stop 确认页、快捷回复与附带离开/停用指令、留言卡片与批量已读、草稿持久保存与发件箱可靠重试。
- **富文本与基础附件**：接入统一适配后的 `WebMarkdown`（Markdown、表格、代码高亮、Mermaid 独立渲染器、沙箱 HTML 预览）与强隔离 `WebView` 桥；支持接收附件与图片缩略图/原图预览（大图预览 + 按需原图）、以及回复时拍照/选图/选文件上传（≤5 个、各 ≤10 MiB）。
- **推送全链路**：
  - 按夹具先行原则同步更新 `ios/Fixtures/wire-v1/messages.json`、Rust 网关与 Swift 测试注册表，实现 `bgMqttPush`、`Hello.deferSync`、`push.deliver` / `push.ack`、`push.unregister`、`push.probe` / `push.probe.ack` 与 `can_notify` / `wants_follow_notify` 拆分；
  - `direct` 风味实现 `specialUse` 前台服务后台直连 MQTT + Doze 白名单状态检测 + 国产五大 ROM 保活向导 + 真实锁屏推送测试；
  - 平滑双版本升级香港 `askhuman-relay` 支持多 Provider（APNs + FCM HTTP v1、`v2.` 句柄、健康扩展），在 Android 端实现高优 data-only 解密 + 6 步 FCM 送达探针；
  - 桌面端完成 `platform`、Android 图标、APK 安装二维码与送达状态展示改造；`direct` 版内建 GitHub Releases 更新检查（SHA-256 校验）。

### M2 · Agent 控制、离开模式与深度附注/查找

目标：在手机上具备完整的 Agent 远程操控与精准反馈能力，并在 `Hello` 中逐项开启对应能力位。

- **Agents 与任务控制**：Agents 列表（按等待/运行/空闲/结束分组、状态与监督徽章）、会话详情与前台实时观察（Watch，最多 2 路）、空闲/运行中会话发消息/插话/编辑与撤回（含结果不明确认流）、新建任务（工作区/Agent/模型/Skills/权限/附件 + 兼容 API 29 的 `BiometricPrompt` 确认 + 同 `clientMsgId` 幂等重试）、全局与单会话离开模式及一键结束。
- **深度批注与预览**：Markdown 划词附注（原生 `ActionMode` + 附注管理面板 + 锚点跳转）、HTML 预览元素/区域/选字附注（复用 `HtmlAnnotator/annotator.js`）、图片框选/箭头/标记点标注（含回复图片标注）、正文内联本地文件与图片按需预览（`inlineRefKey` + `assetId` 鉴权、代码行号定位与折行切换）、页内查找（跨原生文本 + WebView + 沙箱 iframe）。

### M3 · 全功能对齐、平板适配与生态完备

目标：补齐剩余高频能力并完成 Google Play 正式上架。

- **待办与历史**：独立待办标签（支持各 Mac 源与 Mac 代理的 iCloud 源、新增/编辑/完成/删除/排序/认领态/详情笔记）及请求页内待办操作；本地已答历史与搜索、下拉拉取 Mac 会话历史（分页 8 条）、会话信息弹窗与标题历史（曾用名搜索）。
- **会话标记**：接入 `sessionMarkVocab.json` Kotlin 生成器与 24 个矢量图标，支持头像角标、短标签展示、跨设备编辑（经 `session.edit` 发往归属 Mac）与新建终端任务预填标记。
- **形态、推送扩展与 Play 发布**：折叠屏/平板自适应双栏布局（`WindowSizeClass`）、UnifiedPush 插件式传输实现、完成 `play` 风味（`com.naituw.humaninloop.android.play`）Google Play 上架发布。
- **架构复盘点**：M1/M2 稳定后，基于 Rust / Swift / Kotlin 三端真实维护摩擦度，评估是否将 `crypto + envelope + wire` 抽取为独立 Rust crate（UniFFI）以收敛协议维护成本。

---

## 10. 测试策略、CI 集成与上线验证门禁

### 10.1 自动化测试金字塔与 CI 门禁

1. **纯 JVM 单元测试（`./gradlew :core-protocol:test :core-markdown:test :core-store-api:test :core-transport:test :core-engine:test :core-mock:test`）**：毫秒级校验全部跨语言 Fixtures（加密 / 23 畸形帧 / 219 类型样本 + 3 个 `traffic.usage` / 预览截断 / 附件限制 / 内联引用 / 待办链接 / 会话标记用例）以及 `PhoneEngine` 重连、去重、墓碑、草稿、发件箱与分片状态机。
2. **Rust 网关、Swift 夹具与中继回归测试**：
   - 扩展 `gateway/tests_{reduction,requests,agents,multiplex_p2}.rs` 覆盖暖回前台、后台冷重连 `deferSync`、`!inbox_ready()` 排队清理、ACK 丢失 3 秒降级与 `alert_attempted` 撤回、先解决后迟到警报、旧版 Mac 混连、多 Mac 在席避让、守护进程重启恢复及纯 MQTT 断连后 Follow 补发；
   - 同步通过 `cd ios/Packages/AskHumanKit && swift test`（确保 `MessageFixtureTests` 零回归）；
   - 扩展 `relay/test/` 覆盖 `v1.`/`v2.` 双句柄平滑滚动、APNs/FCM 双 Provider 限流、错误码映射与发布探针。
3. **跨进程真网关集成测试**：复用 `ios/Tools/local-broker` 与真实 Rust `IosGateway` 跑 Android Kotlin 引擎的配对、问答、附件分片与 `bgMqttPush` 端到端互通测试。
4. **静态与合规门禁（M1 起即启用）**：
   - `scripts/lint-repo-invariants.mjs` 校验 `WebMarkdown` 字节同步、会话标记生成文件、图标集与公开仓库卫生；
   - Gradle CI 任务校验 `play` 风味可完整编译，且其 merged `AndroidManifest.xml` 绝不出现 FGS `specialUse` / 忽略电池优化 / 未知来源安装 / 开机自启权限。
5. **Android WebView 仪器化测试**：在模拟器/真机上验证 `WebViewAssetLoader` 下 Pierre WASM 高亮、独立 Mermaid 渲染、沙箱 HTML 隔离（确认子 iframe 与非主 frame 无法访问原生桥）、非白名单导航与资源拦截、表格 5 宽度布局与划词附注。

### 10.2 真机发布门禁（M1 正式发布前必须全部实测过关）

> 每一项均按**具体 ROM、锁屏/亮屏状态与网络类型**分别统计送达率与延迟，不使用掩盖长尾故障的单一总平均数。

| 门禁项 | 实测要求与通过标准 |
| --- | --- |
| **1. 国产五大 ROM 锁屏过夜实测** | 小米（HyperOS）、OPPO（ColorOS）、vivo（OriginOS）、荣耀（MagicOS）、兼容 Android 的华为（EMUI/HarmonyOS 4）真机各测「未配保活」与「按内置向导配置后」两态的锁屏过夜送达率与延迟。 |
| **2. 网络切换与弱网恢复** | Wi-Fi ↔ 4G/5G 切换、Captive Portal、开关 VPN、Broker 短暂重启场景下自动恢复连接，无重复弹窗、无死循环重连，短暂断连不丢 Follow 通知。 |
| **3. 进程生命周期与重启恢复** | 常规后台内存回收后自动重建、系统重启完成首次解锁（`BOOT_COMPLETED`）后恢复直连；用户主动强停/受限或未开通知权限/电池白名单时界面准确提示已降级，不虚报在线。 |
| **4. 大陆“有 GMS 但 FCM 被阻断”验证** | 模拟注册成功但 Google 下行被阻断的手机：探针明确报告未验证且不激活 FCM 生产路由，`direct` 版一键保持/切回直连模式并正常收推，`play` 版清晰提供重试或仅前台模式。 |
| **5. 跨境香港中继实测** | 中国大陆无代理 Mac → 腾讯云香港 `askhuman-relay` → Google FCM → 海外/国际路由 Android 真机端到端收推，覆盖冷启动、OAuth Token 刷新与 APNs/FCM 并发下发。 |
| **6. 协议与混连兼容性** | 同一部 Android 同时配对「新版 Mac + 未升级旧 Mac」，验证新版走 `bgMqttPush`、旧版前台正常且不拖累新版；验证已解决请求在通知栏即时撤回且不被迟到 FCM 复活。 |
| **7. 心跳与耗电基准** | 真机实测对比 60s / 120s / 240s 协商心跳（以及前台主动 30s ping）的整夜电量消耗、射频唤醒次数、断线重连次数与漏推率，确定最终默认后台心跳值。 |
| **8. 签名与双风味隔离** | 验证 `direct` APK 升级安装平滑、`play` AAB merged manifest 零违规权限、两版包名隔离不互覆盖且共用同一中继白名单。 |
