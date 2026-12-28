# Android App 渠道配置

简体中文 | [English](./android-setup.en.md)

Agent 在设备上提问，你在 Android 手机上回答。多台设备可以和同一部手机配对，问题混排在同一个收件箱，全程端到端加密（`wire-v1`）。

**需要准备**：

- 一台装有新版 AskHuman 的设备（macOS / Windows / Linux）与一部 Android 10（API 29）及以上手机；
- **免 Broker 直连模式**（同 Wi-Fi 或 Tailscale / Surge / WireGuard 等私有网络，零账号、30 秒扫码直连，支持 mDNS/NSD 自动发现与固定域名/IP），**或**一个自备的 MQTT Broker（跨网使用：国内推荐 EMQX Cloud Serverless 杭州节点或自建 Mosquitto，海外可用 Cloudflare Workers / flespi，见 [Broker 要求与选择](./ios-broker.md)）；
- **无需 Google Play 服务、无需代理、无需企业账号**：中国大陆机型可直接开启内置「后台 MQTT / 后台直连保活」稳定接收加密推送与实时撤回；海外 / GMS 机型可使用验证后的 Google FCM；已使用 ntfy / Sunup / NextPush 的用户可直接启用 **UnifiedPush**（双风味通用、无需公共中继）。

---

## 1. 在设备端选择连接方式（直连或 Broker）

在「设置 → 远程控制 → 多设备互联」中选择**直连模式**（同 Wi-Fi / 私有网络免 Broker）或 MQTT Broker，详见[移动端配置](./ios-setup.md)。同一部 Android 手机支持同时配对多台直连设备，也可与 Broker 设备混合共存；只有「关联设备」仍需使用 Broker。

命令行支持 `AskHuman channel mobile` 和等价的 `AskHuman channel ios`。

**直连模式（免 Broker，同网 / Tailnet 推荐）：**

```bash
AskHuman config set channels.ios.mode direct
AskHuman channel enable mobile
AskHuman channel test mobile
AskHuman channel mobile status
```

**Broker 模式（跨网 / 蜂窝网络）：**请通过标准输入提供 Broker 密码。当手机与已配对设备处于同一局域网或 Tailnet 且 App 在前台时，Android 会自动协商端到端加密的**局域网直连加速**（零 Broker 流量计费），支持直接预览来源设备上的 `localhost` 本地开发网页（跨网时可按需回退 Broker 隧道）与大型 HTML 附件内容块增量下载，切到蜂窝网络或退入后台时无缝回退到 Broker。

```bash
AskHuman channel set mobile --enable --host <主机> --username <用户名> --password-stdin
AskHuman channel test mobile
```

