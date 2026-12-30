import Foundation
import AHProtocol
import AHStore

// Read-only status/list queries and safe non-blocking note acknowledgement batching.

/// Aggregate status across one or more paired computers, distinguishing mixed and offline states.
public enum ComputerStatusMode: String, Sendable, Equatable, Hashable {
    case normal
    case away
    case paused
    case mixed
    case unavailable
}

public struct DeviceStatusEntry: Sendable, Equatable, Identifiable {
    public var id: String
    public var name: String
    public var online: Bool
    public var mode: ComputerMode
    public var awayNote: String?
    public var autoRepliesCount: Int
    public var pendingQuestionsCount: Int
    public var escalatedWaitingCount: Int
    public var workingAgentsCount: Int

    public init(
        id: String, name: String, online: Bool, mode: ComputerMode, awayNote: String?,
        autoRepliesCount: Int, pendingQuestionsCount: Int, escalatedWaitingCount: Int, workingAgentsCount: Int
    ) {
        self.id = id
        self.name = name
        self.online = online
        self.mode = mode
        self.awayNote = awayNote
        self.autoRepliesCount = autoRepliesCount
        self.pendingQuestionsCount = pendingQuestionsCount
        self.escalatedWaitingCount = escalatedWaitingCount
        self.workingAgentsCount = workingAgentsCount
    }
}

public struct ComputerStatusSummary: Sendable, Equatable {
    public var devices: [DeviceStatusEntry]
    public var onlineCount: Int
    public var totalCount: Int
    /// Whether this summary covers every currently paired device (as opposed to a chosen subset).
    public var isAllPairedDevices: Bool
    /// Honest aggregate status: distinguishes `.mixed` and `.unavailable` from uniform modes.
    public var statusMode: ComputerStatusMode
    /// Legacy uniform mode projection (`paused` > `away` > `normal`).
    public var mode: ComputerMode
    public var pausedCount: Int
    public var awayCount: Int
    public var normalCount: Int
    /// Only populated when `statusMode == .away` so an Away note is never attached under a Paused/Mixed label.
    public var awayNote: String?
    public var autoRepliesCount: Int
    public var pendingQuestionsCount: Int
    public var escalatedWaitingCount: Int
    public var workingAgentsCount: Int

    public var isOnline: Bool { onlineCount > 0 }

    public init(devices: [DeviceStatusEntry], isAllPairedDevices: Bool = true) {
        self.devices = devices
        self.totalCount = devices.count
        self.isAllPairedDevices = isAllPairedDevices
        let onlineDevices = devices.filter(\.online)
        self.onlineCount = onlineDevices.count
        self.pausedCount = onlineDevices.filter { $0.mode == .paused }.count
        self.awayCount = onlineDevices.filter { $0.mode == .away }.count
        self.normalCount = onlineDevices.filter { $0.mode == .normal }.count

        if onlineDevices.isEmpty {
            self.statusMode = .unavailable
            self.mode = .normal
        } else {
            let distinct = Set(onlineDevices.map(\.mode))
            if distinct.count > 1 {
                self.statusMode = .mixed
            } else {
                switch onlineDevices[0].mode {
                case .normal: self.statusMode = .normal
                case .away: self.statusMode = .away
                case .paused: self.statusMode = .paused
                }
            }
            if pausedCount > 0 {
                self.mode = .paused
            } else if awayCount > 0 {
                self.mode = .away
            } else {
                self.mode = .normal
            }
        }
        self.awayNote = (self.statusMode == .away)
            ? onlineDevices.first(where: { $0.awayNote != nil })?.awayNote
            : nil
        self.autoRepliesCount = onlineDevices.reduce(0) { $0 + $1.autoRepliesCount }
        self.pendingQuestionsCount = onlineDevices.reduce(0) { $0 + $1.pendingQuestionsCount }
        self.escalatedWaitingCount = onlineDevices.reduce(0) { $0 + $1.escalatedWaitingCount }
        self.workingAgentsCount = onlineDevices.reduce(0) { $0 + $1.workingAgentsCount }
    }
}

