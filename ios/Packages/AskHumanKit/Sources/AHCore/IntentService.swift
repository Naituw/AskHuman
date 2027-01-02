import Foundation
import AHProtocol
import AHStore

// Reusable headless orchestration for iOS AppIntents, Focus Filters, and Shortcuts.
// All remote operations share a single `RemoteBackend` via ref-counted background leases (`fg: 0`)
// so deployed Macs never suppress APNs pushes and never hold an idle connection open.

/// Thread-safe bridge to UserDefaults keys shared with `QuickTodoComposer` and `TodosStore`.
public final class IntentPreferences: @unchecked Sendable {
    private let defaults: UserDefaults

    public init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
    }

    public func quickTodoTarget() -> QuickTodoTarget? {
        defaults.data(forKey: QuickTodoComposer.targetDefaultsKey)
            .flatMap { try? JSONDecoder().decode(QuickTodoTarget.self, from: $0) }
    }

    public func clearQuickTodoTarget() {
        defaults.removeObject(forKey: QuickTodoComposer.targetDefaultsKey)
    }

    public func todoModes() -> [String: TodoMode] {
        guard let data = defaults.data(forKey: TodosStore.modesKey),
              let raw = try? JSONDecoder().decode([String: String].self, from: data)
        else { return [:] }
        return raw.compactMapValues(TodoMode.init(rawValue:))
    }

    public func saveTodoMode(_ mode: TodoMode, for macId: String) {
        var current = todoModes()
        guard current[macId] != mode else { return }
        current[macId] = mode
        if let data = try? JSONEncoder().encode(current.mapValues(\.rawValue)) {
            defaults.set(data, forKey: TodosStore.modesKey)
        }
    }

    public func lastICloudMacId() -> String? {
        defaults.string(forKey: TodosStore.icloudMacKey)
    }

    public func setLastICloudMacId(_ macId: String) {
        defaults.set(macId, forKey: TodosStore.icloudMacKey)
    }
}

/// Three-way toggle action used by Away Mode and Urgent Notifications intents.
public enum ToggleAction: String, Sendable, Equatable, Hashable {
    case on
    case off
    case toggle
}

/// Offline-capable summary of a paired device (sourced from Keychain `Vault` + live state).
public struct PairedDeviceSnapshot: Identifiable, Sendable, Equatable, Hashable {
    public var id: String
    public var name: String
    public var macName: String
    public var iconSymbol: String
    public var isDirectMode: Bool
    public var caps: Caps

    public init(
        id: String, name: String, macName: String? = nil, iconSymbol: String,
        isDirectMode: Bool, caps: Caps = Caps(newTask: false, interject: false, watch: false)
    ) {
        self.id = id
        self.name = name
        self.macName = macName ?? name
        self.iconSymbol = iconSymbol
        self.isDirectMode = isDirectMode
        self.caps = caps
    }

    public func hash(into hasher: inout Hasher) {
        hasher.combine(id)
    }
}

/// Outcome for one device during a multi-device Away / Computer Mode command.
public struct DeviceAwayOutcome: Sendable, Equatable {
    public enum Status: Sendable, Equatable {
        case applied(ComputerMode)
        /// Away-only command (`muteAll == nil`) left manually enabled Pause intact.
        case preservedPaused
        case offline
        case unsupported
        case failed(String)
    }

    public var macId: String
    public var macName: String
    public var status: Status

    public init(macId: String, macName: String, status: Status) {
        self.macId = macId
        self.macName = macName
        self.status = status
    }

    public var isSuccess: Bool {
        switch status {
        case .applied, .preservedPaused: return true
        case .offline, .unsupported, .failed: return false
        }
    }
}

/// Aggregate result of an Away / Computer Mode command across one or more devices.
public struct AwayCommandReport: Sendable, Equatable {
    public var requestedMode: ComputerMode
    public var outcomes: [DeviceAwayOutcome]

    public init(requestedMode: ComputerMode, outcomes: [DeviceAwayOutcome]) {
        self.requestedMode = requestedMode
        self.outcomes = outcomes
    }

    public var applied: [DeviceAwayOutcome] {
        outcomes.filter { if case .applied = $0.status { return true }; return false }
    }

    public var preservedPaused: [DeviceAwayOutcome] {
        outcomes.filter { if case .preservedPaused = $0.status { return true }; return false }
    }

    public var unreachable: [DeviceAwayOutcome] {
        outcomes.filter { if case .offline = $0.status { return true }; return false }
    }

    public var unsupported: [DeviceAwayOutcome] {
        outcomes.filter { if case .unsupported = $0.status { return true }; return false }
    }

    public var failed: [DeviceAwayOutcome] {
        outcomes.filter { if case .failed = $0.status { return true }; return false }
    }

