import AppKit
import Foundation
import UserNotifications

private struct LauncherConfig: Decodable {
    let exe: String
}

private struct IncomingCommand: Decodable {
    let op: String
    let reqId: Int?
    let id: String?
    let ids: [String]?
    let title: String?
    let subtitle: String?
    let body: String?
    let threadId: String?
    let sound: Bool?
}

private func authStatusString(_ status: UNAuthorizationStatus) -> String {
    switch status {
    case .notDetermined:
        return "notDetermined"
    case .denied:
        return "denied"
    case .authorized:
        return "authorized"
    case .provisional:
        return "provisional"
    @unknown default:
        return "unknown"
    }
}

private let stdoutLock = NSLock()

private func emitJSON(_ object: [String: Any]) {
    guard JSONSerialization.isValidJSONObject(object),
          let data = try? JSONSerialization.data(withJSONObject: object, options: []),
          var line = String(data: data, encoding: .utf8)
    else {
        return
    }
    line.append("\n")
    guard let bytes = line.data(using: .utf8) else { return }
    stdoutLock.lock()
    defer { stdoutLock.unlock() }
    try? FileHandle.standardOutput.write(contentsOf: bytes)
}

private func resolveExecutablePath() -> String? {
    if let url = Bundle.main.url(forResource: "launcher", withExtension: "json"),
       let data = try? Data(contentsOf: url),
       let config = try? JSONDecoder().decode(LauncherConfig.self, from: data),
       !config.exe.isEmpty
    {
        return config.exe
    }
    if let exe = Bundle.main.object(forInfoDictionaryKey: "AskHumanExecutable") as? String,
       !exe.isEmpty
    {
        return exe
    }
    return nil
}

private func launchAskHumanInbox(requestId: String?) {
    guard let exe = resolveExecutablePath() else { return }
    let proc = Process()
    proc.executableURL = URL(fileURLWithPath: exe)
    var args = ["--inbox"]
    if let requestId, !requestId.isEmpty {
        args.append(requestId)
    }
    proc.arguments = args
    proc.standardInput = FileHandle.nullDevice
    proc.standardOutput = FileHandle.nullDevice
    proc.standardError = FileHandle.nullDevice
    try? proc.run()
}

private enum LaunchMode {
    case service
    case oneShotStatus
    case oneShotRequestAuth
    case launcher
}

private func parseLaunchMode() -> LaunchMode {
    let args = CommandLine.arguments
    if args.contains("--notify-service") {
        return .service
    }
    if args.contains("--status") {
        return .oneShotStatus
    }
    if args.contains("--request-auth") {
        return .oneShotRequestAuth
    }
    return .launcher
}

private final class HelperDelegate: NSObject, NSApplicationDelegate, UNUserNotificationCenterDelegate {
    let mode: LaunchMode
    private var handledLaunchNotification = false
    private let commandQueue = DispatchQueue(label: "com.askhuman.inbox-helper.stdin")
    private let stateQueue = DispatchQueue(label: "com.askhuman.inbox-helper.state")
    private var lastReportedStatus: String?

