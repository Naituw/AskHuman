# Android App Channel Setup

[简体中文](./android-setup.md) | English

Answer Agent questions, inspect live sessions, steer running Agents, and manage Todos from your Android phone with full end-to-end encryption (`wire-v1`).

**Requirements**:

- A computer running AskHuman (macOS / Windows / Linux) and an Android 10 (API 29)+ phone or tablet;
- An MQTT broker (EMQX Cloud Serverless, self-hosted Mosquitto, Cloudflare Workers, or flespi — see [Broker Guide](./ios-broker.en.md));
- **Works with or without Google Play Services**: mainland China and de-Googled devices can use the built-in **Background Direct MQTT** delivery mode (`direct` APK) with full encrypted previews and instant notification withdrawal; GMS devices with Google connectivity can use verified **Google FCM**.

---

## 1. Connect your Broker on Desktop

Android shares the same Multi-Device Interconnect setup as iOS (Settings → **Remote control** → **Multi-Device Interconnect**; see [Mobile Setup](./ios-setup.en.md)). CLI commands support both `AskHuman channel ios` and the alias `AskHuman channel mobile`:

```bash
AskHuman channel set mobile --enable --host <host> --username <username> --password-stdin
AskHuman channel test mobile
```

Enable **Keep this Mac reachable** (`general.daemonLifecycle = keepalive`) if you want your computer to remain reachable while idle.

---

## 2. Install the Android App

### Direct APK from GitHub Releases (Recommended)

Download the `direct` APK (`com.naituw.humaninloop.android`) from [GitHub Releases](https://github.com/Naituw/AskHuman/releases). It includes Background Direct MQTT (`FOREGROUND_SERVICE_SPECIAL_USE`), the built-in OEM keepalive guide, optional verified FCM, and SHA-256 verified update checks.

### Google Play Flavor

The `play` flavor (`com.naituw.humaninloop.android.play`) uses verified FCM + foreground MQTT and strips restricted background permissions at manifest level. Its separate application ID ensures Google Play never silently overwrites a sideloaded `direct` installation.

---

## 3. Pair Your Phone

1. On your computer, click **Pair new phone** (or run `AskHuman channel mobile pair`).
2. In the Android app, go to **Macs** → **Add Mac** → scan the QR code (local CameraX + ZXing, no GMS required) or paste the `ahpair1.` pairing code.
3. Verify that the **6-digit confirmation code** matches on both devices, then tap **Allow** on your computer.

---

## 4. Choose Your Background Delivery Mode

Open **Macs → Delivery & Background Push**:

- **Background Direct MQTT (`direct` APK)**: Uses one lightweight E2EE background MQTT connection (`o=1, fg=0` + `push.deliver`/`push.ack`) without syncing heavy snapshots in the background. Grant notification permission (Android 13+), exempt AskHuman from battery optimization (Doze), and follow the built-in OEM guide for HyperOS/MIUI, EMUI/HarmonyOS 4, ColorOS, OriginOS, or MagicOS. *(HarmonyOS NEXT 5+ is outside the native Android background-delivery guarantee.)*
- **Google FCM (International / GMS)**: Register with the push relay and run the **6-step lock-screen FCM probe**. AskHuman activates FCM routing only after confirming an encrypted probe actually arrives while the phone is backgrounded and locked.
- **UnifiedPush**: Select an installed UnifiedPush distributor (such as ntfy or Sunup) to share a single background connection across apps.

---

## 5. Building from Source

Building the `direct` APK for Background Direct MQTT requires **no Firebase account, no `google-services.json`, and no custom push relay**:

```bash
cd android
./gradlew :app:assembleDirectDebug
```

To enable FCM on a self-built APK, supply your own `android/app/google-services.json` and configure `FCM_PROJECT_ID`, `FCM_CLIENT_EMAIL`, `FCM_PRIVATE_KEY`, and `FCM_ANDROID_PACKAGES` on your self-hosted push relay.
