import AppIntents
import Foundation
import AHCore
import AHProtocol
import AHStore

/// Bridges `AppIntents` execution to the single process-wide `AppEnvironment` when network or
/// UI state is needed, and accesses Keychain `Vault` directly for zero-overhead local offline intents.
enum IntentRuntime {
    private static func makeKeychainVault() -> Vault {
        let group = Bundle.main.object(forInfoDictionaryKey: "AHKeychainGroup") as? String
        return Vault(secrets: KeychainSecretStore(service: "com.naituw.humaninloop.ios", accessGroup: group))
    }

    /// Whether the main app runtime is already instantiated in this process.
    @MainActor
    static var hasLiveRuntime: Bool {
        AppEnvironment.current != nil
    }

    /// Initializes and starts the shared runtime headlessly, returning the `IntentService`.
    @MainActor
    static func service() async -> IntentService {
        let env = AppEnvironment.shared
        await env.ensureStarted()
        return env.intents
    }

    /// Initializes and starts the shared runtime for foreground navigation intents (`openAppWhenRun = true`).
    @MainActor
    static func foregroundStore() async -> AppStore {
        let env = AppEnvironment.shared
        await env.ensureStarted()
        return env.store
    }

    /// Returns the shared `IntentService` without blocking on startup when already needed for LocalStore reads.
    @MainActor
    static func offlineService() -> IntentService {
        AppEnvironment.shared.intents
    }

    /// Reads Urgent Notifications directly from Keychain when no UI runtime is loaded (zero engine startup).
    @MainActor
    static func urgentNotifications() -> Bool {
        if let current = AppEnvironment.current {
            return current.intents.urgentNotifications()
        }
        if LaunchOptions().mock {
            return AppEnvironment.shared.intents.urgentNotifications()
        }
        return makeKeychainVault().urgentNotifications
    }

    /// Updates Urgent Notifications locally in Keychain and syncs `PushCoordinator` only if the app runtime is live.
    @MainActor
    static func setUrgentNotifications(_ action: ToggleAction) async throws -> Bool {
        if let current = AppEnvironment.current {
            return try await current.intents.setUrgentNotifications(action)
        }
        if LaunchOptions().mock {
            return try await AppEnvironment.shared.intents.setUrgentNotifications(action)
        }
        let vault = makeKeychainVault()
        let next: Bool
        switch action {
        case .on: next = true
        case .off: next = false
        case .toggle: next = !vault.urgentNotifications
        }
        try vault.setUrgentNotifications(next)
        return next
    }

    /// Reads paired devices from Keychain without instantiating `PhoneEngine` on cold picker lookups.
    @MainActor
    static func pairedDevicesOffline() async -> [PairedDeviceSnapshot] {
        if let current = AppEnvironment.current {
            return await current.intents.pairedDevices()
        }
        if LaunchOptions().mock {
            return await AppEnvironment.shared.intents.pairedDevices()
        }
        return makeKeychainVault().pairings().map { record in
            PairedDeviceSnapshot(
                id: record.macId,
                name: record.displayName,
                macName: record.macName,
                iconSymbol: record.effectiveIcon.sfSymbol,
                isDirectMode: record.direct != nil,
                caps: record.caps
            )
        }
    }
}

/// Localized error surfaced by Siri and Shortcuts.
struct IntentError: Error, CustomLocalizedStringResourceConvertible, LocalizedError, Sendable {
    let localizedStringResource: LocalizedStringResource

    init(_ resource: LocalizedStringResource) {
        self.localizedStringResource = resource
    }

    var errorDescription: String? {
        String(localized: localizedStringResource)
    }

    static func from(_ error: Error) -> IntentError {
        if let intentError = error as? IntentError { return intentError }
        if let serviceError = error as? IntentServiceError {
            return IntentError(resource(for: serviceError))
        }
        if let backendError = error as? BackendError {
            return IntentError(resource(for: backendError))
        }
        return IntentError("The device could not complete the request.")
    }

