import AppIntents
import Foundation
import AHCore

// MARK: - Set Away Mode

struct SetAwayModeIntent: AppIntent {
    static let title: LocalizedStringResource = "Set Away Mode"
    static let description = IntentDescription(
        "Turn Away Mode on, off, or toggle it on paired devices without clearing Pause.",
        categoryName: "Away & Focus"
    )
    static let openAppWhenRun = false

    @Parameter(title: "Action", default: .toggle)
    var action: AwayActionOption

    @Parameter(title: "Away Note", description: "Optional note included in automatic replies (up to 500 characters).")
    var note: String?

    @Parameter(title: "Devices", description: "Leave empty to apply to all paired devices.")
    var devices: [PairedDeviceEntity]?

    static var parameterSummary: some ParameterSummary {
        When(\.$action, .equalTo, .on) {
            Summary("Turn away mode \(\.$action) on \(\.$devices) with note \(\.$note)")
        } otherwise: {
            Summary("Turn away mode \(\.$action) on \(\.$devices)")
        }
    }

    func perform() async throws -> some IntentResult & ProvidesDialog {
        let service = await IntentRuntime.service()
        let targetIds = devices?.map(\.id)
        do {
            let report = try await service.setAwayMode(
                action: action.toggleAction, note: note, targetMacIds: targetIds
            )
            return .result(dialog: IntentFormatting.awayReportDialog(report))
        } catch {
            throw IntentError.from(error)
        }
    }
}

// MARK: - Set Computer Mode

struct SetComputerModeIntent: AppIntent {
    static let title: LocalizedStringResource = "Set Computer Mode"
    static let description = IntentDescription(
        "Set paired devices to Normal, Away, or Paused mode.",
        categoryName: "Away & Focus"
    )
    static let openAppWhenRun = false

    @Parameter(title: "Mode", default: .away)
    var mode: ComputerModeOption

    @Parameter(title: "Away Note", description: "Optional note used when setting Away mode (up to 500 characters).")
    var note: String?

    @Parameter(title: "Devices", description: "Leave empty to apply to all paired devices.")
    var devices: [PairedDeviceEntity]?

    static var parameterSummary: some ParameterSummary {
        When(\.$mode, .equalTo, .away) {
            Summary("Set \(\.$devices) to \(\.$mode) with note \(\.$note)")
        } otherwise: {
            Summary("Set \(\.$devices) to \(\.$mode)")
        }
    }

    func perform() async throws -> some IntentResult & ProvidesDialog {
        let service = await IntentRuntime.service()
        let targetIds = devices?.map(\.id)
        do {
            let report = try await service.setComputerMode(
                mode: mode.coreMode, note: note, targetMacIds: targetIds
            )
            return .result(dialog: IntentFormatting.awayReportDialog(report))
        } catch {
            throw IntentError.from(error)
        }
    }
}

// MARK: - Native iOS Focus Filter

struct AskHumanFocusFilter: SetFocusFilterIntent {
    static let title: LocalizedStringResource = "Set AskHuman Focus Filter"
    static let description = IntentDescription(
        "Automatically adjust AskHuman computer mode and urgent notifications while a Focus is active."
    )

    @Parameter(title: "Computer Mode", default: .unchanged)
    var computerMode: FocusComputerModeOption

    @Parameter(title: "Away Note", description: "Optional note included when Focus turns on Away mode.")
    var note: String?

    @Parameter(title: "Devices", description: "Leave empty to apply to all paired devices.")
    var devices: [PairedDeviceEntity]?

    @Parameter(title: "Urgent Notifications", default: .unchanged)
    var urgentNotifications: FocusUrgentOption

    @Parameter(
        title: "Always Return to Normal When Focus Ends",
        description: "By default, Focus exit only reverts modes turned on by this Focus Filter and preserves manual Away or Pause.",
        default: false
    )
    var alwaysReturnToNormal: Bool

    var displayRepresentation: DisplayRepresentation {
        var parts: [String] = []
        switch computerMode {
        case .away: parts.append(String(localized: "Away"))
        case .paused: parts.append(String(localized: "Paused"))
        case .normal: parts.append(String(localized: "Normal"))
        case .unchanged: break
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
            note: note,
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
        "Override Away Mode for a single Agent session.",
        categoryName: "Away & Focus"
    )
    static let openAppWhenRun = false

    @Parameter(title: "Session")
    var session: AgentSessionEntity

    @Parameter(title: "Mode", default: .away)
    var mode: SessionAwayOption

    @Parameter(title: "Note", description: "Optional note used when setting this session to Away.")
    var note: String?

    static var parameterSummary: some ParameterSummary {
        When(\.$mode, .equalTo, .away) {
            Summary("Set \(\.$session) to \(\.$mode) with note \(\.$note)")
        } otherwise: {
            Summary("Set \(\.$session) to \(\.$mode)")
        }
    }

    func perform() async throws -> some IntentResult & ProvidesDialog {
        let service = await IntentRuntime.service()
        do {
            _ = try await service.setSessionAway(
                macId: session.macId, sessionId: session.sessionId,
                setting: mode.wireSetting, note: mode == .away ? note : nil
            )
            let sessionName = session.title
            switch mode {
            case .follow:
                return .result(dialog: "Updated \(sessionName) to follow global mode.")
            case .away:
                return .result(dialog: "Set \(sessionName) to Away.")
            case .normal:
                return .result(dialog: "Set \(sessionName) to always ask normally.")
            case .mute:
                return .result(dialog: "Stopped using AskHuman for \(sessionName).")
            }
        } catch {
            throw IntentError.from(error)
        }
    }
}

// MARK: - Local Urgent Notifications (offline, instant)

struct SetUrgentNotificationsIntent: AppIntent {
    static let title: LocalizedStringResource = "Set Urgent Notifications"
    static let description = IntentDescription(
        "Turn Time Sensitive urgent notifications on, off, or toggle them locally on this device.",
        categoryName: "Notifications"
    )
    static let openAppWhenRun = false

    @Parameter(title: "Action", default: .toggle)
    var action: UrgentNotificationsActionOption

    static var parameterSummary: some ParameterSummary {
        Summary("Set urgent notifications \(\.$action)")
    }

    func perform() async throws -> some IntentResult & ReturnsValue<Bool> & ProvidesDialog {
        let service = await IntentRuntime.offlineService()
        do {
            let enabled = try await service.setUrgentNotifications(action.toggleAction)
            let dialog: IntentDialog = enabled
                ? "Urgent notifications turned on."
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
        "Check whether Time Sensitive urgent notifications are enabled on this device.",
        categoryName: "Notifications"
    )
    static let openAppWhenRun = false

    func perform() async throws -> some IntentResult & ReturnsValue<Bool> & ProvidesDialog {
        let service = await IntentRuntime.offlineService()
        let enabled = service.urgentNotifications()
        let dialog: IntentDialog = enabled
            ? "Urgent notifications are on."
            : "Urgent notifications are off."
        return .result(value: enabled, dialog: dialog)
    }
}
