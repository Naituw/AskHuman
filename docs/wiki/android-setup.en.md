# Android App Channel Setup

[简体中文](./android-setup.md) | English

Answer Agent questions, inspect live sessions, steer running Agents, and manage Todos from your Android phone with full end-to-end encryption (`wire-v1`).

**Requirements**:

- A device running AskHuman (macOS / Windows / Linux) and an Android 10 (API 29)+ phone or tablet;
- **Direct mode (no broker)** on the same Wi-Fi or a reachable private network (Tailscale / Surge / WireGuard — automatic mDNS/NSD discovery plus optional fixed hostname/IP), **or** an MQTT broker for access across networks (EMQX Cloud Serverless, self-hosted Mosquitto, Cloudflare Workers, or flespi — see [Broker Guide](./ios-broker.en.md));
- **Works with or without Google Play Services**: mainland China and de-Googled devices can use the built-in background keepalive delivery mode (`direct` APK — works over both Direct TCP and Broker MQTT) with full encrypted previews and instant notification withdrawal; GMS devices with Google connectivity can use verified **Google FCM**; users running ntfy, Sunup, or NextPush can use **UnifiedPush** on both flavors with zero public relay dependency.

---

## 1. Choose Direct Mode or a Broker on Desktop

Open **Settings → Remote control → Multi-Device** and choose **Direct mode** (same Wi-Fi / private network, no broker account needed) or an MQTT broker. See [Multi-Device Interconnect](./ios-setup.en.md). One Android phone can pair with multiple Direct devices and mix Direct and Broker devices simultaneously; only **Linked devices** still require a broker.

On the command line, `AskHuman channel mobile` and `AskHuman channel ios` are equivalent.

**Direct mode (no broker, LAN / Tailnet):**

```bash
AskHuman config set channels.ios.mode direct
AskHuman channel enable mobile
AskHuman channel test mobile
AskHuman channel mobile status
```

**Broker mode (cross-network / cellular):** supply the broker password through standard input. When the phone and paired device are on the same LAN or Tailnet in the foreground, Android automatically upgrades traffic onto an encrypted **Direct LAN** channel (zero broker traffic billing), supports tunneling `localhost` dev server previews directly to Android WebView (with optional broker fallback away from LAN) plus content-defined delta downloads for large HTML attachments, and falls back seamlessly to the broker when switching networks or entering the background.

```bash
AskHuman channel set mobile --enable --host <host> --username <username> --password-stdin
AskHuman channel test mobile
```