    static func from(_ outcome: NewTaskOpenOutcome) -> IntentError? {
        switch outcome {
        case .opened, .deferred:
            return nil
        case .preservedExistingDraft:
            return IntentError("Finish or discard your open task before starting another one.")
        case .noPairedDevices:
            return IntentError(resource(for: IntentServiceError.noPairedDevices))
        case .deviceNotFound:
            return IntentError("Device is no longer paired.")
        case .deviceOffline(let name):
            return IntentError(resource(for: IntentServiceError.deviceOffline(name)))
        case .deviceUnsupported(let name):
            return IntentError(resource(for: IntentServiceError.deviceUnsupported(name)))
        case .noEligibleDevices:
            return IntentError("No device is ready to start a new task right now.")
        }
    }

    private static func resource(for error: IntentServiceError) -> LocalizedStringResource {
        switch error {
        case .noPairedDevices:
            return "No paired devices yet. Open AskHuman to pair a computer first."
        case .deviceNotFound(let name):
            return "Device “\(name)” is no longer paired."
        case .deviceOffline(let name):
            return "\(name) is not reachable right now."
        case .deviceUnsupported(let name):
            return "Update AskHuman on \(name) to use this action."
        case .sessionEnded:
            return "This session has ended."
        case .noTodoProjectSelected:
            return "Choose a todo project in this action, or pick a default project in AskHuman Quick Todo."
        case .todoEmpty:
            return "There is nothing to add."
        case .todoTooLong(let limit):
            return "That todo is too long (limit \(limit) characters)."
        case .todoProjectGone(let mac):
            if let mac {
                return "This project is no longer on \(mac)."
            }
            return "This project is no longer available."
        case .todoRefused(let reason):
            if reason == "empty" { return "There is nothing to add." }
            if reason == "tooLong" { return "That todo is too long." }
            if reason == "unknownProject" { return "This project is no longer available." }
            return "The device refused the change."
        case .todoSaveFailed:
            return "The device could not save that."
        case .icloudUnreachable:
            return "No Mac with iCloud sync is reachable right now."
        case .timedOut:
            return "The device did not answer in time."
        case .backendRejected(let code):
            return mappedBackendReason(code)
        case .backendFailure:
            return "The device could not complete the request."
        }
    }

    private static func resource(for error: BackendError) -> LocalizedStringResource {
        switch error {
        case .macOffline:
            return "The device is offline."
        case .unknownMac:
            return "Device is no longer paired."
        case .unknownRequest:
            return "This request is no longer available."
        case .timedOut:
            return "The device did not answer in time."
        case .cancelled:
            return "Cancelled."
        case .tooLarge:
            return "That file is too large (limit 10 MB)."
        case .invalid(let code), .unavailable(let code), .rejected(let code):
            return mappedBackendReason(code)
        }
    }

    /// Maps known wire/rejection codes using `Design/Messages.swift` vocabulary, falling back to a
    /// clean localized sentence rather than leaking raw protocol codes.
    static func mappedBackendReason(_ code: String) -> LocalizedStringResource {
        switch code {
        case "timeout":
            return "The device did not answer in time."
        case "offline":
            return "The device is offline."
        case "unknownMac":
            return "Device is no longer paired."
        case "ended":
            return "This session has ended."
        case "notFound":
            return "The device no longer has this session."
        case "unsupported":
            return "Update AskHuman on that device first."
        case "empty":
            return "There is nothing to send."
        case "tooLong":
            return "That message is too long."
        case "busy":
            return "The device is busy. Try again in a moment."
        case "silent":
            return "This session is silent and cannot receive queued messages."
        case "stateChanged", "resultChanged":
            return "The session has changed. Refresh its state before continuing."
        case "controlStarting":
            return "A message is waiting for the Agent to start."
        case "notWorking":
            return "The Agent is not working right now. Messages can only be sent while it works."
        case "idleUnsupported":
            return "This session cannot receive messages while idle. Continue it in the original Agent."
        case "nativeUnavailable":
            return "The original Agent is unavailable or does not support this action."
        default:
            return "The device could not complete the request."
        }
    }
}

