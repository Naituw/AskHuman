import Foundation
import AHProtocol
import AHStore

// Read-only status/list queries and safe non-blocking note acknowledgement batching.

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
    public var mode: ComputerMode
    public var awayNote: String?
    public var autoRepliesCount: Int
    public var pendingQuestionsCount: Int
    public var escalatedWaitingCount: Int
    public var workingAgentsCount: Int

    public var isOnline: Bool { onlineCount > 0 }

    public init(devices: [DeviceStatusEntry]) {
        self.devices = devices
        self.totalCount = devices.count
        let onlineDevices = devices.filter(\.online)
        self.onlineCount = onlineDevices.count
        if onlineDevices.contains(where: { $0.mode == .paused }) {
            self.mode = .paused
        } else if onlineDevices.contains(where: { $0.mode == .away }) {
            self.mode = .away
        } else {
            self.mode = .normal
        }
        self.awayNote = onlineDevices.first(where: { $0.mode == .away && $0.awayNote != nil })?.awayNote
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
    public var projectName: String
    public var kind: String
    public var isNote: Bool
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
        self.projectName = item.summary.project.name
        self.kind = item.summary.kind
        self.isNote = item.view?.ask?.isNote == true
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
        self.projectName = cached.summary.project.name
        self.kind = cached.summary.kind
        self.isNote = cached.view?.ask?.isNote == true
        self.isEscalated = cached.view?.escalated ?? cached.summary.escalated
        self.createdAt = Date(timeIntervalSince1970: TimeInterval(cached.summary.createdAt) / 1000)
    }
}

public struct PendingQuestionsReport: Sendable, Equatable {
    public var items: [PendingQuestionSnapshot]
    public var unreachableMacNames: [String]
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
    public var state: String

    public init(item: AgentItem) {
        self.id = item.id
        self.macId = item.macId
        self.macName = item.macName
        self.agentKey = item.agentKey
        self.sessionId = item.view.sessionId
        let cleanedTitle = SessionTitle.clean(item.view.title)
        self.title = cleanedTitle ?? item.view.project.name
        self.agentKind = item.view.kind
        self.agentName = item.view.kindLabel
        self.projectName = item.view.project.name
        self.state = item.effectiveBucket
    }
}

public struct ActiveAgentsReport: Sendable, Equatable {
    public var agents: [AgentSessionSnapshot]
    public var unreachableMacNames: [String]
}

public struct AcknowledgeNotesReport: Sendable, Equatable {
    public var acknowledgedCount: Int
    public var skippedDraftCount: Int
    public var failedCount: Int
    public var unreachableMacNames: [String]

    public init(
        acknowledgedCount: Int = 0, skippedDraftCount: Int = 0, failedCount: Int = 0,
        unreachableMacNames: [String] = []
    ) {
        self.acknowledgedCount = acknowledgedCount
        self.skippedDraftCount = skippedDraftCount
        self.failedCount = failedCount
        self.unreachableMacNames = unreachableMacNames
    }
}