开启「保持本机随时可连接」或运行 `AskHuman config set general.daemonLifecycle keepalive`，让服务在本机空闲时继续运行。Linux 的自动启动和手动启动方式见 [Linux 远程任务与后台启动](./settings.md#linux-远程任务与后台启动)。

---

## 2. 安装 Android App

### 方式 A：直接安装 GitHub Releases APK（推荐，尤其适合中国大陆用户）

1. 从 [GitHub Releases](https://github.com/Naituw/AskHuman/releases) 下载 `direct` 风味 APK（包名 `com.naituw.humaninloop.android`）。
2. 该版本同时包含**后台 MQTT**、**国产 ROM 保活向导**、**可选 Google FCM** 与应用内 SHA-256 更新检查，无 GMS 机型也能零障碍运行。

### 方式 B：Google Play 版（规划中）

`play` 风味（包名 `com.naituw.humaninloop.android.play`）专为海外 GMS 环境设计，支持验证后的 **Google FCM** 与 **UnifiedPush**，遵循 Google Play 后台权限政策，采用独立包名防止 Play 商店静默覆盖已安装的 `direct` 版。

---

## 3. 配对手机

1. 在目标设备打开「设置 → 远程控制 → 多设备互联」点击 **配对新手机**。使用 SSH 时，在交互式终端里运行 `AskHuman channel mobile pair` 显示二维码。
2. 手机端打开 AskHuman → **互联** 标签 → **添加设备** → 扫描二维码（无需 GMS，内置本地扫码）或粘贴 `ahpair1.` 配对码。
3. 核对两端显示的 **6 位确认码**，一致后在目标设备点击 **允许** 或在终端输入 `y`。
4. 配对完成后，弹窗会按当前安装包风味、系统机型与已安装的 UnifiedPush 分发器自动推荐锁屏后台送达方式，可直接一键开启通知权限与后台送达。

---

## 4. 配置后台通知送达

在手机端「互联 → 推送与后台送达」中按网络环境选择：

### 中国大陆 / 无 GMS / 不挂全局代理（推荐：后台 MQTT）

1. 选择 **后台 MQTT** 模式，授予通知权限（Android 13+）与忽略电池优化（Doze 白名单，否则锁屏后系统可能延迟网络）。
2. 按 App 内置的 **国产 ROM 保活向导**（覆盖小米 HyperOS/MIUI、华为 EMUI/HarmonyOS 4、OPPO ColorOS、vivo OriginOS、荣耀 MagicOS）开启自启动与无限制后台运行。
3. 退回桌面并锁屏，在已配对设备上点击「发送测试问题」验证锁屏实时送达与已处理撤回。

> 注：HarmonyOS NEXT（5+）因非标准 Android 运行环境，不在原生 Android 后台常驻保活承诺范围内。

### 海外 / 可直连 Google 的 GMS 设备（推荐：Google FCM）

1. 选择 **Google FCM**（或在 `direct` 版中选择 **混合兜底**）。
2. 点击 **测试 Google FCM 送达**，按提示在倒计时内切回桌面并锁屏；App 只有在锁屏后台真实解密收到加密探针后才会激活 FCM 路由，避免大陆“能注册但收不到推送”的静默丢消息陷阱。
3. 若 60 秒探针未达，App 会提示保持或切回「后台 MQTT」（`play` 版提供重试或仅前台模式）。

### 共享单一后台长连接（推荐多开源 App / 自建用户：UnifiedPush）

如果你手机上已经在运行 **ntfy**、**Sunup（Mozilla Autopush）** 或 **NextPush** 等 UnifiedPush 分发器（例如同时用于 Element、Mastodon、Nextcloud、Molly），可以启用 **UnifiedPush** 让所有 App 共享一条后台连接，**无需 Google Play 服务，也不依赖 AskHuman 公共推送中继**（`direct` 与 `play` 双版本均支持）。

已配对设备会采用 **IETF RFC 8291 (`aes128gcm`)** 外层加密包裹 AskHuman 已认证内层密文，直接 HTTP POST 到你的分发器端点——推送服务器对通知内容与标题完全不可见。

#### 配置步骤

1. 在 Android 上安装并配好任意一款 UnifiedPush 分发器（见下方推荐），并**为该分发器 App 开启电池不优化与自启动**。
2. 在 AskHuman 手机端打开 **互联 → 推送与后台送达**，选择 **UnifiedPush**。
3. 在下方 **UnifiedPush** 卡片中选择分发器并点击 **注册分发器**，等待状态变为 **端点已注册**（AskHuman 会自动把端点与 Keystore 托管的 P-256 公钥同步给所有在线且已升级的新版设备）。
4. 在 **验证 UnifiedPush 送达** 卡片中点击 **12 秒后发送测试通知**，立即切回桌面并锁屏；待锁屏收到加密测试通知并回传确认后，状态即变为 **UnifiedPush 已验证**（设备端多设备列表同步显示 `UnifiedPush（已验证）`）。

#### 常见分发器配置要点

- **自建 ntfy（最推荐，国内与私有网络最稳）**
  1. 在你的公网服务器、家庭 NAS 或 Tailnet 主机部署 [ntfy](https://docs.ntfy.sh/)（例如 Docker）：
     ```bash
     docker run -d --name ntfy --restart unless-stopped \
       -p 2586:80 \
       -e NTFY_BASE_URL="https://ntfy.example.com" \
       -e NTFY_BEHIND_PROXY="true" \
       -e NTFY_UPSTREAM_BASE_URL="" \
       binwiederhier/ntfy serve
     ```
     > 如果只在家庭局域网或 Tailnet（如 `http://ntfy.home.arpa:2586` 或 `http://ntfy.tailnet.ts.net:2586`）内使用且未挂反向代理，AskHuman 允许私有局域网与 Tailnet 网段的明文 `http://`（内层载荷仍为 RFC 8291 + AskHuman 双层端到端加密）。
  2. 在手机上安装 **ntfy**（建议从 F-Droid / GitHub 获取以启用内置 WebSocket 直连，不依赖 FCM），在 ntfy 设置里将 **默认服务器** 改为你的自建地址，并授予 ntfy 电池优化白名单。
  3. 回到 AskHuman 选择 `io.heckel.ntfy` 注册并完成锁屏测试。
- **公有 ntfy（`https://ntfy.sh`）**
  - 零自建开箱即用；但受公共速率限制影响，且中国大陆直连稳定性不如自建服务器。
- **Sunup（Mozilla Autopush）**
  - 无需注册账号、无需自建服务器，走 Mozilla 推送通道；AskHuman 已完整实现 RFC 8291 `aes128gcm`，可直接兼容 Sunup。

#### 安全策略与常见问题排查

- **URL 防 SSRF 策略**：出于安全考虑，已配对设备仅直连 **`https://`** 以及**私有局域网 / Tailnet 网段 `http://`**，并严格禁止 `localhost` / 回环地址 / 云元数据地址 / 公网明文 `http://` 以及 HTTP 30x 跳转。如果分发器返回不受支持的地址，界面会明确提示。
- **测试超时或收不到**：先确认**已配对设备本身可以访问**你的 UnifiedPush 服务器（例如自建内网 ntfy 时设备需在同一局域网或 Tailnet）；再检查分发器 App 是否已关闭省电优化并保持连接。
- **失效自动提醒**：如果分发器服务端返回 `404` / `410 Gone`，已配对设备会标记推送失效并通知手机重新注册。

---

## 5. 从源码自行编译

从源码编译 `direct` APK 且使用 **后台 MQTT** 或 **UnifiedPush** 时，**不需要 Firebase 账号、不需要 `google-services.json`、也不需要自建推送中继**：

```bash
cd android
./gradlew :app:assembleDirectDebug
# 输出位于 android/app/build/outputs/apk/direct/debug/app-direct-debug.apk
```

如需为自编译 APK 启用 FCM，请创建自己的 Firebase 项目，将 `google-services.json` 放入 `android/app/`，并在自建推送中继（见 [自建中继说明](./ios-self-hosting.md)）中配置 `FCM_PROJECT_ID`、`FCM_CLIENT_EMAIL`、`FCM_PRIVATE_KEY` 与 `FCM_ANDROID_PACKAGES`。