/// Builds `IntentDialog` and `LocalizedStringResource` values from runtime text without treating
/// dynamic content as a localization catalog key (preventing collisions with keys like "History").
enum IntentDialogHelper {
    static func verbatimResource(_ text: String) -> LocalizedStringResource {
        LocalizedStringResource("\(text)")
    }

    static func dialog(_ text: String) -> IntentDialog {
        IntentDialog(verbatimResource(text))
    }
}

/// Concise spoken and display summaries for Shortcuts and Siri.
enum IntentFormatting {
    static func joinList(_ items: [String]) -> String {
        guard !items.isEmpty else { return "" }
        return ListFormatter.localizedString(byJoining: items)
    }

    static func truncatedPreview(_ text: String, maxChars: Int = 60) -> String {
        let collapsed = text
            .components(separatedBy: .whitespacesAndNewlines)
            .filter { !$0.isEmpty }
            .joined(separator: " ")
        guard collapsed.count > maxChars else { return collapsed }
        return String(collapsed.prefix(maxChars)) + "…"
    }

    static func statusModeLabel(_ mode: ComputerStatusMode) -> String {
        switch mode {
        case .normal: String(localized: "Normal")
        case .away: String(localized: "Away")
        case .paused: String(localized: "Paused")
        case .mixed: String(localized: "Mixed")
        case .unavailable: String(localized: "Offline")
        }
    }

    static func awayTotalFailureError(_ report: AwayCommandReport) -> IntentError {
        if report.outcomes.count == 1, let only = report.outcomes.first {
            switch only.status {
            case .offline:
                return IntentError.from(IntentServiceError.deviceOffline(only.macName))
            case .unsupported:
                return IntentError.from(IntentServiceError.deviceUnsupported(only.macName))
            case .failed(let code):
                return IntentError(IntentError.mappedBackendReason(code))
            case .applied, .preservedPaused:
                break
            }
        }
        var parts: [String] = []
        if !report.unreachable.isEmpty {
            let names = joinList(report.unreachable.map(\.macName))
            parts.append(String(localized: "Unreachable: \(names)."))
        }
        if !report.unsupported.isEmpty {
            let names = joinList(report.unsupported.map(\.macName))
            parts.append(String(localized: "Update required: \(names)."))
        }
        if !report.failed.isEmpty {
            let names = joinList(report.failed.map(\.macName))
            parts.append(String(localized: "Failed on: \(names)."))
        }
        if parts.isEmpty {
            return IntentError("No device changes were made.")
        }
        return IntentError(IntentDialogHelper.verbatimResource(parts.joined(separator: " ")))
    }

    static func awayReportDialog(_ report: AwayCommandReport) -> IntentDialog {
        let applied = report.applied
        let preserved = report.preservedPaused
        let unreachable = report.unreachable
        let unsupported = report.unsupported
        let failed = report.failed

        var parts: [String] = []
        if !applied.isEmpty {
            let names = joinList(applied.map(\.macName))
            switch report.requestedMode {
            case .away:
                parts.append(String(localized: "Away mode on for \(names)."))
            case .normal:
                parts.append(String(localized: "Normal mode set for \(names)."))
            case .paused:
                parts.append(String(localized: "AskHuman paused on \(names)."))
            }
        }
        if !preserved.isEmpty {
            let names = joinList(preserved.map(\.macName))
            parts.append(String(localized: "Kept \(names) paused."))
        }
        if !unreachable.isEmpty {
            let names = joinList(unreachable.map(\.macName))
            parts.append(String(localized: "Unreachable: \(names)."))
        }
        if !unsupported.isEmpty {
            let names = joinList(unsupported.map(\.macName))
            parts.append(String(localized: "Update required: \(names)."))
        }
        if !failed.isEmpty {
            let names = joinList(failed.map(\.macName))
            parts.append(String(localized: "Failed on: \(names)."))
        }
        if parts.isEmpty {
            return IntentDialog("No device changes were made.")
        }
        return IntentDialogHelper.dialog(parts.joined(separator: " "))
    }