    init(mode: LaunchMode) {
        self.mode = mode
        super.init()
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        let center = UNUserNotificationCenter.current()
        center.delegate = self

        switch mode {
        case .service:
            emitJSON(["event": "ready"])
            startReadingCommands()

        case .oneShotStatus:
            center.getNotificationSettings { settings in
                emitJSON(["status": authStatusString(settings.authorizationStatus)])
                DispatchQueue.main.async { NSApp.terminate(nil) }
            }

        case .oneShotRequestAuth:
            center.requestAuthorization(options: [.alert, .sound, .badge]) { granted, _ in
                center.getNotificationSettings { settings in
                    emitJSON([
                        "granted": granted,
                        "status": authStatusString(settings.authorizationStatus),
                    ])
                    DispatchQueue.main.async { NSApp.terminate(nil) }
                }
            }

        case .launcher:
            // Give macOS a brief runloop window to deliver didReceive if launched from a notification click.
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) { [weak self] in
                guard let self else { return }
                if !self.handledLaunchNotification {
                    launchAskHumanInbox(requestId: nil)
                    NSApp.terminate(nil)
                }
            }
        }
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        switch mode {
        case .service:
            emitJSON(["event": "reopen"])
        case .launcher:
            launchAskHumanInbox(requestId: nil)
        case .oneShotStatus, .oneShotRequestAuth:
            break
        }
        return false
    }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        willPresent notification: UNNotification,
        withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void
    ) {
        var options: UNNotificationPresentationOptions = [.banner, .list]
        if notification.request.content.sound != nil {
            options.insert(.sound)
        }
        completionHandler(options)
    }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        didReceive response: UNNotificationResponse,
        withCompletionHandler completionHandler: @escaping () -> Void
    ) {
        let isDefaultClick = response.actionIdentifier == UNNotificationDefaultActionIdentifier
        let requestId =
            (response.notification.request.content.userInfo["requestId"] as? String)
            ?? response.notification.request.identifier

        if isDefaultClick {
            center.removeAllDeliveredNotifications()
            center.removeAllPendingNotificationRequests()
        }

        switch mode {
        case .service:
            if isDefaultClick {
                emitJSON(["event": "clicked", "id": requestId])
            }
            completionHandler()

        case .launcher:
            handledLaunchNotification = true
            if isDefaultClick {
                launchAskHumanInbox(requestId: requestId)
            }
            completionHandler()
            DispatchQueue.main.async { NSApp.terminate(nil) }

        case .oneShotStatus, .oneShotRequestAuth:
            completionHandler()
        }
    }

    private func reportStatusIfChanged(_ status: String) {
        stateQueue.async {
            if self.lastReportedStatus != status {
                self.lastReportedStatus = status
                emitJSON(["event": "statusChanged", "status": status])
            }
        }
    }

    private func startReadingCommands() {
        commandQueue.async { [weak self] in
            while let line = readLine(strippingNewline: true) {
                guard let self else { break }
                let trimmed = line.trimmingCharacters(in: .whitespacesAndNewlines)
                if trimmed.isEmpty { continue }
                guard let data = trimmed.data(using: .utf8),
                      let cmd = try? JSONDecoder().decode(IncomingCommand.self, from: data)
                else {
                    continue
                }
                self.handleCommand(cmd)
            }
            DispatchQueue.main.async { NSApp.terminate(nil) }
        }
    }

    private func handleCommand(_ cmd: IncomingCommand) {
        let center = UNUserNotificationCenter.current()
        switch cmd.op {
        case "status":
            center.getNotificationSettings { [weak self] settings in
                let status = authStatusString(settings.authorizationStatus)
                self?.stateQueue.async { self?.lastReportedStatus = status }
                var reply: [String: Any] = ["event": "reply", "status": status]
                if let reqId = cmd.reqId { reply["reqId"] = reqId }
                emitJSON(reply)
            }

        case "requestAuth":
            center.requestAuthorization(options: [.alert, .sound, .badge]) { [weak self] granted, _ in
                center.getNotificationSettings { settings in
                    let status = authStatusString(settings.authorizationStatus)
                    self?.reportStatusIfChanged(status)
                    var reply: [String: Any] = [
                        "event": "reply",
                        "granted": granted,
                        "status": status,
                    ]
                    if let reqId = cmd.reqId { reply["reqId"] = reqId }
                    emitJSON(reply)
                }
            }

        case "post":
            guard let id = cmd.id, !id.isEmpty else { return }
            let title = cmd.title ?? "AskHuman"
            let subtitle = cmd.subtitle ?? ""
            let body = cmd.body ?? ""
            let threadId = cmd.threadId ?? ""
            let playSound = cmd.sound ?? false

            let deliver = {
                let content = UNMutableNotificationContent()
                content.title = title
                if !subtitle.isEmpty {
                    content.subtitle = subtitle
                }
                content.body = body
                if !threadId.isEmpty {
                    content.threadIdentifier = threadId
                }
                if playSound {
                    content.sound = .default
                }
                content.userInfo = ["requestId": id]

                let request = UNNotificationRequest(identifier: id, content: content, trigger: nil)
                center.add(request, withCompletionHandler: nil)
            }

            center.getNotificationSettings { [weak self] settings in
                switch settings.authorizationStatus {
                case .authorized, .provisional:
                    self?.reportStatusIfChanged(authStatusString(settings.authorizationStatus))
                    deliver()
                case .notDetermined:
                    center.requestAuthorization(options: [.alert, .sound, .badge]) { granted, _ in
                        center.getNotificationSettings { updated in
                            self?.reportStatusIfChanged(authStatusString(updated.authorizationStatus))
                            if granted {
                                deliver()
                            }
                        }
                    }
                case .denied:
                    self?.reportStatusIfChanged("denied")
                @unknown default:
                    break
                }
            }

        case "clearAll":
            center.removeAllDeliveredNotifications()
            center.removeAllPendingNotificationRequests()

        case "remove":
            let ids = cmd.ids ?? []
            if !ids.isEmpty {
                center.removeDeliveredNotifications(withIdentifiers: ids)
                center.removePendingNotificationRequests(withIdentifiers: ids)
            }

        case "quit":
            DispatchQueue.main.async { NSApp.terminate(nil) }

        default:
            break
        }
    }
}

private let app = NSApplication.shared
app.setActivationPolicy(.accessory)
private let delegate = HelperDelegate(mode: parseLaunchMode())
app.delegate = delegate
app.run()
