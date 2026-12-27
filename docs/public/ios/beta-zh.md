---
title: AskHuman Mobile 内测
lang: zh-Hans
---
# AskHuman Mobile 内测

[English](../beta/) · [隐私政策](../privacy-zh/)

在 iPhone 上回答电脑上 Agent 的提问。你需要一台运行 macOS、Windows 或 Linux 的电脑，以及一部运行 iOS 17 或更高版本的 iPhone。

## 1. 在电脑上安装 AskHuman

如果还没有 Node.js，请先安装 [Node.js LTS](https://nodejs.org/zh-cn/download)。然后在终端执行以下命令。

```bash
npm install -g askhuman@latest
AskHuman setup
```

在向导里接入你使用的 Agent，其他聊天工具可以先跳过。完成后重启已打开的 Agent 会话，让接入生效。

如果 Linux 服务器没有图形桌面，可以运行 `AskHuman setup --text`，在终端里配置多设备互联，稍后通过 SSH 配对。

## 2. 选择连接方式

运行 `AskHuman --settings` 打开设置，进入「远程控制」→「多设备互联」，点击「开始设置」。

- **直连模式**适用于 iPhone 和电脑在同一 Wi-Fi 或私有网络上的情况，无需 Broker。选择「检查直连状态」。推送通知仍可使用公共中继。
- **Broker 模式**适用于跨网络连接。关联电脑或连接 Android 设备也需要这种模式。选择 [MQTT Broker](https://github.com/Naituw/AskHuman/blob/main/docs/wiki/ios-broker.md)，填写主机、用户名和密码，点击「测试连接」。将账号的读写权限限制在 `ah/<用户名>/#`。

使用期间请保持电脑在线、唤醒。如果希望 Agent 空闲时后台服务也常驻，可以开启「保持此电脑随时可连接」。

想让 Agent 帮忙？点击「交给 Agent 配置」，把复制的文字发给它。

## 3. 安装手机 App

在 iPhone 上安装 [TestFlight](https://apps.apple.com/app/testflight/id899247664)，打开[加入页面](https://naituw.github.io/AskHuman/)或扫描设置卡片第 2 步的二维码。加入测试，安装 AskHuman，并允许通知。

## 4. 配对手机

1. 在电脑上点击卡片第 3 步的「配对新手机」，或在交互式终端运行 `AskHuman channel mobile pair`。
2. 在 iPhone 上打开「电脑」→「添加电脑」，扫描配对二维码。二维码有效期为 5 分钟。
3. 核对两台设备上的 **6 位确认码**。如果一致，在电脑上点击「允许」或在终端里确认。

## 5. 测试收答和通知

点击「发送测试问题」或运行 `AskHuman channel mobile test-question`，然后在手机上回答。这个测试不会调用模型。

想测通知，可以把手机上的 AskHuman 切到后台，再发一次测试问题。测试问题会立即推送。其他问题默认等电脑空闲 15 分钟再推送，可以在「推送时机」里调整。电脑无法检测输入活动时会立即推送。手机收件箱不受这个等待时间限制。

遇到问题，先看[排查清单](https://github.com/Naituw/AskHuman/blob/main/docs/wiki/ios-setup.md#排查)。要反馈问题，可以用 TestFlight 的 Beta 版反馈，或[提交 issue](https://github.com/Naituw/AskHuman/issues)。请附上两端版本号，遮住密码、连接串和配对码。

想自己编译 App 或自建推送中继？见[进阶指南](https://github.com/Naituw/AskHuman/blob/main/docs/wiki/ios-self-hosting.md)。