public struct PendingQuestionSnapshot: Identifiable, Sendable, Equatable {
    public var id: String
    public var macId: String
    public var macName: String
    public var requestId: String
    public var title: String
    public var preview: String
    public var agentKind: String
    public var agentName: String
    public var projectKey: String
    public var projectName: String
    public var kind: String
    public var isNote: Bool
    public var isAwayReport: Bool
    /// `false` only while an `ask` request's full body has not hydrated yet (`view == nil`).
    public var isClassificationKnown: Bool
    public var isEscalated: Bool
    public var createdAt: Date

    public init(item: InboxItem) {
        self.id = item.id
        self.macId = item.macId
        self.macName = item.macName
        self.requestId = item.requestId
        self.title = item.displayTitle
        self.preview = item.view?.previewLine.isEmpty == false ? item.view!.previewLine : item.summary.preview
        self.agentKind = item.summary.agent.kind
        self.agentName = item.summary.agent.label
        self.projectKey = item.summary.project.key
        self.projectName = item.summary.project.name
        self.kind = item.summary.kind
        self.isNote = item.view?.ask?.isNote == true
        self.isAwayReport = item.view?.ask?.awayReport == true
        self.isClassificationKnown = item.summary.kind != "ask" || item.view != nil
        self.isEscalated = item.view?.escalated ?? item.summary.escalated
        self.createdAt = item.createdAt
    }

    public init(cached: CachedRequest, macName: String) {
        self.id = cached.id
        self.macId = cached.macId
        self.macName = macName
        self.requestId = cached.requestId
        self.title = SessionTitle.clean(cached.view?.sessionTitle ?? cached.summary.sessionTitle) ?? cached.summary.agent.label
        self.preview = cached.view?.previewLine.isEmpty == false ? cached.view!.previewLine : cached.summary.preview
        self.agentKind = cached.summary.agent.kind
        self.agentName = cached.summary.agent.label
        self.projectKey = cached.summary.project.key
        self.projectName = cached.summary.project.name
        self.kind = cached.summary.kind
        self.isNote = cached.view?.ask?.isNote == true
        self.isAwayReport = cached.view?.ask?.awayReport == true
        self.isClassificationKnown = cached.summary.kind != "ask" || cached.view != nil
        self.isEscalated = cached.view?.escalated ?? cached.summary.escalated
        self.createdAt = Date(timeIntervalSince1970: TimeInterval(cached.summary.createdAt) / 1000)
    }
}

/// Project-grouped section of pending requests matching Inbox grouping (`macId/projectKey`, newest first).
public struct PendingRequestSection: Identifiable, Sendable, Equatable {
    public var id: String
    public var projectName: String
    public var macId: String
    public var macName: String
    public var items: [PendingQuestionSnapshot]

    public init(id: String, projectName: String, macId: String, macName: String, items: [PendingQuestionSnapshot]) {
        self.id = id
        self.projectName = projectName
        self.macId = macId
        self.macName = macName
        self.items = items
    }
}

public struct PendingQuestionsReport: Sendable, Equatable {
    public var items: [PendingQuestionSnapshot]
    public var unreachableMacNames: [String]
    public var unreachableMacIds: Set<String>
    public var checkedMacCount: Int
    /// Ask requests whose full body had not arrived yet when `includeNotes == false` (excluded to avoid leaking notes).
    public var unclassifiedCount: Int

    public init(
        items: [PendingQuestionSnapshot],
        unreachableMacNames: [String],
        unreachableMacIds: Set<String> = [],
        checkedMacCount: Int = 0,
        unclassifiedCount: Int = 0
    ) {
        self.items = items
        self.unreachableMacNames = unreachableMacNames
        self.unreachableMacIds = unreachableMacIds
        self.checkedMacCount = checkedMacCount
        self.unclassifiedCount = unclassifiedCount
    }
}

public enum AgentStateQueryFilter: String, Sendable, Equatable, Hashable {
    case active
    case waiting
    case working
    case idle
    case ended
    case all

    public func matches(_ item: AgentItem) -> Bool {
        switch self {
        case .active:
            return item.view.state == "waiting" || item.isWorking
        case .waiting:
            return item.view.state == "waiting"
        case .working:
            return item.isWorking
        case .idle:
            return item.effectiveBucket == "idle"
        case .ended:
            return item.isEnded
        case .all:
            return true
        }
    }
}

