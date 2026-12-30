import AppIntents
import Foundation
import AHCore

// MARK: - Set Away Mode

struct SetAwayModeIntent: AppIntent {
    static let title: LocalizedStringResource = "Set Away Mode"
    static let description = IntentDescription(
        "Turn Away Mode on, off, or toggle it on paired devices without clearing Pause. Toggle turns Away off if any target device is currently Away.",
        categoryName: "Away & Focus"
    )
    static let openAppWhenRun = false

    @Parameter(title: "Action", default: .toggle)
    var action: AwayActionOption

    @Parameter(title: "Away Note", description: "Optional note included in automatic replies (up to 500 characters). Leave empty to keep an existing note.")
    var note: String?

    @Parameter(title: "Devices", description: "Leave empty to apply to all paired devices.")
    var devices: [PairedDeviceEntity]?

    static var parameterSummary: some ParameterSummary {
        When(\.$action, .equalTo, .off) {
            Summary("\(\.$action) Away Mode on \(\.$devices)")
        } otherwise: {
            Summary("\(\.$action) Away Mode on \(\.$devices)") {
                \.$note
            }
        }
    }

    func perform() async throws -> some IntentResult & ProvidesDialog {
        let service = await IntentRuntime.service()
        let targetIds = devices?.map(\.id)
        let report: AwayCommandReport
        do {
            report = try await service.setAwayMode(
                action: action.toggleAction,
                note: action == .off ? nil : note,
                targetMacIds: targetIds
            )
        } catch {
            throw IntentError.from(error)
        }
        if report.allFailed {
            throw IntentFormatting.awayTotalFailureError(report)
        }
        return .result(dialog: IntentFormatting.awayReportDialog(report))
    }
}

// MARK: - Set Computer Mode

struct SetComputerModeIntent: AppIntent {
    static let title: LocalizedStringResource = "Set Computer Mode"
    static let description = IntentDescription(
        "Replace the current mode on paired devices with Normal, Away, or Paused (including overriding Pause).",
        categoryName: "Away & Focus"
    )
    static let openAppWhenRun = false

    @Parameter(title: "Mode", default: .away)
    var mode: ComputerModeOption

    @Parameter(title: "Away Note", description: "Optional note used when setting Away mode (up to 500 characters). Leave empty to keep an existing note.")
    var note: String?

    @Parameter(title: "Devices", description: "Leave empty to apply to all paired devices.")
    var devices: [PairedDeviceEntity]?

    static var parameterSummary: some ParameterSummary {
        When(\.$mode, .equalTo, .away) {
            Summary("Set \(\.$devices) to \(\.$mode)") {
                \.$note
            }
        } otherwise: {
            Summary("Set \(\.$devices) to \(\.$mode)")
        }
    }

    func perform() async throws -> some IntentResult & ProvidesDialog {
        let service = await IntentRuntime.service()
        let targetIds = devices?.map(\.id)
        let report: AwayCommandReport
        do {
            report = try await service.setComputerMode(
                mode: mode.coreMode, note: mode == .away ? note : nil, targetMacIds: targetIds
            )
        } catch {
            throw IntentError.from(error)
        }
        if report.allFailed {
            throw IntentFormatting.awayTotalFailureError(report)
        }
        return .result(dialog: IntentFormatting.awayReportDialog(report))
    }
}

// MARK: - Native iOS Focus Filter

struct AskHumanFocusFilter: SetFocusFilterIntent {
    static let title: LocalizedStringResource = "AskHuman Focus Filter"
    static let description = IntentDescription(
        "Automatically adjust AskHuman computer mode and urgent notifications while a Focus is active."
    )

    @Parameter(title: "Computer Mode", description: "Leave unchanged to keep current modes. Explicitly selecting Normal or Paused can replace a manual mode.", default: .unchanged)
    var computerMode: FocusComputerModeOption

    @Parameter(title: "Away Note", description: "Optional note included when Focus turns on Away mode.")
    var note: String?

    @Parameter(title: "Devices", description: "Leave empty to apply to all paired devices.")
    var devices: [PairedDeviceEntity]?

    @Parameter(title: "Urgent Notifications", description: "Adjusts this device’s AskHuman urgent notifications preference while Focus is active.", default: .unchanged)
    var urgentNotifications: FocusUrgentOption

    @Parameter(
        title: "Always Return to Normal When Focus Ends",
        description: "Only applies when a Computer Mode is selected. By default, Focus exit only reverts modes turned on by this Focus Filter and preserves manual Away or Pause.",
        default: false
    )
    var alwaysReturnToNormal: Bool