Turn on **Keep this device reachable** or run `AskHuman config set general.daemonLifecycle keepalive` to keep the service running while idle. See [Linux startup options](./settings.en.md#linux-remote-tasks-and-startup) for automatic and manual startup.

---

## 2. Install the Android App

### Install the `direct` APK from GitHub Releases (recommended)

Download the `direct` APK (`com.naituw.humaninloop.android`) from [GitHub Releases](https://github.com/Naituw/AskHuman/releases). It includes Background MQTT (`FOREGROUND_SERVICE_SPECIAL_USE`), the built-in OEM keepalive guide, optional verified FCM, and SHA-256 verified update checks.

### Google Play Flavor

The `play` flavor (`com.naituw.humaninloop.android.play`) uses verified **Google FCM** or **UnifiedPush** + foreground MQTT and strips restricted background permissions at manifest level. Its separate application ID ensures Google Play never silently overwrites a sideloaded `direct` installation.

---

## 3. Pair Your Phone

1. On your target device, click **Pair a new phone**. Over SSH, run `AskHuman channel mobile pair` in an interactive terminal to display the QR code.
2. In the Android app, go to **Connect** → **Add a device** → scan the QR code (local CameraX + ZXing, no GMS required) or paste the `ahpair1.` pairing code.
3. Only if the **6-digit confirmation code** matches on both devices, click **Allow** on the target device or enter `y` in the terminal.
4. Once pairing finishes, the sheet automatically detects your APK flavor, OEM ROM, and installed UnifiedPush distributors so you can enable background lock-screen delivery in one step.

---

## 4. Choose Your Background Delivery Mode

Open **Connect → Push and background delivery** and select a mode.

- **Background MQTT (`direct` APK)**: Uses one lightweight E2EE background MQTT connection (`o=1, fg=0` + `push.deliver`/`push.ack`) without syncing heavy snapshots in the background. Grant notification permission (Android 13+), exempt AskHuman from battery optimization (Doze), and follow the built-in OEM guide for HyperOS/MIUI, EMUI/HarmonyOS 4, ColorOS, OriginOS, or MagicOS. *(HarmonyOS NEXT 5+ is outside the native Android background-delivery guarantee.)*
- **Google FCM (International / GMS)**: Register with the push relay and run the **6-step lock-screen FCM probe**. AskHuman activates FCM routing only after confirming an encrypted probe actually arrives while the phone is backgrounded and locked.
- **UnifiedPush (`direct` & `play`)**: Share a single background push connection through an installed distributor (**ntfy**, **Sunup / Mozilla Autopush**, **NextPush**, **Conversations**, etc.) with **no Google Play Services and no AskHuman push relay required**. Your paired device encrypts each AskHuman notification with **IETF RFC 8291 (`aes128gcm`)** and POSTs directly to your distributor endpoint so the push server sees only ciphertext.

### Setting Up UnifiedPush (ntfy / Sunup / NextPush)

1. Install a UnifiedPush distributor on Android and **exempt the distributor app from battery optimization** (and allow autostart on OEM ROMs).
2. In AskHuman on Android, open **Connect → Push and background delivery** and select **UnifiedPush**.
3. In the **UnifiedPush** card, pick your distributor and tap **Register with distributor**. Once the status shows **Endpoint registered**, AskHuman automatically syncs the endpoint and Keystore-backed P-256 subscription keys (`p256dh` / `auth`) to every online paired device that supports `unifiedPush`.
4. In **Verify UnifiedPush delivery**, tap **Send test in 12 seconds**, leave the app, and lock the screen immediately. After the encrypted probe arrives on the lock screen and acknowledges back, delivery switches to **UnifiedPush Verified** (matching `UnifiedPush (Verified)` in Desktop Multi-Device settings).

#### Distributor Notes

- **Self-hosted ntfy (recommended for reliability & private networks)**:
  ```bash
  docker run -d --name ntfy --restart unless-stopped \
    -p 2586:80 \
    -e NTFY_BASE_URL="https://ntfy.example.com" \
    -e NTFY_BEHIND_PROXY="true" \
    -e NTFY_UPSTREAM_BASE_URL="" \
    binwiederhier/ntfy serve
  ```
  Install **ntfy** (from F-Droid or GitHub so it uses direct WebSocket instead of FCM), set your server as the default server in ntfy, and grant ntfy battery exemption. Plain `http://` endpoints are accepted for private LAN and Tailnet hosts (for example `http://ntfy.home.arpa:2586` or `http://ntfy.tailnet.ts.net:2586`) because the payload is still end-to-end encrypted with RFC 8291 + AskHuman AEAD.
- **Public ntfy (`https://ntfy.sh`)**: Zero self-hosting required; subject to public rate limits.
- **Sunup (Mozilla Autopush)**: Account-free Mozilla push distributor; natively compatible thanks to AskHuman's RFC 8291 `aes128gcm` support.

#### Endpoint Security & Troubleshooting

- **SSRF policy**: Paired devices only POST directly to `https://` endpoints and private LAN / Tailnet `http://` endpoints. Loopback (`localhost`, `127.0.0.0/8`, `::1`), link-local / cloud metadata addresses, public plaintext `http://`, embedded credentials, and HTTP 30x redirects are strictly blocked.
- **Probe timed out**: Verify your paired device can reach the UnifiedPush server (e.g., same LAN or Tailnet for private ntfy) and that the distributor app stays connected while the phone is locked.
- **Expired subscriptions**: If the endpoint returns `404` or `410 Gone`, the paired device marks push as gone and prompts Android to re-register.

---

## 5. Building from Source

Building the `direct` APK for **Background MQTT** or **UnifiedPush** requires **no Firebase account, no `google-services.json`, and no custom push relay**:

```bash
cd android
./gradlew :app:assembleDirectDebug
```

To enable FCM on a self-built APK, supply your own `android/app/google-services.json` and configure `FCM_PROJECT_ID`, `FCM_CLIENT_EMAIL`, `FCM_PRIVATE_KEY`, and `FCM_ANDROID_PACKAGES` on your self-hosted push relay.
