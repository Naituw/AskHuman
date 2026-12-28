# iOS app channel setup

[简体中文](./ios-setup.md) | English

Answer your Agent’s questions on your iPhone. Pair several devices with the same phone to see all their questions in one inbox. See [Using the iOS app](./ios-usage.en.md) for what you can do after setup.

**What you need**

- AskHuman on a device running macOS, Windows or Linux, and an iPhone running iOS 17 or later.
- **Direct mode** for iOS and [Android](./android-setup.en.md) on the same Wi-Fi or a reachable private network, or an [MQTT broker](./ios-broker.en.md) for access from other networks. [Linked devices](./ios-usage.en.md#link-another-device) require a broker.
- The public push relay works by default with either connection method. You don’t need an Apple developer account.

Open Settings → **Remote control** → **Multi-Device** and click **Start setup**. You can also click **Set up with an Agent** and send the copied instructions to your Agent. In a terminal or over SSH, `AskHuman channel ios --agent-guide` shows the steps for your system. `AskHuman channel mobile` is an alias for `AskHuman channel ios`.

For iOS or Android without a broker, select **Direct mode** in Settings and click **Check readiness**. From a terminal or over SSH, you can select Direct mode, enable the channel and check the listening port.

```sh
AskHuman config set channels.ios.mode direct
AskHuman channel enable ios
AskHuman channel test ios
AskHuman channel ios status
```

Then skip to step 2. To switch back, select a broker or run `AskHuman config set channels.ios.mode broker`. Pair your phones again after switching connection methods. Aliases, icons and history are preserved.

## 1. Connect a broker

1. Pick one path in the [broker guide](./ios-broker.en.md) (EMQX Cloud Serverless, flespi, Cloudflare Workers or self-hosted Mosquitto) and set it up. When you are done you have:
   - the **host**, a TLS port (default `8883`; `0` for WSS-only brokers such as Cloudflare Workers) and a WSS port (default `8084`; it differs per service, flespi and Cloudflare Workers use `443`);
   - a **username and password**: use letters and digits only for the username; it is also the topic namespace `ah/<username>/`;
   - **access control**: the account may only read and write `ah/<username>/#`. It is required when several people share one broker; the broker guide has the exact steps for each service.
2. In step 1 pick your broker service, fill in the above and click **Test connection**. It connects to the broker and sends itself a message (reporting whether TLS or WSS was used and the round-trip time), asks the push relay for its health, and checks whether this account can read or write topics outside its own. If it can, you get a warning (it never blocks saving or pairing); limit the account to `ah/<username>/#` in the broker's access rules.

From the command line, replace the placeholders and pass the password through standard input. Keep it out of shell history and chat.

```bash
AskHuman channel set ios --enable --host <host> --username <username> --password-stdin
AskHuman channel test ios
```

Under **More settings**, you can change the push relay and the name shown on the phone. The default is the device’s name. To choose a different name on the command line, add `--device-name <name>` to `channel set ios` (`--computer-name` and `--mac-name` remain supported as aliases).

## 2. Install the iPhone app

Install [TestFlight](https://apps.apple.com/app/testflight/id899247664) on the iPhone, then open the [join page](https://naituw.github.io/AskHuman/) linked in step 2. Join the beta, install AskHuman and allow notifications on first launch.
If you chose Direct mode, allow local network access when prompted.

## 3. Pair the phone

1. Click **Pair a new phone** in step 3 or run `AskHuman channel mobile pair` in your own interactive terminal, including over SSH. Keep the QR code and pairing code private. They are **valid for 5 minutes and one use**.
2. On the iPhone, open **Connect** → **Add a device** → **Scan QR code**. You can also paste the pairing code.
3. Compare the **6-digit check codes** shown on the phone and the target device. Only if they match, click **Allow** or answer `y` in the terminal. The phone receives all open requests from this device.

To revoke access, click **Revoke** next to the phone in Settings or run `AskHuman channel mobile revoke <name>`. On the phone, choose **Unpair device** in the device’s details or **Forget all pairings** at the bottom of the Connect tab. After reinstalling the app, you can keep the pairings saved in the iOS Keychain.

## 4. Send a test question

When the page shows **Ready**, click **Send test question** or run `AskHuman channel mobile test-question`. Tap **Received** on the phone within 120 seconds. This test sends a push immediately without calling a model. To test notifications, put the app in the background and send another test.

For other questions, the default is to send a notification after 15 minutes of inactivity on this device. Under **Push timing**, choose 5 minutes or **Immediately** to hear sooner. If idle time is unavailable, as on a headless Linux server, notifications go out immediately. A connected phone’s inbox always updates right away.

## Pair several devices

A phone uses one broker account at a time. On the configured device, open **Connection** → **Copy connection string**. On the second device, choose a broker in step 1, click **Import from another device…**, paste the string and click **Import**. The string contains the broker password. Transfer it privately and clear the clipboard afterward.

Over SSH, run this on the configured device, replacing `HOST` with the second device.

```sh
AskHuman channel ios export | ssh HOST 'AskHuman channel ios import -'
```

Import selects Broker mode. Run `AskHuman channel enable ios` on the second device, then pair the phone with it as in step 3. To share requests between devices, see [Link another device](./ios-usage.en.md#link-another-device).

## Keep this device reachable

The phone shows a paired device as offline when its background service stops. Turn on **Keep this device reachable** to run the service between Agent sessions. This is the same as choosing **Always running** under Settings → General → Menu bar & background → Background service. **Allow creating Agent tasks from phone or IM** keeps it on.

On Linux, `AskHuman doctor` reports whether the service is installed, enabled and supervised. With `systemd --user`, it can start at login. To start at boot and keep it running after logout, you can enable lingering yourself with `loginctl enable-linger`. Without a user service manager, AskHuman uses graphical login autostart where available. If neither is available, run `AskHuman daemon start` after logging in. The service can stay running, but won’t start automatically.

## How it works, and who can see what

```
Agent ─► AskHuman on the device ─┬─ MQTT (TLS/WSS) ─► broker ─► iPhone
                                 ├─ Direct (Wi-Fi or private network) ─► iPhone
                                 └─ push relay ─► APNs ─► iPhone notification
```

- **End-to-end encrypted.** Every pairing creates a pair of keys only that paired device and that phone know. The broker and the push relay see ciphertext and metadata such as "who is online", never your questions or answers. The question summary on the lock screen is encrypted too: the notification extension on the phone decrypts it, and if that fails you only see a generic line.
- **The public push relay only forwards pushes and stores nothing.** It sees the device token and the app's bundle ID when the phone registers for pushes, the encrypted envelope and the handle when a push is sent, and the network address of each request (used only in memory to limit abuse, never written to a log; Tencent Cloud's own access logs are separate). The Apple push key lives only in the relay's cloud function; the paired device holds no Apple key. See the [privacy policy](https://naituw.github.io/AskHuman/privacy/).

## Troubleshooting

| Symptom | What to do |
|---|---|
| Direct mode cannot connect | Check local network permission on iOS and the port shown by `AskHuman channel ios status`. Allow that port through the device’s firewall on your private network. If discovery fails, enter a reachable hostname or IP in Direct mode settings and scan a fresh QR code |
| Settings say "Broker not connected" | Click **Test connection**. If TLS is blocked, check the WSS port for your broker. For an authentication failure, check the password and access rules |
| Questions arrive while the app is open, but no pushes | Check the system notification permission; look for "push is no longer valid" under the phone in AskHuman Settings on the paired device; open `https://askhuman-relay.maipo.me/v1/health`, which should return `"apns":true` |
| A notification is late | Check whether “This device has been idle for …” is increasing. Keyboard or mouse activity resets the timer. Set **Push timing** to **Immediately** or open the app to see all pending questions |
| Pushes arrive with a generic text only | The notification extension could not decrypt: make sure both sides share the same pairing; after reinstalling the app pair again or keep the old pairings |
| The phone reports a clock mismatch | Messages have a ±15 minute replay window. Check the date and time on the phone and the paired device |
| The paired device appears offline | Check that it is awake, connected and running the background service. See [Keep this device reachable](#keep-this-device-reachable) |
| You want to remove a paired device | Unpair it on the phone and revoke the phone on that device |

## Advanced

Building the app yourself (with your own Apple developer account and bundle ID) and running your own push relay: see [Advanced: your own build and push relay](./ios-self-hosting.en.md).
