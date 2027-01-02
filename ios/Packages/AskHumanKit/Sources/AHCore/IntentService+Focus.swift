import Foundation
import AHProtocol
import AHStore

// Focus Filter state machine (`SetFocusFilterIntent`):
// - On Focus ON: applies configured mode / urgent notifications override while tracking ONLY what
//   Focus Filter itself turned on, never clobbering manual Away or Pause on Mac/in-app.
// - On Focus OFF (iOS re-invokes with default parameters): by default reverts ONLY devices/settings
//   that Focus Filter changed and are still in the Focus-applied state; if the user opted into
//   `alwaysReturnToNormalOnExit`, explicitly resets targeted devices to Normal.

public enum FocusComputerModeChoice: String, Sendable, Equatable, Hashable {
    case unchanged
    case normal
    case away
    case paused
}

public enum FocusUrgentChoice: String, Sendable, Equatable, Hashable {
    case unchanged
    case on
    case off
}

public struct FocusFilterRequest: Sendable, Equatable {
    public var computerMode: FocusComputerModeChoice
    public var note: String?
    /// `nil` or empty targets all paired devices.
    public var targetMacIds: [String]?
    public var urgentNotifications: FocusUrgentChoice
    /// When true, Focus exit explicitly resets targeted devices to `.normal`.
    public var alwaysReturnToNormalOnExit: Bool

    public init(
        computerMode: FocusComputerModeChoice = .unchanged,
        note: String? = nil,
        targetMacIds: [String]? = nil,
        urgentNotifications: FocusUrgentChoice = .unchanged,
        alwaysReturnToNormalOnExit: Bool = false
    ) {
        self.computerMode = computerMode
        self.note = note
        self.targetMacIds = targetMacIds
        self.urgentNotifications = urgentNotifications
        self.alwaysReturnToNormalOnExit = alwaysReturnToNormalOnExit
    }

    /// `alwaysReturnToNormalOnExit` only applies when a computer mode change is configured.
    public var effectiveAlwaysReturnToNormalOnExit: Bool {
        computerMode != .unchanged && alwaysReturnToNormalOnExit
    }

    /// iOS signals Focus deactivation by invoking `SetFocusFilterIntent.perform()` with default values.
    /// Leaving both Computer Mode and Urgent Notifications unchanged never arms a silent exit reset.
    public var isDefaultExitInvocation: Bool {
        computerMode == .unchanged && urgentNotifications == .unchanged
    }
}

public struct FocusFilterReport: Sendable, Equatable {
    public enum Phase: Sendable, Equatable {
        case activated
        case deactivated
        case noOp
    }

    public var phase: Phase
    public var changedMacIds: [String]
    public var skippedManualMacIds: [String]
    public var unreachableMacIds: [String]
    public var urgentNotificationsChangedTo: Bool?

    public init(
        phase: Phase,
        changedMacIds: [String] = [],
        skippedManualMacIds: [String] = [],
        unreachableMacIds: [String] = [],
        urgentNotificationsChangedTo: Bool? = nil
    ) {
        self.phase = phase
        self.changedMacIds = changedMacIds
        self.skippedManualMacIds = skippedManualMacIds
        self.unreachableMacIds = unreachableMacIds
        self.urgentNotificationsChangedTo = urgentNotificationsChangedTo
    }
}

extension IntentService {
    @discardableResult
    public func applyFocusFilter(
        _ request: FocusFilterRequest, timeout: TimeInterval = 13
    ) async throws -> FocusFilterReport {
        if request.isDefaultExitInvocation {
            return try await deactivateFocusFilter(timeout: timeout)
        }
        return try await activateFocusFilter(request, timeout: timeout)
    }

    // MARK: activate (Focus ON or switching between two Focus Filters)