    var displayRepresentation: DisplayRepresentation {
        var parts: [String] = []
        if computerMode != .unchanged {
            let deviceCount = devices?.count ?? 0
            switch computerMode {
            case .away:
                if deviceCount == 1, let name = devices?.first?.name {
                    parts.append(String(localized: "Away on \(name)"))
                } else if deviceCount > 1 {
                    parts.append(String(localized: "Away on \(deviceCount) devices"))
                } else {
                    parts.append(String(localized: "Away on all devices"))
                }
            case .paused:
                if deviceCount == 1, let name = devices?.first?.name {
                    parts.append(String(localized: "Paused on \(name)"))
                } else if deviceCount > 1 {
                    parts.append(String(localized: "Paused on \(deviceCount) devices"))
                } else {
                    parts.append(String(localized: "Paused on all devices"))
                }
            case .normal:
                if deviceCount == 1, let name = devices?.first?.name {
                    parts.append(String(localized: "Normal on \(name)"))
                } else if deviceCount > 1 {
                    parts.append(String(localized: "Normal on \(deviceCount) devices"))
                } else {
                    parts.append(String(localized: "Normal on all devices"))
                }
            case .unchanged:
                break
            }
            if alwaysReturnToNormal {
                parts.append(String(localized: "Return to Normal on exit"))
            } else {
                parts.append(String(localized: "Restore previous mode"))
            }
        }
        switch urgentNotifications {
        case .on: parts.append(String(localized: "Urgent notifications on"))
        case .off: parts.append(String(localized: "Urgent notifications off"))
        case .unchanged: break
        }
        let subtitle = parts.isEmpty ? String(localized: "No changes") : parts.joined(separator: " · ")
        return DisplayRepresentation(
            title: "AskHuman",
            subtitle: IntentDialogHelper.verbatimResource(subtitle)
        )
    }

    func perform() async throws -> some IntentResult {
        let request = FocusFilterRequest(
            computerMode: computerMode.coreChoice,
            note: computerMode == .away ? note : nil,
            targetMacIds: devices?.map(\.id),
            urgentNotifications: urgentNotifications.coreChoice,
            alwaysReturnToNormalOnExit: alwaysReturnToNormal
        )
        let service = await IntentRuntime.service()
        do {
            _ = try await service.applyFocusFilter(request)
            return .result()
        } catch {
            throw IntentError.from(error)
        }
    }
}

// MARK: - Set Session Away

struct SetSessionAwayIntent: AppIntent {
    static let title: LocalizedStringResource = "Set Session Away Mode"
    static let description = IntentDescription(
        "Override Away Mode for a single live Agent session.",
        categoryName: "Away & Focus"
    )
    static let openAppWhenRun = false

    @Parameter(title: "Session", optionsProvider: MutableAgentSessionOptionsProvider())
    var session: AgentSessionEntity

    @Parameter(title: "Mode", default: .away)
    var mode: SessionAwayOption

    @Parameter(title: "Away Note", description: "Optional note used when setting this session to Away.")
    var note: String?

    static var parameterSummary: some ParameterSummary {
        When(\.$mode, .equalTo, .away) {
            Summary("Set \(\.$session) to \(\.$mode)") {
                \.$note
            }
        } otherwise: {
            Summary("Set \(\.$session) to \(\.$mode)")
        }
    }

    func perform() async throws -> some IntentResult & ProvidesDialog {
        let service = await IntentRuntime.service()
        do {
            let confirmed = try await service.setSessionAway(
                macId: session.macId, sessionId: session.sessionId,
                setting: mode.wireSetting, note: mode == .away ? note : nil
            )
            return .result(
                dialog: IntentFormatting.sessionAwayDialog(
                    sessionName: session.title,
                    requested: mode.wireSetting,
                    confirmed: confirmed,
                    sessionId: session.sessionId
                )
            )
        } catch {
            throw IntentError.from(error)
        }
    }
}

// MARK: - Local Urgent Notifications (offline, instant)

struct SetUrgentNotificationsIntent: AppIntent {
    static let title: LocalizedStringResource = "Set Urgent Notifications"
    static let description = IntentDescription(
        "Turn AskHuman’s urgent notifications preference on, off, or toggle it on this device. Delivery during Focus also requires iOS Time Sensitive Notifications permission.",
        categoryName: "Notifications"
    )
    static let openAppWhenRun = false

    @Parameter(title: "Action", default: .toggle)
    var action: UrgentNotificationsActionOption

    static var parameterSummary: some ParameterSummary {
        Summary("\(\.$action) urgent notifications")
    }

    func perform() async throws -> some IntentResult & ReturnsValue<Bool> & ProvidesDialog {
        do {
            let enabled = try await IntentRuntime.setUrgentNotifications(action.toggleAction)
            let dialog: IntentDialog = enabled
                ? "Urgent notifications preference turned on. Delivery during Focus requires iOS Time Sensitive permission."
                : "Urgent notifications turned off."
            return .result(value: enabled, dialog: dialog)
        } catch {
            throw IntentError.from(error)
        }
    }
}

struct GetUrgentNotificationsIntent: AppIntent {
    static let title: LocalizedStringResource = "Get Urgent Notifications"
    static let description = IntentDescription(
        "Check whether AskHuman’s urgent notifications preference is enabled on this device.",
        categoryName: "Notifications"
    )
    static let openAppWhenRun = false

    func perform() async throws -> some IntentResult & ReturnsValue<Bool> & ProvidesDialog {
        let enabled = await IntentRuntime.urgentNotifications()
        let dialog: IntentDialog = enabled
            ? "Urgent notifications preference is on."
            : "Urgent notifications preference is off."
        return .result(value: enabled, dialog: dialog)
    }
}