public struct AgentSessionSnapshot: Identifiable, Sendable, Equatable {
    public var id: String
    public var macId: String
    public var macName: String
    public var agentKey: String
    public var sessionId: String
    public var title: String
    public var agentKind: String
    public var agentName: String
    public var projectName: String
    /// Stable machine bucket (`waiting`, `working`, `idle`, `ended`).
    public var state: String
    public var isWaitingChildren: Bool
    public var isParkedOnBackground: Bool

    public var isEnded: Bool { state == "ended" }

    public init(item: AgentItem) {
        self.id = item.id
        self.macId = item.macId
        self.macName = item.macName
        self.agentKey = item.agentKey
        self.sessionId = item.view.sessionId
        let cleanedTitle = SessionTitle.clean(item.view.title)
        let cleanedProject = item.view.project.name.trimmingCharacters(in: .whitespacesAndNewlines)
        self.title = cleanedTitle ?? (cleanedProject.isEmpty ? item.view.kindLabel : cleanedProject)
        self.agentKind = item.view.kind
        self.agentName = item.view.kindLabel
        self.projectName = item.view.project.name
        self.state = item.effectiveBucket
        self.isWaitingChildren = item.isWaitingChildren
        self.isParkedOnBackground = item.isParkedOnBackground
    }
}

public struct ActiveAgentsReport: Sendable, Equatable {
    public var agents: [AgentSessionSnapshot]
    public var unreachableMacNames: [String]
    public var checkedMacCount: Int

    public init(agents: [AgentSessionSnapshot], unreachableMacNames: [String], checkedMacCount: Int = 0) {
        self.agents = agents
        self.unreachableMacNames = unreachableMacNames
        self.checkedMacCount = checkedMacCount
    }
}

public struct AcknowledgeNotesReport: Sendable, Equatable {
    public var acknowledgedCount: Int
    public var alreadyResolvedCount: Int
    public var unconfirmedCount: Int
    public var skippedDraftCount: Int
    public var unclassifiedCount: Int
    public var failedCount: Int
    public var unreachableMacNames: [String]
    public var checkedMacCount: Int

    public init(
        acknowledgedCount: Int = 0,
        alreadyResolvedCount: Int = 0,
        unconfirmedCount: Int = 0,
        skippedDraftCount: Int = 0,
        unclassifiedCount: Int = 0,
        failedCount: Int = 0,
        unreachableMacNames: [String] = [],
        checkedMacCount: Int = 0
    ) {
        self.acknowledgedCount = acknowledgedCount
        self.alreadyResolvedCount = alreadyResolvedCount
        self.unconfirmedCount = unconfirmedCount
        self.skippedDraftCount = skippedDraftCount
        self.unclassifiedCount = unclassifiedCount
        self.failedCount = failedCount
        self.unreachableMacNames = unreachableMacNames
        self.checkedMacCount = checkedMacCount
    }
}

extension IntentService {
    /// Read-only status snapshot across all or selected paired devices.
    public func computerStatus(
        targetMacIds: [String]? = nil, timeout: TimeInterval = 13
    ) async throws -> ComputerStatusSummary {
        let resolved = try await resolveTargetMacIds(targetMacIds)
        let isAllPaired = targetMacIds == nil || targetMacIds?.isEmpty == true || resolved.ordered.count == resolved.totalPaired
        return try await backend.withBackgroundLease(
            macIds: resolved.leaseSet, readiness: [.inbox, .agents, .away], timeout: timeout
        ) { snapshot in
            let entries = Self.buildStatusEntries(
                orderedIds: resolved.ordered, names: resolved.names, snapshot: snapshot
            )
            return ComputerStatusSummary(devices: entries, isAllPairedDevices: isAllPaired)
        }
    }

