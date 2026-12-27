# Android App Channel Setup

[简体中文](./android-setup.md) | English

Answer Agent questions, inspect live sessions, steer running Agents, and manage Todos from your Android phone with full end-to-end encryption (`wire-v1`).

**Requirements**:

- A computer running AskHuman (macOS / Windows / Linux) and an Android 10 (API 29)+ phone or tablet;
- An MQTT broker (EMQX Cloud Serverless, self-hosted Mosquitto, Cloudflare Workers, or flespi — see [Broker Guide](./ios-broker.en.md));
- **Works with or without Google Play Services**: mainland China and de-Googled devices can use the built-in **Background MQTT** delivery mode (`direct` APK) with full encrypted previews and instant notification withdrawal; GMS devices with Google connectivity can use verified **Google FCM**.

---

## 1. Connect your Broker on Desktop

Open **Settings → Remote control → Multi-Device** and choose an MQTT broker. [Multi-Device Interconnect](./ios-setup.en.md) requires a broker for Android and linked computers. Direct mode is for iOS only. The Android `direct` APK still uses a broker.

On the command line, `AskHuman channel mobile` and `AskHuman channel ios` are equivalent. Supply the broker password through standard input.

```bash
AskHuman channel set mobile --enable --host <host> --username <username> --password-stdin
AskHuman channel test mobile
```

Turn on **Keep this computer reachable** or run `AskHuman config set general.daemonLifecycle keepalive` to keep the service running while idle. See [Linux startup options](./settings.en.md#linux-remote-tasks-and-startup) for automatic and manual startup.

---

## 2. Install the Android App

### Install the `direct` APK from GitHub Releases (recommended)

Download the `direct` APK (`com.naituw.humaninloop.android`) from [GitHub Releases](https://github.com/Naituw/AskHuman/releases). It includes Background MQTT (`FOREGROUND_SERVICE_SPECIAL_USE`), the built-in OEM keepalive guide, optional verified FCM, and SHA-256 verified update checks.

### Google Play Flavor

The `play` flavor (`com.naituw.humaninloop.android.play`) uses verified FCM + foreground MQTT and strips restricted background permissions at manifest level. Its separate application ID ensures Google Play never silently overwrites a sideloaded `direct` installation.

---

## 3. Pair Your Phone

1. On your computer, click **Pair a new phone**. Over SSH, run `AskHuman channel mobile pair` in an interactive terminal to display the QR code.
2. In the Android app, go to **Computers** → **Add a computer** → scan the QR code (local CameraX + ZXing, no GMS required) or paste the `ahpair1.` pairing code.
3. Only if the **6-digit confirmation code** matches on both devices, click **Allow** on your computer or enter `y` in the terminal.

---

## 4. Choose Your Background Delivery Mode

Open **Computers → Push and background delivery** and select a mode.

- **Background MQTT (`direct` APK)**: Uses one lightweight E2EE background MQTT connection (`o=1, fg=0` + `push.deliver`/`push.ack`) without syncing heavy snapshots in the background. Grant notification permission (Android 13+), exempt AskHuman from battery optimization (Doze), and follow the built-in OEM guide for HyperOS/MIUI, EMUI/HarmonyOS 4, ColorOS, OriginOS, or MagicOS. *(HarmonyOS NEXT 5+ is outside the native Android background-delivery guarantee.)*
- **Google FCM (International / GMS)**: Register with the push relay and run the **6-step lock-screen FCM probe**. AskHuman activates FCM routing only after confirming an encrypted probe actually arrives while the phone is backgrounded and locked.
- **UnifiedPush**: Select an installed UnifiedPush distributor (such as ntfy or Sunup) to share a single background connection across apps.

---

## 5. Building from Source

Building the `direct` APK for Background MQTT requires **no Firebase account, no `google-services.json`, and no custom push relay**:

```bash
cd android
./gradlew :app:assembleDirectDebug
```

To enable FCM on a self-built APK, supply your own `android/app/google-services.json` and configure `FCM_PROJECT_ID`, `FCM_CLIENT_EMAIL`, `FCM_PRIVATE_KEY`, and `FCM_ANDROID_PACKAGES` on your self-hosted push relay.