    private func activateFocusFilter(
        _ request: FocusFilterRequest, timeout: TimeInterval
    ) async throws -> FocusFilterReport {
        let previousState = store.focusFilterState()
        let startedAt = clock.now()
        var changedMacIds: [String] = []
        var skippedManualMacIds: [String] = []
        var unreachableMacIds: [String] = []

        // 1. Local Urgent Notifications override (works offline with zero network latency).
        var nextUrgentOverride = previousState?.urgentNotificationsOverride
        var urgentChangedTo: Bool?
        switch request.urgentNotifications {
        case .on, .off:
            let desired = request.urgentNotifications == .on
            let current = vault.urgentNotifications
            let baseline = previousState?.urgentNotificationsOverride?.previousValue ?? current
            if desired == baseline {
                nextUrgentOverride = nil
            } else {
                nextUrgentOverride = FocusUrgentOverride(previousValue: baseline, appliedValue: desired)
            }
            if current != desired {
                _ = try await setUrgentNotifications(desired ? .on : .off)
                urgentChangedTo = desired
            }
        case .unchanged:
            // Switching from Focus A (which overrode urgent notifications) to Focus B (which leaves it unchanged).
            if let prior = previousState?.urgentNotificationsOverride {
                if vault.urgentNotifications == prior.appliedValue {
                    _ = try await setUrgentNotifications(prior.previousValue ? .on : .off)
                    urgentChangedTo = prior.previousValue
                }
                nextUrgentOverride = nil
            }
        }

        // 2. Computer mode changes on paired devices (skip network altogether if untouched & nothing to restore).
        let normalizedRequestedTargets = (request.targetMacIds ?? []).filter { !$0.isEmpty }
        let priorDevices = previousState?.appliedDevices ?? [:]
        let priorAlwaysRestore = previousState?.alwaysRestoreNormal == true
        var nextAppliedDevices: [String: FocusAppliedDevice] = [:]

        let needsNetwork = request.computerMode != .unchanged || !priorDevices.isEmpty || priorAlwaysRestore
        if needsNetwork {
            let allDevices = await pairedDevices()
            let allIds = Set(allDevices.map(\.id))
            let targetOrdered: [String]
            if request.computerMode == .unchanged {
                targetOrdered = []
            } else if normalizedRequestedTargets.isEmpty {
                targetOrdered = allDevices.map(\.id)
            } else {
                targetOrdered = normalizedRequestedTargets.filter { allIds.contains($0) }
            }
            let targetSet = Set(targetOrdered)

            // When switching directly from Focus A (with `alwaysRestoreNormal`) to Focus B, explicitly reset
            // Focus A's targeted devices that Focus B is not taking over.
            let priorAlwaysRestoreIds: [String]
            if priorAlwaysRestore {
                if let priorTargets = previousState?.targetMacIds, !priorTargets.isEmpty {
                    priorAlwaysRestoreIds = priorTargets.filter { allIds.contains($0) && !targetSet.contains($0) }
                } else {
                    priorAlwaysRestoreIds = allDevices.map(\.id).filter { !targetSet.contains($0) }
                }
            } else {
                priorAlwaysRestoreIds = []
            }
            let priorAlwaysRestoreSet = Set(priorAlwaysRestoreIds)

            // Any remaining device previously owned by Focus A that is no longer targeted by Focus B gets smart-restored.
            let droppedFromPrior = priorDevices.keys
                .filter { allIds.contains($0) && !targetSet.contains($0) && !priorAlwaysRestoreSet.contains($0) }
                .sorted()
            let leaseTargets = targetSet.union(priorAlwaysRestoreSet).union(droppedFromPrior)

            if !leaseTargets.isEmpty {
                let coversAll = (request.computerMode != .unchanged && normalizedRequestedTargets.isEmpty)
                    || (priorAlwaysRestore && (previousState?.targetMacIds?.isEmpty ?? true))
                let leaseArg: Set<String>? = coversAll ? nil : leaseTargets
                try await backend.withBackgroundLease(macIds: leaseArg, readiness: .away, timeout: timeout) { snapshot in
                    let macsById = Dictionary(snapshot.state.macs.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })

                    // Reset devices left behind by an earlier Focus with `alwaysRestoreNormal = true`.
                    for id in priorAlwaysRestoreIds {
                        guard snapshot.readyMacIds.contains(id), let mac = macsById[id] else {
                            unreachableMacIds.append(id)
                            if var record = priorDevices[id] {
                                record.previousMode = "normal"
                                record.previousNote = nil
                                nextAppliedDevices[id] = record
                            }
                            continue
                        }
                        guard mac.caps.away else { continue }
                        let current = Self.computerMode(of: mac)
                        guard current != .normal else { continue }
                        let muteAll: Bool? = mac.away?.muteAll != nil ? false : nil
                        let remaining = max(2, timeout - clock.now().timeIntervalSince(startedAt))
                        do {
                            _ = try await backend.setAwayConfirmed(
                                macId: id, on: false, note: nil, muteAll: muteAll, timeout: remaining
                            )
                            changedMacIds.append(id)
                        } catch {
                            unreachableMacIds.append(id)
                            if var record = priorDevices[id] {
                                record.previousMode = "normal"
                                record.previousNote = nil
                                nextAppliedDevices[id] = record
                            }
                        }
                    }

                    // Smart-restore any devices dropped when switching between Focus Filters.
                    for id in droppedFromPrior {
                        guard let record = priorDevices[id] else { continue }
                        guard snapshot.readyMacIds.contains(id), let mac = macsById[id] else {
                            unreachableMacIds.append(id)
                            nextAppliedDevices[id] = record
                            continue
                        }
                        let remaining = max(2, timeout - clock.now().timeIntervalSince(startedAt))
                        switch await smartRestoreDevice(mac: mac, record: record, timeout: remaining) {
                        case .restored:
                            changedMacIds.append(id)
                        case .skippedManual:
                            skippedManualMacIds.append(id)
                        case .failed:
                            unreachableMacIds.append(id)
                            nextAppliedDevices[id] = record
                        }
                    }

                    // Apply requested mode to target devices.
                    if let desiredMode = Self.computerMode(for: request.computerMode) {
                        let cleanedNote = desiredMode == .away ? AwayNote.clean(request.note) : nil
                        for id in targetOrdered {
                            guard snapshot.readyMacIds.contains(id), let mac = macsById[id] else {
                                unreachableMacIds.append(id)
                                // Preserve prior Focus ownership across transient disconnects so exit still restores.
                                if let prior = priorDevices[id] { nextAppliedDevices[id] = prior }
                                continue
                            }
                            guard mac.caps.away else { continue }
                            if desiredMode == .paused && mac.away?.muteAll == nil { continue }

                            let currentMode = Self.computerMode(of: mac)
                            let currentNote = mac.away?.global?.note
                            // Only treat `prior` as still owned by Focus if the live Mac state matches what Focus applied;
                            // if the user manually changed mode/note in the meantime, protect that manual state like `prior == nil`.
                            let activePrior = priorDevices[id].flatMap {
                                Self.matchesFocusAppliedState(mac: mac, record: $0) ? $0 : nil
                            }

                            // Never clobber an Away or Pause mode that the user enabled manually before or during Focus.
                            if activePrior == nil {
                                if desiredMode == .away && (currentMode == .away || currentMode == .paused) {
                                    skippedManualMacIds.append(id)
                                    continue
                                }
                                if desiredMode == .paused && currentMode == .paused {
                                    skippedManualMacIds.append(id)
                                    continue
                                }
                                if desiredMode == .normal && currentMode == .normal {
                                    continue
                                }
                            } else if currentMode == desiredMode,
                                      desiredMode != .away || currentNote == cleanedNote {
                                // Already in the Focus-applied mode from prior Focus; keep tracking ownership.
                                nextAppliedDevices[id] = activePrior
                                continue
                            }

                            let muteAll: Bool?
                            switch desiredMode {
                            case .paused:
                                muteAll = true
                            case .normal:
                                muteAll = mac.away?.muteAll != nil ? false : nil
                            case .away:
                                // Only clear Pause if Focus itself paused this device; otherwise keep `nil` to protect manual Pause.
                                muteAll = (activePrior?.appliedMode == "paused") ? false : nil
                            }
                            let remaining = max(2, timeout - clock.now().timeIntervalSince(startedAt))
                            do {
                                let confirmed = try await backend.setAwayConfirmed(
                                    macId: id, on: desiredMode == .away, note: cleanedNote,
                                    muteAll: muteAll, timeout: remaining
                                )
                                let actualMode = Self.computerMode(from: confirmed)
                                changedMacIds.append(id)
                                let baselineMode = activePrior?.previousMode ?? Self.modeWireName(currentMode)
                                let baselineNote = activePrior?.previousNote ?? currentNote
                                if Self.modeWireName(actualMode) != baselineMode ||
                                    (actualMode == .away && confirmed.global?.note != baselineNote) {
                                    nextAppliedDevices[id] = FocusAppliedDevice(
                                        macId: id,
                                        appliedMode: Self.modeWireName(actualMode),
                                        previousMode: baselineMode,
                                        appliedNote: confirmed.global?.note,
                                        previousNote: baselineNote,
                                        appliedAt: clock.now()
                                    )
                                }
                            } catch {
                                unreachableMacIds.append(id)
                                if let activePrior { nextAppliedDevices[id] = activePrior }
                            }
                        }
                    }
                }
            }
        }