extension IntentService {
    /// Read-only status snapshot across all or selected paired devices.
    public func computerStatus(
        targetMacIds: [String]? = nil, timeout: TimeInterval = 13
    ) async throws -> ComputerStatusSummary {
        let resolved = try await resolveTargetMacIds(targetMacIds)
        return try await backend.withBackgroundLease(
            macIds: resolved.leaseSet, readiness: [.inbox, .agents, .away], timeout: timeout
        ) { snapshot in
            let macsById = Dictionary(snapshot.state.macs.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
            let entries: [DeviceStatusEntry] = resolved.ordered.map { id in
                let name = macsById[id]?.name ?? resolved.names[id] ?? id
                let mac = macsById[id]
                let online = snapshot.readyMacIds.contains(id) && mac?.link == .online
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
            return ComputerStatusSummary(devices: entries)
        }
    }

    /// Cached pending requests available immediately offline (merged with current in-memory state).
    public func cachedPendingQuestions(macId: String? = nil) async -> [PendingQuestionSnapshot] {
        let devices = await pairedDevices()
        let names = Dictionary(devices.map { ($0.id, $0.name) }, uniquingKeysWith: { first, _ in first })
        let live = await backend.currentState().inbox
        var byId: [String: PendingQuestionSnapshot] = [:]
        for cached in store.cachedRequests() where !cached.removedForNow {
            if let macId, cached.macId != macId { continue }
            byId[cached.id] = PendingQuestionSnapshot(cached: cached, macName: names[cached.macId] ?? cached.macId)
        }
        for item in live {
            if let macId, item.macId != macId { continue }
            byId[item.id] = PendingQuestionSnapshot(item: item)
        }
        return byId.values.sorted { $0.createdAt > $1.createdAt }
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
            // When filtering out notes, wait briefly for unhydrated ask bodies so `isNote` is accurate.
            if !includeNotes {
                state = await waitForAskViews(
                    macIds: snapshot.readyMacIds.intersection(targetSet),
                    deadline: startedAt.addingTimeInterval(min(timeout, 4))
                )
            }
            let items = state.inbox
                .filter { targetSet.contains($0.macId) }
                .filter { includeNotes || $0.view?.ask?.isNote != true }
                .map(PendingQuestionSnapshot.init(item:))
            let unreachable = resolved.ordered
                .filter { !snapshot.readyMacIds.contains($0) }
                .map { resolved.names[$0] ?? $0 }
            return PendingQuestionsReport(items: items, unreachableMacNames: unreachable)
        }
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
            let filtered = snapshot.state.agents.filter { item in
                guard targetSet.contains(item.macId) else { return false }
                if let normalizedKind, !normalizedKind.isEmpty,
                   item.view.kind.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() != normalizedKind {
                    return false
                }
                return stateFilter.matches(item)
            }
            let unreachable = resolved.ordered
                .filter { !snapshot.readyMacIds.contains($0) }
                .map { resolved.names[$0] ?? $0 }
            return ActiveAgentsReport(
                agents: filtered.map(AgentSessionSnapshot.init(item:)),
                unreachableMacNames: unreachable
            )
        }
    }

    /// Batch read-receipt ONLY for non-blocking `--no-reply` notes and away reports (`ask.isNote == true`).
    /// Interactive questions, confirmations, unhydrated items, and notes with local reply drafts are never touched.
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
                .filter { !snapshot.readyMacIds.contains($0) }
                .map { resolved.names[$0] ?? $0 }
            guard !readyTargets.isEmpty else {
                return AcknowledgeNotesReport(unreachableMacNames: unreachableNames)
            }

            // Wait briefly for pending ask bodies to finish hydrating so notes are reliably identified.
            let hydrated = await waitForAskViews(
                macIds: readyTargets,
                deadline: startedAt.addingTimeInterval(min(timeout * 0.4, 4))
            )
            let macsById = Dictionary(hydrated.macs.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })

            var skippedDrafts = 0
            var eligibleByMac: [String: [InboxItem]] = [:]
            for item in hydrated.inbox where readyTargets.contains(item.macId) {
                guard item.view?.ask?.isNote == true else { continue }
                guard item.state == .pending else { continue }
                if store.hasDraft(key: item.id) {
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

            // Wait for submitted note receipts to be acknowledged by the Mac before releasing the lease,
            // guaranteeing a minimum post-submit settle window even if lease readiness consumed `timeout`.
            let settleDeadline = max(clock.now().addingTimeInterval(2), startedAt.addingTimeInterval(timeout))
            var acknowledged = 0
            var failed = immediateFailures
            if !submittedIds.isEmpty {
                var pending = Set(submittedIds)
                while !pending.isEmpty && clock.now() < settleDeadline && !Task.isCancelled {
                    var stillSending = Set<String>()
                    for id in pending {
                        let state = await backend.requestState(id: id)
                        switch state {
                        case nil:
                            acknowledged += 1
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
                failed += pending.count
            }

            return AcknowledgeNotesReport(
                acknowledgedCount: acknowledged,
                skippedDraftCount: skippedDrafts,
                failedCount: failed,
                unreachableMacNames: unreachableNames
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