    public var succeededCount: Int {
        outcomes.filter(\.isSuccess).count
    }

    public var allFailed: Bool {
        !outcomes.isEmpty && succeededCount == 0
    }
}

/// Domain errors thrown by headless intent orchestration.
public enum IntentServiceError: Error, Sendable, Equatable {
    case noPairedDevices
    case deviceNotFound(String)
    case deviceOffline(String)
    case deviceUnsupported(String)
    case sessionEnded
    case noTodoProjectSelected
    case todoEmpty
    case todoTooLong(limit: Int)
    case todoProjectGone(String?)
    case todoRefused(String)
    case todoSaveFailed
    case icloudUnreachable
    case timedOut
    case backendRejected(String)
    case backendFailure(String)
}

/// Shared orchestration service invoked by iOS `AppIntents` and unit tests.
public final class IntentService: Sendable {
    public let backend: RemoteBackend
    public let vault: Vault
    public let store: LocalStore
    public let preferences: IntentPreferences
    public let clock: EngineClock
    private let onUrgentNotificationsChanged: (@Sendable (Bool) async -> Void)?
    let hasActiveDraft: (@Sendable (String) async -> Bool)?

    public init(
        backend: RemoteBackend,
        vault: Vault,
        store: LocalStore,
        preferences: IntentPreferences = IntentPreferences(),
        clock: EngineClock = SystemEngineClock(),
        hasActiveDraft: (@Sendable (String) async -> Bool)? = nil,
        onUrgentNotificationsChanged: (@Sendable (Bool) async -> Void)? = nil
    ) {
        self.backend = backend
        self.vault = vault
        self.store = store
        self.preferences = preferences
        self.clock = clock
        self.hasActiveDraft = hasActiveDraft
        self.onUrgentNotificationsChanged = onUrgentNotificationsChanged
    }

    // MARK: devices (offline-capable)