    static func sessionAwayDialog(
        sessionName: String,
        requested: AwaySessionSetting,
        confirmed: AwayState,
        sessionId: String
    ) -> IntentDialog {
        let effective = IntentService.confirmedSessionMode(sessionId: sessionId, in: confirmed)
        if confirmed.muteAll == true {
            if effective == .mute {
                return IntentDialog("Stopped using AskHuman for \(sessionName). It will stay off when the device resumes.")
            }
            return IntentDialog("Updated \(sessionName). The device is currently paused, so this applies when it resumes.")
        }
        switch effective {
        case .away:
            return IntentDialog("Set \(sessionName) to Away.")
        case .mute:
            return IntentDialog("Stopped using AskHuman for \(sessionName).")
        case .normal:
            return IntentDialog("Set \(sessionName) to ask normally during Away mode.")
        case .follow:
            if requested == .normal && confirmed.global == nil {
                return IntentDialog("Global Away mode is off, so \(sessionName) is already asking normally.")
            }
            if confirmed.global != nil {
                return IntentDialog("Updated \(sessionName) to follow global Away mode.")
            }
            return IntentDialog("Updated \(sessionName) to follow global mode.")
        }
    }

    static func statusDialog(_ summary: ComputerStatusSummary) -> IntentDialog {
        if summary.totalCount == 0 {
            return IntentDialog("No paired devices yet.")
        }
        if summary.onlineCount == 0 {
            if summary.totalCount == 1, let only = summary.devices.first {
                return IntentDialog("\(only.name) is offline.")
            }
            if summary.isAllPairedDevices {
                return IntentDialog("All paired devices are offline.")
            }
            return IntentDialog("All \(summary.totalCount) selected devices are offline.")
        }
        var parts: [String] = []
        if summary.totalCount == 1, let device = summary.devices.first {
            let statusWord = statusModeLabel(summary.statusMode)
            parts.append(String(localized: "\(device.name): \(statusWord)."))
        } else if summary.statusMode == .mixed {
            var breakdown: [String] = []
            if summary.pausedCount > 0 { breakdown.append(String(localized: "\(summary.pausedCount) paused")) }
            if summary.awayCount > 0 { breakdown.append(String(localized: "\(summary.awayCount) away")) }
            if summary.normalCount > 0 { breakdown.append(String(localized: "\(summary.normalCount) normal")) }
            let detail = joinList(breakdown)
            parts.append(String(localized: "\(summary.onlineCount) of \(summary.totalCount) devices online: \(detail)."))
        } else {
            let statusWord = statusModeLabel(summary.statusMode)
            parts.append(String(localized: "\(summary.onlineCount) of \(summary.totalCount) devices online: \(statusWord)."))
        }
        if summary.pendingQuestionsCount > 0 {
            parts.append(String(localized: "\(summary.pendingQuestionsCount) pending questions."))
        }
        if summary.escalatedWaitingCount > 0 {
            parts.append(String(localized: "\(summary.escalatedWaitingCount) escalated."))
        }
        if summary.workingAgentsCount > 0 {
            parts.append(String(localized: "\(summary.workingAgentsCount) working agents."))
        }
        if summary.autoRepliesCount > 0 {
            parts.append(String(localized: "\(summary.autoRepliesCount) automatic replies."))
        }
        return IntentDialogHelper.dialog(parts.joined(separator: " "))
    }

    static func pendingQuestionsDialog(_ report: PendingQuestionsReport, includeNotes: Bool) -> IntentDialog {
        if report.checkedMacCount == 0 {
            let names = joinList(report.unreachableMacNames)
            return IntentDialog("Could not check \(names).")
        }
        let count = report.items.count
        var parts: [String] = []
        if includeNotes {
            if count > 0 {
                parts.append(String(localized: "\(count) pending requests."))
            } else if report.unclassifiedCount == 0 {
                parts.append(String(localized: "No pending requests."))
            }
        } else {
            if count > 0 {
                parts.append(String(localized: "\(count) pending questions."))
            } else if report.unclassifiedCount == 0 {
                parts.append(String(localized: "No pending questions."))
            }
        }
        if report.unclassifiedCount > 0 {
            parts.append(String(localized: "\(report.unclassifiedCount) items are still loading and were not included."))
        }
        if !report.unreachableMacNames.isEmpty {
            let names = joinList(report.unreachableMacNames)
            parts.append(String(localized: "Unreachable: \(names)."))
        }
        return IntentDialogHelper.dialog(parts.joined(separator: " "))
    }