    /// Resolves status entries for multiple saved device groups in one lease while ignoring unpaired IDs
    /// so one stale identifier never invalidates other valid device groups.
    public func computerStatusForGroups(
        groups: [[String]], timeout: TimeInterval = 8
    ) async -> [ComputerStatusSummary?] {
        let allPaired = await pairedDevices()
        guard !allPaired.isEmpty else { return Array(repeating: nil, count: groups.count) }
        let pairedById = Dictionary(allPaired.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        let names = Dictionary(allPaired.map { ($0.id, $0.name) }, uniquingKeysWith: { first, _ in first })

        var uniqueValidIds: [String] = []
        var seen = Set<String>()
        var needsAll = false
        for group in groups {
            if group.isEmpty {
                needsAll = true
                for device in allPaired where seen.insert(device.id).inserted {
                    uniqueValidIds.append(device.id)
                }
            } else {
                for id in group where pairedById[id] != nil && seen.insert(id).inserted {
                    uniqueValidIds.append(id)
                }
            }
        }
        guard !uniqueValidIds.isEmpty else { return Array(repeating: nil, count: groups.count) }

        let leaseArg: Set<String>? = needsAll ? nil : Set(uniqueValidIds)
        let fetchedEntries: [String: DeviceStatusEntry]? = try? await backend.withBackgroundLease(
            macIds: leaseArg, readiness: [.inbox, .agents, .away], timeout: timeout
        ) { snapshot in
            let entries = Self.buildStatusEntries(orderedIds: uniqueValidIds, names: names, snapshot: snapshot)
            return Dictionary(entries.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        }
        guard let entriesById = fetchedEntries else {
            return Array(repeating: nil, count: groups.count)
        }

        return groups.map { group in
            let ids = group.isEmpty ? allPaired.map(\.id) : group.filter { pairedById[$0] != nil }
            let matched = ids.compactMap { entriesById[$0] }
            guard !matched.isEmpty else { return nil }
            let isAll = group.isEmpty || matched.count == allPaired.count
            return ComputerStatusSummary(devices: matched, isAllPairedDevices: isAll)
        }
    }

    private static func buildStatusEntries(
        orderedIds: [String], names: [String: String], snapshot: BackgroundLeaseSnapshot
    ) -> [DeviceStatusEntry] {
        let macsById = Dictionary(snapshot.state.macs.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        return orderedIds.map { id in
            let name = macsById[id]?.name ?? names[id] ?? id
            let mac = macsById[id]
            // A Mac whose link is `.online` has already completed handshake + inbox sync; do not
            // mark it offline merely because a secondary stream lagged.
            let online = mac?.link == .online
            guard online, let mac else {
                return DeviceStatusEntry(
                    id: id,
                    name: name,
                    online: false,
                    mode: .normal,
                    awayNote: nil,
                    autoRepliesCount: 0,
                    pendingQuestionsCount: 0,
                    escalatedWaitingCount: 0,
                    workingAgentsCount: 0
                )
            }
            let mode = Self.computerMode(of: mac)
            let pendingCount = snapshot.state.inbox.filter { $0.macId == id }.count
            let workingCount = snapshot.state.agents.filter { $0.macId == id && $0.isWorking }.count
            return DeviceStatusEntry(
                id: id,
                name: name,
                online: true,
                mode: mode,
                awayNote: mode == .away ? mac.away?.global?.note : nil,
                autoRepliesCount: mac.away?.global?.replies ?? 0,
                pendingQuestionsCount: pendingCount,
                escalatedWaitingCount: mac.away?.escalatedWaiting ?? 0,
                workingAgentsCount: workingCount
            )
        }
    }

    /// Cached pending requests available immediately offline (merged with current in-memory state).
    public func cachedPendingQuestions(macId: String? = nil) async -> [PendingQuestionSnapshot] {
        let devices = await pairedDevices()
        let pairedIds = Set(devices.map(\.id))
        let names = Dictionary(devices.map { ($0.id, $0.name) }, uniquingKeysWith: { first, _ in first })
        let live = await backend.currentState().inbox
        var byId: [String: PendingQuestionSnapshot] = [:]
        for cached in store.cachedRequests() where !cached.removedForNow && pairedIds.contains(cached.macId) {
            if let macId, cached.macId != macId { continue }
            byId[cached.id] = PendingQuestionSnapshot(cached: cached, macName: names[cached.macId] ?? cached.macId)
        }
        for item in live where pairedIds.contains(item.macId) {
            if let macId, item.macId != macId { continue }
            byId[item.id] = PendingQuestionSnapshot(item: item)
        }
        return byId.values.sorted { $0.createdAt > $1.createdAt }
    }

    /// Groups pending requests by `(macId, projectKey)`, ordered newest group first and newest item
    /// first within each group, matching `AppStore.inboxSections`.
    public static func groupPendingQuestions(_ items: [PendingQuestionSnapshot]) -> [PendingRequestSection] {
        var order: [String] = []
        var groups: [String: (section: PendingRequestSection, latest: Date)] = [:]
        for item in items {
            let key = item.macId + "/" + item.projectKey
            if groups[key] == nil {
                order.append(key)
                groups[key] = (
                    PendingRequestSection(
                        id: key, projectName: item.projectName, macId: item.macId, macName: item.macName, items: []
                    ),
                    item.createdAt
                )
            }
            groups[key]?.section.items.append(item)
            if let latest = groups[key]?.latest, item.createdAt > latest {
                groups[key]?.latest = item.createdAt
            }
        }
        return order.compactMap { groups[$0] }
            .map { entry -> (section: PendingRequestSection, latest: Date) in
                var section = entry.section
                section.items.sort { $0.createdAt > $1.createdAt }
                return (section, entry.latest)
            }
            .sorted { $0.latest > $1.latest }
            .map(\.section)
    }

    /// Live pending questions/requests query with optional device and note filter.
    public func pendingQuestions(
        macId: String? = nil, includeNotes: Bool = true, timeout: TimeInterval = 13
    ) async throws -> PendingQuestionsReport {
        let resolved = try await resolveTargetMacIds(macId.map { [$0] })
        let startedAt = clock.now()
        return try await backend.withBackgroundLease(
            macIds: resolved.leaseSet, readiness: .inbox, timeout: timeout
        ) { snapshot in
            var state = snapshot.state
            let targetSet = Set(resolved.ordered)
            let readyTargets = snapshot.readyMacIds.intersection(targetSet)
            // Compute hydration deadline after readiness finishes so slow connects do not starve body hydration.
            if !includeNotes && !readyTargets.isEmpty {
                let remaining = max(0, timeout - clock.now().timeIntervalSince(startedAt))
                state = await waitForAskViews(
                    macIds: readyTargets,
                    deadline: clock.now().addingTimeInterval(min(remaining, 3))
                )
            }

            var items: [PendingQuestionSnapshot] = []
            var unclassified = 0
            for item in state.inbox where readyTargets.contains(item.macId) {
                if !includeNotes {
                    if item.summary.kind == "ask" && item.view == nil {
                        unclassified += 1
                        continue
                    }
                    if item.view?.ask?.isNote == true {
                        continue
                    }
                }
                items.append(PendingQuestionSnapshot(item: item))
            }
            let unreachableIds = Set(resolved.ordered.filter { !readyTargets.contains($0) })
            let unreachableNames = resolved.ordered
                .filter { unreachableIds.contains($0) }
                .map { resolved.names[$0] ?? $0 }
            return PendingQuestionsReport(
                items: items,
                unreachableMacNames: unreachableNames,
                unreachableMacIds: unreachableIds,
                checkedMacCount: readyTargets.count,
                unclassifiedCount: unclassified
            )
        }
    }

    /// Refreshes pending questions live while retaining cached fallback entries ONLY for unreachable Macs,
    /// so already-resolved items on reachable Macs are never resurrected.
    public func pendingQuestionsWithOfflineFallback(timeout: TimeInterval = 8) async -> [PendingQuestionSnapshot] {
        let cached = await cachedPendingQuestions()
        guard let report = try? await pendingQuestions(includeNotes: true, timeout: timeout) else {
            return cached
        }
        guard !report.unreachableMacIds.isEmpty else {
            return report.items
        }
        var combined = report.items
        let existingIds = Set(combined.map(\.id))
        for item in cached where report.unreachableMacIds.contains(item.macId) && !existingIds.contains(item.id) {
            combined.append(item)
        }
        return combined.sorted { $0.createdAt > $1.createdAt }
    }

    /// Current in-memory Agent sessions without opening a new network lease.
    public func cachedAgentSessions() async -> [AgentSessionSnapshot] {
        let state = await backend.currentState()
        return state.agents.map(AgentSessionSnapshot.init(item:))
    }

    /// Resolves specific `AgentSessionSnapshot` identifiers (`macId|agentKey`), leasing ONLY the
    /// encoded Mac(s) instead of waiting on unrelated paired Macs.
    public func agentSessions(identifiers: [String], timeout: TimeInterval = 8) async -> [AgentSessionSnapshot] {
        guard !identifiers.isEmpty else { return [] }
        let wanted = Set(identifiers)
        let current = await cachedAgentSessions()
        let currentById = Dictionary(current.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        if identifiers.allSatisfy({ currentById[$0] != nil }) {
            return identifiers.compactMap { currentById[$0] }
        }

        let pairedIds = Set(await pairedDevices().map(\.id))
        var scopedMacIds = Set<String>()
        var hasUnparseable = false
        for id in identifiers {
            if let (macId, _) = AgentItem.split(id) {
                if pairedIds.contains(macId) { scopedMacIds.insert(macId) }
            } else {
                hasUnparseable = true
            }
        }
        let leaseIds: Set<String>?
        if hasUnparseable {
            leaseIds = nil
        } else if scopedMacIds.isEmpty {
            return []
        } else {
            leaseIds = scopedMacIds
        }

        let live: [AgentSessionSnapshot]? = try? await backend.withBackgroundLease(
            macIds: leaseIds, readiness: .agents, timeout: timeout
        ) { snapshot in
            snapshot.state.agents
                .filter { wanted.contains($0.id) }
                .map(AgentSessionSnapshot.init(item:))
        }
        let byId = Dictionary((live ?? current).map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        return identifiers.compactMap { byId[$0] }
    }

    /// Live Agent sessions query with optional device, kind, and state filters.
    public func activeAgents(
        macId: String? = nil,
        agentKind: String? = nil,
        stateFilter: AgentStateQueryFilter = .active,
        timeout: TimeInterval = 13
    ) async throws -> ActiveAgentsReport {
        let resolved = try await resolveTargetMacIds(macId.map { [$0] })
        let normalizedKind = agentKind?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return try await backend.withBackgroundLease(
            macIds: resolved.leaseSet, readiness: .agents, timeout: timeout
        ) { snapshot in
            let targetSet = Set(resolved.ordered)
            let readyTargets = snapshot.readyMacIds.intersection(targetSet)
            let filtered = snapshot.state.agents.filter { item in
                guard readyTargets.contains(item.macId) else { return false }
                if let normalizedKind, !normalizedKind.isEmpty,
                   item.view.kind.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() != normalizedKind {
                    return false
                }
                return stateFilter.matches(item)
            }
            let unreachable = resolved.ordered
                .filter { !readyTargets.contains($0) }
                .map { resolved.names[$0] ?? $0 }
            return ActiveAgentsReport(
                agents: filtered.map(AgentSessionSnapshot.init(item:)),
                unreachableMacNames: unreachable,
                checkedMacCount: readyTargets.count
            )
        }
    }

    /// Batch read-receipt ONLY for non-blocking `--no-reply` notes and away reports (`ask.isNote == true`).
    /// Interactive questions, confirmations, unhydrated items, and notes with local/active reply drafts
    /// are never touched.
    public func acknowledgeAllNotes(
        targetMacIds: [String]? = nil, timeout: TimeInterval = 13
    ) async throws -> AcknowledgeNotesReport {
        let resolved = try await resolveTargetMacIds(targetMacIds)
        let startedAt = clock.now()
        return try await backend.withBackgroundLease(
            macIds: resolved.leaseSet, readiness: .inbox, timeout: timeout
        ) { snapshot in
            let targetSet = Set(resolved.ordered)
            let readyTargets = snapshot.readyMacIds.intersection(targetSet)
            let unreachableNames = resolved.ordered
                .filter { !readyTargets.contains($0) }
                .map { resolved.names[$0] ?? $0 }
            guard !readyTargets.isEmpty else {
                return AcknowledgeNotesReport(unreachableMacNames: unreachableNames, checkedMacCount: 0)
            }

            // Compute hydration window after readiness completes so slow connects do not starve hydration.
            let remaining = max(0, timeout - clock.now().timeIntervalSince(startedAt))
            let hydrated = await waitForAskViews(
                macIds: readyTargets,
                deadline: clock.now().addingTimeInterval(min(remaining * 0.5, 3))
            )
            let macsById = Dictionary(hydrated.macs.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })

            var skippedDrafts = 0
            var unclassified = 0
            var eligibleByMac: [String: [InboxItem]] = [:]
            for item in hydrated.inbox where readyTargets.contains(item.macId) {
                if item.summary.kind == "ask" && item.view == nil {
                    unclassified += 1
                    continue
                }
                guard item.view?.ask?.isNote == true else { continue }
                guard item.state == .pending else { continue }
                let hasDraft: Bool
                if store.hasDraft(key: item.id) {
                    hasDraft = true
                } else {
                    hasDraft = await hasActiveDraft?(item.id) ?? false
                }
                if hasDraft {
                    skippedDrafts += 1
                    continue
                }
                eligibleByMac[item.macId, default: []].append(item)
            }

            var submittedIds: [String] = []
            var immediateFailures = 0

            for macId in resolved.ordered {
                guard let notes = eligibleByMac[macId], !notes.isEmpty else { continue }
                let supportsBatch = macsById[macId]?.caps.batchNoteAck == true
                if supportsBatch {
                    var offset = 0
                    while offset < notes.count {
                        let end = min(offset + Wire.maxNoteAckBatch, notes.count)
                        let chunk = Array(notes[offset..<end])
                        offset = end
                        do {
                            _ = try await backend.submitNoteAckBatch(
                                macId: macId, requestIds: chunk.map(\.requestId)
                            )
                            submittedIds.append(contentsOf: chunk.map(\.id))
                        } catch {
                            immediateFailures += chunk.count
                        }
                    }
                } else {
                    for note in notes {
                        do {
                            _ = try await backend.submitAnswer(
                                macId: macId, requestId: note.requestId, action: "send",
                                answers: [AnswerItem(q: 0, sel: [0])]
                            )
                            submittedIds.append(note.id)
                        } catch {
                            immediateFailures += 1
                        }
                    }
                }
            }

            // Wait for submitted note receipts to settle before releasing the lease, guaranteeing a
            // minimum post-submit settle window even if lease readiness consumed `timeout`.
            let settleDeadline = max(clock.now().addingTimeInterval(2), startedAt.addingTimeInterval(timeout))
            var settledIds: [String] = []
            var failed = immediateFailures
            var unconfirmed = 0
            if !submittedIds.isEmpty {
                var pending = Set(submittedIds)
                while !pending.isEmpty && clock.now() < settleDeadline && !Task.isCancelled {
                    var stillSending = Set<String>()
                    for id in pending {
                        let state = await backend.requestState(id: id)
                        switch state {
                        case nil:
                            settledIds.append(id)
                        case .failed:
                            failed += 1
                        case .sending, .pending:
                            stillSending.insert(id)
                        }
                    }
                    pending = stillSending
                    if !pending.isEmpty {
                        try? await clock.sleep(seconds: 0.05)
                    }
                }
                unconfirmed = pending.count
            }

            // Distinguish accepted note receipts from items that were lost/expired/answered elsewhere
            // using the authoritative HistoryEntry recorded by PhoneEngine on settlement.
            var acknowledged = 0
            var alreadyResolved = 0
            if !settledIds.isEmpty {
                let historyById = Dictionary(store.history().map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
                for id in settledIds {
                    if let entry = historyById[id], entry.outcome == .answered && entry.by == nil {
                        acknowledged += 1
                    } else {
                        alreadyResolved += 1
                    }
                }
            }

            return AcknowledgeNotesReport(
                acknowledgedCount: acknowledged,
                alreadyResolvedCount: alreadyResolved,
                unconfirmedCount: unconfirmed,
                skippedDraftCount: skippedDrafts,
                unclassifiedCount: unclassified,
                failedCount: failed,
                unreachableMacNames: unreachableNames,
                checkedMacCount: readyTargets.count
            )
        }
    }

    private func waitForAskViews(macIds: Set<String>, deadline: Date) async -> EngineState {
        var current = await backend.currentState()
        while clock.now() < deadline && !Task.isCancelled {
            let needsHydration = current.inbox.contains {
                macIds.contains($0.macId) && $0.summary.kind == "ask" && $0.view == nil
            }
            if !needsHydration { break }
            try? await clock.sleep(seconds: 0.05)
            current = await backend.currentState()
        }
        return current
    }
}