    /// Returns paired devices from Keychain `Vault` (accessible after first unlock while locked),
    /// overlaid with live names/icons when available. Falls back to live backend state in mock mode.
    public func pairedDevices() async -> [PairedDeviceSnapshot] {
        let state = await backend.currentState()
        let liveById = Dictionary(state.macs.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        let records = vault.pairings()
        if !records.isEmpty {
            return records.map { record in
                if let live = liveById[record.macId] {
                    return PairedDeviceSnapshot(
                        id: live.id, name: live.name, macName: live.macName,
                        iconSymbol: live.effectiveIcon.sfSymbol, isDirectMode: live.isDirectMode, caps: live.caps
                    )
                }
                return PairedDeviceSnapshot(
                    id: record.macId, name: record.displayName, macName: record.macName,
                    iconSymbol: record.effectiveIcon.sfSymbol, isDirectMode: record.direct != nil, caps: record.caps
                )
            }
        }
        return state.macs.map { mac in
            PairedDeviceSnapshot(
                id: mac.id, name: mac.name, macName: mac.macName,
                iconSymbol: mac.effectiveIcon.sfSymbol, isDirectMode: mac.isDirectMode, caps: mac.caps
            )
        }
    }

    func resolveTargetMacIds(_ requested: [String]?) async throws -> (ordered: [String], leaseSet: Set<String>?, names: [String: String], totalPaired: Int) {
        let all = await pairedDevices()
        guard !all.isEmpty else { throw IntentServiceError.noPairedDevices }
        let names = Dictionary(all.map { ($0.id, $0.name) }, uniquingKeysWith: { first, _ in first })
        let requestedList = (requested ?? []).filter { !$0.isEmpty }
        if requestedList.isEmpty {
            return (all.map(\.id), nil, names, all.count)
        }
        var seen = Set<String>()
        var ordered: [String] = []
        for id in requestedList where seen.insert(id).inserted {
            guard names[id] != nil else { throw IntentServiceError.deviceNotFound(id) }
            ordered.append(id)
        }
        return (ordered, Set(ordered), names, all.count)
    }

    // MARK: local urgent notifications (offline, instant)

    public func urgentNotifications() -> Bool {
        vault.urgentNotifications
    }

    @discardableResult
    public func setUrgentNotifications(_ action: ToggleAction) async throws -> Bool {
        let current = vault.urgentNotifications
        let next: Bool
        switch action {
        case .on: next = true
        case .off: next = false
        case .toggle: next = !current
        }
        try vault.setUrgentNotifications(next)
        if let onUrgentNotificationsChanged {
            await onUrgentNotificationsChanged(next)
        }
        return next
    }

    // MARK: away mode & computer mode

    /// Turns Away Mode on, off, or toggles it using `muteAll: nil` so manually enabled Pause is
    /// never cleared. Never queues writes for offline devices.
    public func setAwayMode(
        action: ToggleAction, note: String? = nil, targetMacIds: [String]? = nil, timeout: TimeInterval = 13
    ) async throws -> AwayCommandReport {
        let resolved = try await resolveTargetMacIds(targetMacIds)
        let startedAt = clock.now()
        let cleanedNote = AwayNote.clean(note)
        return try await backend.withBackgroundLease(macIds: resolved.leaseSet, readiness: .away, timeout: timeout) { snapshot in
            let macsById = Dictionary(snapshot.state.macs.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
            let desiredOn: Bool
            switch action {
            case .on:
                desiredOn = true
            case .off:
                desiredOn = false
            case .toggle:
                let anyAway = resolved.ordered.contains { id in
                    snapshot.readyMacIds.contains(id) && macsById[id].map(Self.computerMode(of:)) == .away
                }
                desiredOn = !anyAway
            }

            var outcomes: [DeviceAwayOutcome] = []
            for id in resolved.ordered {
                let name = macsById[id]?.name ?? resolved.names[id] ?? id
                guard snapshot.readyMacIds.contains(id), let mac = macsById[id] else {
                    outcomes.append(DeviceAwayOutcome(macId: id, macName: name, status: .offline))
                    continue
                }
                guard mac.caps.away else {
                    outcomes.append(DeviceAwayOutcome(macId: id, macName: name, status: .unsupported))
                    continue
                }
                let remaining = max(2, timeout - clock.now().timeIntervalSince(startedAt))
                // Preserve an existing manual away note when reapplying Away without a replacement note.
                let effectiveNote: String? = if desiredOn {
                    cleanedNote ?? (Self.computerMode(of: mac) == .away ? mac.away?.global?.note : nil)
                } else {
                    nil
                }
                do {
                    // Always pass `muteAll: nil` to preserve the Pause safety invariant.
                    let confirmed = try await backend.setAwayConfirmed(
                        macId: id, on: desiredOn, note: effectiveNote, muteAll: nil, timeout: remaining
                    )
                    if confirmed.muteAll == true {
                        outcomes.append(DeviceAwayOutcome(macId: id, macName: name, status: .preservedPaused))
                    } else {
                        let mode: ComputerMode = confirmed.global != nil ? .away : .normal
                        outcomes.append(DeviceAwayOutcome(macId: id, macName: name, status: .applied(mode)))
                    }
                } catch BackendError.macOffline {
                    outcomes.append(DeviceAwayOutcome(macId: id, macName: name, status: .offline))
                } catch let error as BackendError {
                    outcomes.append(DeviceAwayOutcome(macId: id, macName: name, status: .failed(Self.failureCode(of: error))))
                } catch {
                    outcomes.append(DeviceAwayOutcome(macId: id, macName: name, status: .failed(error.localizedDescription)))
                }
            }
            return AwayCommandReport(requestedMode: desiredOn ? .away : .normal, outcomes: outcomes)
        }
    }

    /// Sets the full 3-state computer mode (`normal`, `away`, or `paused`) on reachable targeted devices.
    public func setComputerMode(
        mode: ComputerMode, note: String? = nil, targetMacIds: [String]? = nil, timeout: TimeInterval = 13
    ) async throws -> AwayCommandReport {
        let resolved = try await resolveTargetMacIds(targetMacIds)
        let startedAt = clock.now()
        let cleanedNote = AwayNote.clean(note)
        return try await backend.withBackgroundLease(macIds: resolved.leaseSet, readiness: .away, timeout: timeout) { snapshot in
            let macsById = Dictionary(snapshot.state.macs.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
            var outcomes: [DeviceAwayOutcome] = []
            for id in resolved.ordered {
                let name = macsById[id]?.name ?? resolved.names[id] ?? id
                guard snapshot.readyMacIds.contains(id), let mac = macsById[id] else {
                    outcomes.append(DeviceAwayOutcome(macId: id, macName: name, status: .offline))
                    continue
                }
                guard mac.caps.away else {
                    outcomes.append(DeviceAwayOutcome(macId: id, macName: name, status: .unsupported))
                    continue
                }
                if mode == .paused && mac.away?.muteAll == nil {
                    outcomes.append(DeviceAwayOutcome(macId: id, macName: name, status: .unsupported))
                    continue
                }
                // Pass `muteAll` explicitly whenever supported so concurrent Pause toggles cannot leave
                // a device paused while `SetComputerModeIntent` reports Normal or Away.
                let muteAll: Bool? = mac.away?.muteAll != nil ? (mode == .paused) : nil
                // Preserve an existing manual away note when reapplying Away without a replacement note.
                let effectiveNote: String? = if mode == .away {
                    cleanedNote ?? (Self.computerMode(of: mac) == .away ? mac.away?.global?.note : nil)
                } else {
                    nil
                }
                let remaining = max(2, timeout - clock.now().timeIntervalSince(startedAt))
                do {
                    let confirmed = try await backend.setAwayConfirmed(
                        macId: id, on: mode == .away, note: effectiveNote,
                        muteAll: muteAll, timeout: remaining
                    )
                    let resultingMode = Self.computerMode(from: confirmed)
                    outcomes.append(DeviceAwayOutcome(macId: id, macName: name, status: .applied(resultingMode)))
                } catch BackendError.macOffline {
                    outcomes.append(DeviceAwayOutcome(macId: id, macName: name, status: .offline))
                } catch let error as BackendError {
                    outcomes.append(DeviceAwayOutcome(macId: id, macName: name, status: .failed(Self.failureCode(of: error))))
                } catch {
                    outcomes.append(DeviceAwayOutcome(macId: id, macName: name, status: .failed(error.localizedDescription)))
                }
            }
            return AwayCommandReport(requestedMode: mode, outcomes: outcomes)
        }
    }

    /// Sets per-session away override (`follow` / `away` / `normal` / `mute` + optional note).
    /// Rejects sessions that are already ended on the device.
    @discardableResult
    public func setSessionAway(
        macId: String, sessionId: String, setting: AwaySessionSetting, note: String? = nil, timeout: TimeInterval = 13
    ) async throws -> AwayState {
        let devices = await pairedDevices()
        guard let device = devices.first(where: { $0.id == macId }) else {
            throw IntentServiceError.deviceNotFound(macId)
        }
        let startedAt = clock.now()
        let cleanedNote = setting == .away ? AwayNote.clean(note) : nil
        return try await backend.withBackgroundLease(macIds: [macId], readiness: [.away, .agents], timeout: timeout) { snapshot in
            guard snapshot.readyMacIds.contains(macId),
                  let mac = snapshot.state.macs.first(where: { $0.id == macId })
            else {
                throw IntentServiceError.deviceOffline(device.name)
            }
            guard mac.caps.away else {
                throw IntentServiceError.deviceUnsupported(device.name)
            }
            if let liveAgent = snapshot.state.agents.first(where: { $0.macId == macId && $0.view.sessionId == sessionId }),
               liveAgent.isEnded {
                throw IntentServiceError.sessionEnded
            }
            let remaining = max(2, timeout - clock.now().timeIntervalSince(startedAt))
            do {
                return try await backend.setSessionAwayConfirmed(
                    macId: macId, sessionId: sessionId, setting: setting, note: cleanedNote, timeout: remaining
                )
            } catch BackendError.macOffline {
                throw IntentServiceError.deviceOffline(mac.name)
            } catch BackendError.timedOut {
                throw IntentServiceError.timedOut
            } catch let error as BackendError {
                throw Self.mapBackendError(error)
            } catch {
                throw IntentServiceError.backendFailure(error.localizedDescription)
            }
        }
    }

    // MARK: helpers

    static func mapBackendError(_ error: BackendError) -> IntentServiceError {
        switch error {
        case .timedOut: return .timedOut
        case .rejected(let code), .unavailable(let code), .invalid(let code):
            return .backendRejected(code)
        default:
            return .backendFailure(error.localizedDescription)
        }
    }

    static func failureCode(of error: BackendError) -> String {
        switch error {
        case .timedOut: return "timeout"
        case .rejected(let code), .unavailable(let code), .invalid(let code): return code
        case .macOffline: return "offline"
        case .unknownMac: return "unknownMac"
        case .unknownRequest: return "notFound"
        case .cancelled: return "cancelled"
        case .tooLarge: return "tooLarge"
        }
    }

    public static func confirmedSessionMode(sessionId: String, in state: AwayState) -> AwaySessionMode {
        guard let session = state.sessions.first(where: { $0.sessionId == sessionId }) else { return .follow }
        return AwaySessionMode(rawValue: session.mode) ?? .follow
    }

    static func computerMode(of mac: MacState) -> ComputerMode {
        guard let away = mac.away else { return .normal }
        return computerMode(from: away)
    }

    static func computerMode(from away: AwayState) -> ComputerMode {
        if away.muteAll == true { return .paused }
        return away.global == nil ? .normal : .away
    }

    static func modeWireName(_ mode: ComputerMode) -> String {
        switch mode {
        case .normal: "normal"
        case .away: "away"
        case .paused: "paused"
        }
    }

    static func parseModeWireName(_ raw: String) -> ComputerMode {
        switch raw {
        case "paused": .paused
        case "away": .away
        default: .normal
        }
    }
}
