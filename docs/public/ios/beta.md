---
title: AskHuman Mobile Beta
lang: en
---
# AskHuman Mobile Beta

[简体中文](../beta-zh/) · [Privacy policy](../privacy/)

Use your iPhone to answer questions from Agents running on your computer. You need macOS, Windows or Linux on the computer and iOS 17 or later on the iPhone.

## 1. Install AskHuman on your computer

Install [Node.js LTS](https://nodejs.org/en/download) if needed, then run these commands in a terminal.

```bash
npm install -g askhuman@latest
AskHuman setup
```

Connect the Agents you use in the wizard. You can skip other messaging tools. Restart any open Agent sessions afterward to load the integration.

On a Linux server without a desktop, use `AskHuman setup --text` to configure Multi-Device Interconnect in the terminal. You can pair later over SSH.

## 2. Choose a connection

Run `AskHuman --settings`, open **Remote control → Multi-Device** and click **Start setup**.

- **Direct mode** connects your iPhone to the computer over the same Wi-Fi or a private network, without a broker. Choose **Check readiness**. Push notifications can still use the public relay.
- **Broker mode** works across networks. You also need this mode to link computers or connect an Android device. Choose an [MQTT broker](https://github.com/Naituw/AskHuman/blob/main/docs/wiki/ios-broker.en.md), enter the host, username and password, then click **Test connection**. Restrict the account to reading and writing `ah/<username>/#`.

Keep the computer awake and online. Turn on **Keep this computer reachable** if you want the background service to keep running when your Agents are idle.

Prefer to let your Agent help? Click **Set up with an Agent** and send it the copied text.

## 3. Install the iPhone app

Install [TestFlight](https://apps.apple.com/app/testflight/id899247664) on your iPhone. Open [the join page](https://naituw.github.io/AskHuman/) or scan the QR code in step 2 of the setup card. Join the beta, install AskHuman and allow notifications.

## 4. Pair the phone

1. On the computer, click **Pair a new phone** in step 3 of the card or run `AskHuman channel mobile pair` in an interactive terminal.
2. On the iPhone, open **Computers → Add a computer** and scan the pairing QR code. The code expires after five minutes.
3. Compare the **six-digit codes** on both devices. If they match, click **Allow** on the computer or confirm in the terminal.

## 5. Test answers and notifications

Click **Send test question** or run `AskHuman channel mobile test-question`. Answer on your phone to test the connection without making a model call.

To test notifications, send another test question with the app in the background. Test questions trigger a push immediately. For other questions, the default **Push timing** waits until the computer has been idle for 15 minutes. If the computer cannot detect input activity, notifications go out immediately. The inbox does not wait for this timer.

If something fails, check the [troubleshooting list](https://github.com/Naituw/AskHuman/blob/main/docs/wiki/ios-setup.en.md#troubleshooting). To report a problem, use Beta Feedback in TestFlight or [open an issue](https://github.com/Naituw/AskHuman/issues). Include both app versions and hide passwords, connection strings and pairing codes.

Want to build the app yourself or run your own push relay? See the [advanced guide](https://github.com/Naituw/AskHuman/blob/main/docs/wiki/ios-self-hosting.en.md).