        let persistedTargets: [String]? = (request.computerMode != .unchanged && !normalizedRequestedTargets.isEmpty)
            ? normalizedRequestedTargets
            : nil
        let nextState = FocusFilterState(
            appliedDevices: nextAppliedDevices,
            urgentNotificationsOverride: nextUrgentOverride,
            alwaysRestoreNormal: request.effectiveAlwaysReturnToNormalOnExit,
            targetMacIds: persistedTargets,
            updatedAt: clock.now()
        )
        store.saveFocusFilterState(nextState)

        return FocusFilterReport(
            phase: .activated,
            changedMacIds: changedMacIds,
            skippedManualMacIds: skippedManualMacIds,
            unreachableMacIds: unreachableMacIds,
            urgentNotificationsChangedTo: urgentChangedTo
        )
    }

    // MARK: deactivate (Focus OFF)

    private func deactivateFocusFilter(timeout: TimeInterval) async throws -> FocusFilterReport {
        guard let saved = store.focusFilterState() else {
            return FocusFilterReport(phase: .noOp)
        }
        let startedAt = clock.now()
        var changedMacIds: [String] = []
        var skippedManualMacIds: [String] = []
        var unreachableMacIds: [String] = []
        var urgentChangedTo: Bool?

        // 1. Restore local Urgent Notifications only if it still holds the Focus-applied value.
        if let override = saved.urgentNotificationsOverride, vault.urgentNotifications == override.appliedValue {
            _ = try await setUrgentNotifications(override.previousValue ? .on : .off)
            urgentChangedTo = override.previousValue
        }

        // 2. Restore computer modes only when needed (skip network if no devices were changed and not always-reset).
        let allDevices = await pairedDevices()
        let allIds = Set(allDevices.map(\.id))
        let alwaysRestoreOrdered: [String]
        if saved.alwaysRestoreNormal {
            if let targets = saved.targetMacIds, !targets.isEmpty {
                alwaysRestoreOrdered = targets.filter { allIds.contains($0) }
            } else {
                alwaysRestoreOrdered = allDevices.map(\.id)
            }
        } else {
            alwaysRestoreOrdered = []
        }
        let alwaysRestoreSet = Set(alwaysRestoreOrdered)
        // Also smart-restore any carried-over Focus-owned devices outside a subset `targetMacIds`.
        let smartRestoreIds = saved.appliedDevices.keys
            .filter { allIds.contains($0) && !alwaysRestoreSet.contains($0) }
            .sorted()
        let restoreIds = alwaysRestoreOrdered + smartRestoreIds
        let leaseArg: Set<String>? = (saved.alwaysRestoreNormal && (saved.targetMacIds?.isEmpty ?? true))
            ? nil
            : Set(restoreIds)

        var remainingAppliedDevices: [String: FocusAppliedDevice] = [:]
        var remainingAlwaysRestoreIds: [String] = []
        if !restoreIds.isEmpty {
            try await backend.withBackgroundLease(macIds: leaseArg, readiness: .away, timeout: timeout) { snapshot in
                let macsById = Dictionary(snapshot.state.macs.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
                for id in alwaysRestoreOrdered {
                    guard snapshot.readyMacIds.contains(id), let mac = macsById[id] else {
                        unreachableMacIds.append(id)
                        remainingAlwaysRestoreIds.append(id)
                        if var record = saved.appliedDevices[id] {
                            record.previousMode = "normal"
                            record.previousNote = nil
                            remainingAppliedDevices[id] = record
                        }
                        continue
                    }
                    guard mac.caps.away else { continue }
                    let remaining = max(2, timeout - clock.now().timeIntervalSince(startedAt))
                    let current = Self.computerMode(of: mac)
                    guard current != .normal else { continue }
                    let muteAll: Bool? = mac.away?.muteAll != nil ? false : nil
                    do {
                        _ = try await backend.setAwayConfirmed(
                            macId: id, on: false, note: nil, muteAll: muteAll, timeout: remaining
                        )
                        changedMacIds.append(id)
                    } catch {
                        unreachableMacIds.append(id)
                        remainingAlwaysRestoreIds.append(id)
                        if var record = saved.appliedDevices[id] {
                            record.previousMode = "normal"
                            record.previousNote = nil
                            remainingAppliedDevices[id] = record
                        }
                    }
                }
                for id in smartRestoreIds {
                    guard let record = saved.appliedDevices[id] else { continue }
                    guard snapshot.readyMacIds.contains(id), let mac = macsById[id] else {
                        unreachableMacIds.append(id)
                        remainingAppliedDevices[id] = record
                        continue
                    }
                    let remaining = max(2, timeout - clock.now().timeIntervalSince(startedAt))
                    switch await smartRestoreDevice(mac: mac, record: record, timeout: remaining) {
                    case .restored:
                        changedMacIds.append(id)
                    case .skippedManual:
                        skippedManualMacIds.append(id)
                    case .failed:
                        unreachableMacIds.append(id)
                        remainingAppliedDevices[id] = record
                    }
                }
            }
        }

        if remainingAppliedDevices.isEmpty && remainingAlwaysRestoreIds.isEmpty {
            store.saveFocusFilterState(nil)
        } else {
            // Preserve each unreachable device's exact restore intent: failed `alwaysReturnToNormal`
            // targets stay scoped to `.normal` reset, while failed smart-restore devices keep their records.
            store.saveFocusFilterState(FocusFilterState(
                appliedDevices: remainingAppliedDevices,
                urgentNotificationsOverride: nil,
                alwaysRestoreNormal: !remainingAlwaysRestoreIds.isEmpty,
                targetMacIds: remainingAlwaysRestoreIds.isEmpty ? nil : remainingAlwaysRestoreIds,
                updatedAt: clock.now()
            ))
        }
        return FocusFilterReport(
            phase: .deactivated,
            changedMacIds: changedMacIds,
            skippedManualMacIds: skippedManualMacIds,
            unreachableMacIds: unreachableMacIds,
            urgentNotificationsChangedTo: urgentChangedTo
        )
    }

    private enum SmartRestoreOutcome {
        case restored
        case skippedManual
        case failed
    }

    private static func matchesFocusAppliedState(mac: MacState, record: FocusAppliedDevice) -> Bool {
        let currentMode = computerMode(of: mac)
        guard modeWireName(currentMode) == record.appliedMode else {
            return false
        }
        // If Focus applied Away with a specific note and the user manually changed the away note,
        // treat that as a manual override and preserve it.
        if currentMode == .away, mac.away?.global?.note != record.appliedNote {
            return false
        }
        return true
    }

    /// Reverts a device ONLY if its live mode still matches what Focus Filter applied, distinguishing
    /// manual user overrides from network/timeout failures.
    private func smartRestoreDevice(
        mac: MacState, record: FocusAppliedDevice, timeout: TimeInterval
    ) async -> SmartRestoreOutcome {
        guard Self.matchesFocusAppliedState(mac: mac, record: record) else {
            return .skippedManual
        }
        let targetMode = Self.parseModeWireName(record.previousMode)
        if targetMode == .paused && mac.away?.muteAll == nil {
            return .failed
        }
        let muteAll: Bool?
        switch targetMode {
        case .paused:
            muteAll = true
        case .away, .normal:
            // Only send `muteAll: false` when Focus Filter itself enabled Pause.
            muteAll = (record.appliedMode == "paused") ? false : nil
        }
        do {
            _ = try await backend.setAwayConfirmed(
                macId: mac.id,
                on: targetMode == .away,
                note: targetMode == .away ? record.previousNote : nil,
                muteAll: muteAll,
                timeout: timeout
            )
            return .restored
        } catch {
            return .failed
        }
    }

    private static func computerMode(for choice: FocusComputerModeChoice) -> ComputerMode? {
        switch choice {
        case .unchanged: nil
        case .normal: .normal
        case .away: .away
        case .paused: .paused
        }
    }
}