    static func activeAgentsDialog(_ report: ActiveAgentsReport) -> IntentDialog {
        if report.checkedMacCount == 0 {
            let names = joinList(report.unreachableMacNames)
            return IntentDialog("Could not check \(names).")
        }
        let count = report.agents.count
        var parts: [String] = []
        if count == 0 {
            parts.append(String(localized: "No matching agent sessions."))
        } else {
            parts.append(String(localized: "\(count) matching agent sessions."))
        }
        if !report.unreachableMacNames.isEmpty {
            let names = joinList(report.unreachableMacNames)
            parts.append(String(localized: "Unreachable: \(names)."))
        }
        return IntentDialogHelper.dialog(parts.joined(separator: " "))
    }

    static func todosDialog(_ result: ProjectTodosResult, includeCompleted: Bool) -> IntentDialog {
        let name = result.project.projectName
        let openTotal = result.pendingTotal
        let openShown = result.returnedPendingCount
        let doneTotal = result.historyTotal
        let doneShown = result.returnedCompletedCount

        if !includeCompleted {
            if openTotal == 0 {
                return IntentDialog("No open todos in \(name).")
            }
            if openTotal > UInt64(openShown) {
                return IntentDialog("Showing \(openShown) of \(openTotal) open todos in \(name).")
            }
            return IntentDialog("\(openTotal) open todos in \(name).")
        }

        if openTotal == 0 && doneShown == 0 && doneTotal == 0 {
            return IntentDialog("No todos in \(name).")
        }
        if openTotal == 0 {
            if doneTotal > UInt64(doneShown) {
                return IntentDialog("No open todos in \(name); showing \(doneShown) of \(doneTotal) completed.")
            }
            return IntentDialog("No open todos in \(name); \(doneShown) completed.")
        }

        var parts: [String] = []
        if openTotal > UInt64(openShown) {
            parts.append(String(localized: "Showing \(openShown) of \(openTotal) open todos in \(name)."))
        } else {
            parts.append(String(localized: "\(openTotal) open todos in \(name)."))
        }
        if doneTotal > UInt64(doneShown) {
            parts.append(String(localized: "Showing \(doneShown) of \(doneTotal) completed."))
        } else if doneShown > 0 {
            parts.append(String(localized: "\(doneShown) completed."))
        }
        return IntentDialogHelper.dialog(parts.joined(separator: " "))
    }

    static func acknowledgeNotesDialog(_ report: AcknowledgeNotesReport) -> IntentDialog {
        if report.checkedMacCount == 0 {
            let names = joinList(report.unreachableMacNames)
            return IntentDialog("Could not check \(names).")
        }
        var parts: [String] = []
        if report.acknowledgedCount > 0 {
            parts.append(String(localized: "Marked \(report.acknowledgedCount) notes as received."))
        }
        if report.alreadyResolvedCount > 0 {
            parts.append(String(localized: "\(report.alreadyResolvedCount) notes were already resolved."))
        }
        if report.unconfirmedCount > 0 {
            parts.append(String(localized: "\(report.unconfirmedCount) notes could not be confirmed yet."))
        }
        if report.skippedDraftCount > 0 {
            parts.append(String(localized: "Skipped \(report.skippedDraftCount) notes with reply drafts."))
        }
        if report.unclassifiedCount > 0 {
            parts.append(String(localized: "\(report.unclassifiedCount) items are still loading and were skipped."))
        }
        if report.failedCount > 0 {
            parts.append(String(localized: "\(report.failedCount) notes could not be acknowledged."))
        }
        if parts.isEmpty {
            parts.append(String(localized: "No pending notes to acknowledge."))
        }
        if !report.unreachableMacNames.isEmpty {
            let names = joinList(report.unreachableMacNames)
            parts.append(String(localized: "Unreachable: \(names)."))
        }
        return IntentDialogHelper.dialog(parts.joined(separator: " "))
    }
}
