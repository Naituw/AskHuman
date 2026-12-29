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
    public var iconSymbol: String
    public var isDirectMode: Bool

    public init(id: String, name: String, iconSymbol: String, isDirectMode: Bool) {
        self.id = id
        self.name = name
        self.iconSymbol = iconSymbol
        self.isDirectMode = isDirectMode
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
}

/// Domain errors thrown by headless intent orchestration.
public enum IntentServiceError: Error, Sendable, Equatable {
    case noPairedDevices
    case deviceNotFound(String)
    case deviceOffline(String)
    case deviceUnsupported(String)
    case noTodoProjectSelected
    case todoEmpty
    case todoTooLong(limit: Int)
    case todoProjectGone(String?)
    case todoRefused(String)
    case todoSaveFailed
    case icloudUnreachable
    case timedOut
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

    public init(
        backend: RemoteBackend,
        vault: Vault,
        store: LocalStore,
        preferences: IntentPreferences = IntentPreferences(),
        clock: EngineClock = SystemEngineClock(),
        onUrgentNotificationsChanged: (@Sendable (Bool) async -> Void)? = nil
    ) {
        self.backend = backend
        self.vault = vault
        self.store = store
        self.preferences = preferences
        self.clock = clock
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
                        id: live.id, name: live.name, iconSymbol: live.effectiveIcon.sfSymbol,
                        isDirectMode: live.isDirectMode
                    )
                }
                return PairedDeviceSnapshot(
                    id: record.macId, name: record.displayName, iconSymbol: record.effectiveIcon.sfSymbol,
                    isDirectMode: record.direct != nil
                )
            }
        }
        return state.macs.map { mac in
            PairedDeviceSnapshot(
                id: mac.id, name: mac.name, iconSymbol: mac.effectiveIcon.sfSymbol,
                isDirectMode: mac.isDirectMode
            )
        }
    }

    func resolveTargetMacIds(_ requested: [String]?) async throws -> (ordered: [String], leaseSet: Set<String>?, names: [String: String]) {
        let all = await pairedDevices()
        guard !all.isEmpty else { throw IntentServiceError.noPairedDevices }
        let names = Dictionary(all.map { ($0.id, $0.name) }, uniquingKeysWith: { first, _ in first })
        let requestedList = (requested ?? []).filter { !$0.isEmpty }
        if requestedList.isEmpty {
            return (all.map(\.id), nil, names)
        }
        var seen = Set<String>()
        var ordered: [String] = []
        for id in requestedList where seen.insert(id).inserted {
            guard names[id] != nil else { throw IntentServiceError.deviceNotFound(id) }
            ordered.append(id)
        }
        return (ordered, Set(ordered), names)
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
                do {
                    // Always pass `muteAll: nil` to preserve the Pause safety invariant.
                    let confirmed = try await backend.setAwayConfirmed(
                        macId: id, on: desiredOn, note: desiredOn ? cleanedNote : nil, muteAll: nil, timeout: remaining
                    )
                    if confirmed.muteAll == true {
                        outcomes.append(DeviceAwayOutcome(macId: id, macName: name, status: .preservedPaused))
                    } else {
                        let mode: ComputerMode = confirmed.global != nil ? .away : .normal
                        outcomes.append(DeviceAwayOutcome(macId: id, macName: name, status: .applied(mode)))
                    }
                } catch BackendError.macOffline {
                    outcomes.append(DeviceAwayOutcome(macId: id, macName: name, status: .offline))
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
                let remaining = max(2, timeout - clock.now().timeIntervalSince(startedAt))
                do {
                    let confirmed = try await backend.setAwayConfirmed(
                        macId: id, on: mode == .away, note: mode == .away ? cleanedNote : nil,
                        muteAll: muteAll, timeout: remaining
                    )
                    let resultingMode = Self.computerMode(from: confirmed)
                    outcomes.append(DeviceAwayOutcome(macId: id, macName: name, status: .applied(resultingMode)))
                } catch BackendError.macOffline {
                    outcomes.append(DeviceAwayOutcome(macId: id, macName: name, status: .offline))
                } catch {
                    outcomes.append(DeviceAwayOutcome(macId: id, macName: name, status: .failed(error.localizedDescription)))
                }
            }
            return AwayCommandReport(requestedMode: mode, outcomes: outcomes)
        }
    }

    /// Sets per-session away override (`follow` / `away` / `normal` / `mute` + optional note).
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
        return try await backend.withBackgroundLease(macIds: [macId], readiness: .away, timeout: timeout) { snapshot in
            guard snapshot.readyMacIds.contains(macId),
                  let mac = snapshot.state.macs.first(where: { $0.id == macId })
            else {
                throw IntentServiceError.deviceOffline(device.name)
            }
            guard mac.caps.away else {
                throw IntentServiceError.deviceUnsupported(device.name)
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
            } catch {
                throw IntentServiceError.backendFailure(error.localizedDescription)
            }
        }
    }

    // MARK: helpers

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
