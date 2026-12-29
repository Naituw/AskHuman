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
                iconSymbol: record.effectiveIcon.sfSymbol,
                isDirectMode: record.direct != nil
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
        return IntentError(IntentDialogHelper.verbatimResource(error.localizedDescription))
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
        case .noTodoProjectSelected:
            return "Choose a todo project, or pick a default project in AskHuman Quick Todo first."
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
            return "The device refused the change."
        case .todoSaveFailed:
            return "The device could not save that."
        case .icloudUnreachable:
            return "No Mac with iCloud sync is reachable right now."
        case .timedOut:
            return "The device did not answer in time."
        case .backendFailure(let reason):
            return IntentDialogHelper.verbatimResource(reason)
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
        case .invalid(let reason), .unavailable(let reason), .rejected(let reason):
            return IntentDialogHelper.verbatimResource(reason)
        }
    }
}

/// Builds `IntentDialog` values from pre-localized strings without emitting stray format keys.
enum IntentDialogHelper {
    static func verbatimResource(_ text: String) -> LocalizedStringResource {
        LocalizedStringResource(String.LocalizationValue(stringLiteral: text))
    }

    static func dialog(_ text: String) -> IntentDialog {
        IntentDialog(verbatimResource(text))
    }
}

/// Concise spoken and display summaries for Shortcuts and Siri.
enum IntentFormatting {
    static func modeLabel(_ mode: ComputerMode) -> String {
        switch mode {
        case .normal: String(localized: "Normal")
        case .away: String(localized: "Away")
        case .paused: String(localized: "Paused")
        }
    }

    static func awayReportDialog(_ report: AwayCommandReport) -> IntentDialog {
        let applied = report.applied
        let preserved = report.preservedPaused
        let unreachable = report.unreachable
        let unsupported = report.unsupported
        let failed = report.failed

        var parts: [String] = []
        if !applied.isEmpty {
            let names = applied.map(\.macName).joined(separator: ", ")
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
            let names = preserved.map(\.macName).joined(separator: ", ")
            parts.append(String(localized: "Kept \(names) paused."))
        }
        if !unreachable.isEmpty {
            let names = unreachable.map(\.macName).joined(separator: ", ")
            parts.append(String(localized: "Unreachable: \(names)."))
        }
        if !unsupported.isEmpty {
            let names = unsupported.map(\.macName).joined(separator: ", ")
            parts.append(String(localized: "Update required: \(names)."))
        }
        if !failed.isEmpty {
            let names = failed.map(\.macName).joined(separator: ", ")
            parts.append(String(localized: "Failed on: \(names)."))
        }
        if parts.isEmpty {
            return IntentDialog("No device changes were made.")
        }
        return IntentDialogHelper.dialog(parts.joined(separator: " "))
    }

    static func statusDialog(_ summary: ComputerStatusSummary) -> IntentDialog {
        if summary.totalCount == 0 {
            return IntentDialog("No paired devices yet.")
        }
        if summary.onlineCount == 0 {
            return IntentDialog("All paired devices are offline.")
        }
        var parts: [String] = []
        if summary.totalCount == 1, let device = summary.devices.first {
            parts.append(String(localized: "\(device.name): \(modeLabel(device.mode))."))
        } else {
            parts.append(
                String(localized: "\(summary.onlineCount) of \(summary.totalCount) devices online, mode \(modeLabel(summary.mode)).")
            )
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

    static func pendingQuestionsDialog(_ report: PendingQuestionsReport) -> IntentDialog {
        let count = report.items.count
        var parts: [String] = []
        if count == 0 {
            parts.append(String(localized: "No pending questions."))
        } else {
            parts.append(String(localized: "\(count) pending questions."))
        }
        if !report.unreachableMacNames.isEmpty {
            let names = report.unreachableMacNames.joined(separator: ", ")
            parts.append(String(localized: "Unreachable: \(names)."))
        }
        return IntentDialogHelper.dialog(parts.joined(separator: " "))
    }

    static func activeAgentsDialog(_ report: ActiveAgentsReport) -> IntentDialog {
        let count = report.agents.count
        var parts: [String] = []
        if count == 0 {
            parts.append(String(localized: "No matching agent sessions."))
        } else {
            parts.append(String(localized: "\(count) matching agent sessions."))
        }
        if !report.unreachableMacNames.isEmpty {
            let names = report.unreachableMacNames.joined(separator: ", ")
            parts.append(String(localized: "Unreachable: \(names)."))
        }
        return IntentDialogHelper.dialog(parts.joined(separator: " "))
    }

    static func acknowledgeNotesDialog(_ report: AcknowledgeNotesReport) -> IntentDialog {
        var parts: [String] = []
        if report.acknowledgedCount > 0 {
            parts.append(String(localized: "Marked \(report.acknowledgedCount) notes as received."))
        } else if report.failedCount == 0 && report.skippedDraftCount == 0 {
            parts.append(String(localized: "No pending notes to acknowledge."))
        }
        if report.skippedDraftCount > 0 {
            parts.append(String(localized: "Skipped \(report.skippedDraftCount) notes with reply drafts."))
        }
        if report.failedCount > 0 {
            parts.append(String(localized: "\(report.failedCount) notes could not be acknowledged."))
        }
        if !report.unreachableMacNames.isEmpty {
            let names = report.unreachableMacNames.joined(separator: ", ")
            parts.append(String(localized: "Unreachable: \(names)."))
        }
        return IntentDialogHelper.dialog(parts.joined(separator: " "))
    }
}
