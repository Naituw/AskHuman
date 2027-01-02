import Foundation
import AHProtocol
import AHStore

/// Which Agents the Agents tab lists.
public enum AgentFilter: Hashable, Sendable {
    case all
    case mac(String)
}

public struct AgentTreeRow: Identifiable, Equatable, Sendable {
    public let item: AgentItem
    public var id: String { item.id }
    public let depth: Int
    public let ancestorGuides: [Bool]
    public let isLastSibling: Bool
    public let isAdopted: Bool
    public let hasVisibleChildren: Bool
    public let childDirectory: String?
}

public struct AgentFoldRow: Identifiable, Equatable, Sendable {
    public var id: String { "fold::\(parentId)" }
    public let parentId: String
    public let sectionId: String
    public let depth: Int
    public let ancestorGuides: [Bool]
    public let isLastSibling: Bool
    public let idleCount: Int
    public let endedCount: Int
    public let isExpanded: Bool
    public let previewAgents: [String]
    public var totalCount: Int { idleCount + endedCount }
}

public enum AgentSectionEntry: Identifiable, Equatable, Sendable {
    case session(AgentTreeRow)
    case disclosure(AgentFoldRow)

    public var id: String {
        switch self {
        case .session(let row): row.id
        case .disclosure(let row): row.id
        }
    }
}

/// Each tree belongs to the section of its most urgent session.
public struct AgentSection: Identifiable, Equatable, Sendable {
    public let id: String
    public var entries: [AgentSectionEntry]
    public let count: Int
    public var rows: [AgentTreeRow] {
        entries.compactMap {
            guard case .session(let row) = $0 else { return nil }
            return row
        }
    }
    public var items: [AgentItem] { rows.map(\.item) }

    static func grouped(_ items: [AgentItem], expandedFolds: Set<String> = []) -> [AgentSection] {
        let bySession = Dictionary(items.map { (AgentItem.key($0.macId, $0.view.sessionId), $0) },
                                   uniquingKeysWith: { first, _ in first })
        func parent(of item: AgentItem) -> AgentItem? {
            let view = item.view
            let endedSpawn = item.isEnded && view.spawnedByCollab && view.parentSessionId != nil
            let id = endedSpawn ? view.parentSessionId : view.supervisorSessionId ?? (view.silent ? view.parentSessionId : nil)
            return id.flatMap { bySession[AgentItem.key(item.macId, $0)] }
        }

        // The first member encountered in status/activity order sets the whole tree's position.
        var children: [String: [AgentItem]] = [:]
        var roots: [String: [AgentItem]] = [:]
        var seen = Set<String>()
        for item in items.sorted(by: PhoneEngine.agentOrder) {
            var root = item
            var depth = 0
            while let next = parent(of: root) {
                guard next.id != item.id, depth < 16 else {
                    root = item
                    break
                }
                root = next
                depth += 1
            }
            if root.id != item.id, let direct = parent(of: item) {
                children[direct.id, default: []].append(item)
            }
            if seen.insert(root.id).inserted {
                roots[item.effectiveBucket, default: []].append(root)
            }
        }

        return ["waiting", "working", "idle", "ended"].compactMap { id in
            guard let group = roots[id] else { return nil }
            var count = 0
            // Only a wholly inactive subtree can be folded. Count its sessions even when hidden.
            var inactive: [String: (idle: Int, ended: Int)] = [:]
            func index(_ item: AgentItem) {
                let bucket = item.effectiveBucket
                if bucket == id { count += 1 }
                var hasActive = bucket == "waiting" || bucket == "working"
                var idle = bucket == "idle" ? 1 : 0
                var ended = bucket == "ended" ? 1 : 0
                for child in children[item.id] ?? [] {
                    index(child)
                    if let totals = inactive[child.id] {
                        idle += totals.idle
                        ended += totals.ended
                    } else {
                        hasActive = true
                    }
                }
                if !hasActive { inactive[item.id] = (idle, ended) }
            }

            var entries: [AgentSectionEntry] = []
            func append(_ item: AgentItem, parent: AgentItem?, guides: [Bool], last: Bool, revealAll: Bool = false) {
                let cwd = item.view.cwd ?? item.view.project.key
                let parentCwd = parent.map { $0.view.cwd ?? $0.view.project.key } ?? ""
                let nested = children[item.id] ?? []
                var visible: [AgentItem] = []
                var folded: [AgentItem] = []
                var idle = 0
                var ended = 0
                for child in nested {
                    if !revealAll, let totals = inactive[child.id] {
                        folded.append(child)
                        idle += totals.idle
                        ended += totals.ended
                    } else {
                        visible.append(child)
                    }
                }
                entries.append(.session(AgentTreeRow(
                    item: item, depth: parent == nil ? 0 : guides.count + 1, ancestorGuides: guides, isLastSibling: last,
                    isAdopted: parent != nil && parent?.view.sessionId != item.view.parentSessionId,
                    hasVisibleChildren: !visible.isEmpty || !folded.isEmpty,
                    childDirectory: !cwd.isEmpty && !parentCwd.isEmpty && cwd != parentCwd ? cwd : nil
                )))
                guard !visible.isEmpty || !folded.isEmpty else { return }
                let next = parent == nil ? [] : guides + [!last]
                for (i, child) in visible.enumerated() {
                    append(child, parent: item, guides: next, last: i == visible.count - 1 && folded.isEmpty, revealAll: revealAll)
                }
                guard !folded.isEmpty else { return }
                let expanded = expandedFolds.contains(item.id)
                entries.append(.disclosure(AgentFoldRow(
                    parentId: item.id, sectionId: id, depth: next.count + 1, ancestorGuides: next,
                    isLastSibling: !expanded, idleCount: idle, endedCount: ended, isExpanded: expanded,
                    previewAgents: Self.foldPreviewAgents(for: folded, children: children)
                )))
                if expanded {
                    for (i, child) in folded.enumerated() {
                        append(child, parent: item, guides: next, last: i == folded.count - 1, revealAll: true)
                    }
                }
            }
            for root in group {
                index(root)
                append(root, parent: nil, guides: [], last: true)
            }
            return AgentSection(id: id, entries: entries, count: count)
        }
    }

    /// Selects up to `limit` agent kinds from the folded subtrees in display order, prioritizing
    /// distinct kinds first and filling any remaining slots from the rest.
    private static func foldPreviewAgents(
        for folded: [AgentItem], children: [String: [AgentItem]], limit: Int = 3
    ) -> [String] {
        var all: [String] = []
        func collect(_ item: AgentItem) {
            all.append(item.view.kind)
            for child in children[item.id] ?? [] {
                collect(child)
            }
        }
        for item in folded {
            collect(item)
        }

        var distinct: [String] = []
        var remainder: [String] = []
        var seen = Set<String>()
        for kind in all {
            let normalized = kind.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            if seen.insert(normalized).inserted {
                distinct.append(kind)
                if distinct.count == limit { return distinct }
            } else {
                remainder.append(kind)
            }
        }
        let needed = min(limit, all.count) - distinct.count
        if needed > 0 {
            distinct.append(contentsOf: remainder.prefix(needed))
        }
        return distinct
    }
}

/// Deferred New Task prefill request when a foreground AppIntent opens before Macs finish connecting.
public struct PendingNewTaskPrefill: Equatable, Sendable {
    public var macId: String?
    public var prompt: String?

    public init(macId: String? = nil, prompt: String? = nil) {
        self.macId = macId
        self.prompt = prompt
    }
}

/// Immediate outcome of `AppStore.openNewTask(macId:prompt:)` for foreground AppIntents.
public enum NewTaskOpenOutcome: Equatable, Sendable {
    case opened
    case deferred
    case preservedExistingDraft
    case noPairedDevices
    case deviceNotFound(String)
    case deviceOffline(String)
    case deviceUnsupported(String)
    case noEligibleDevices
}

extension AppStore {
    // MARK: list

    public func agentItems(filter: AgentFilter? = nil) -> [AgentItem] {
        let active = filter ?? agentFilter
        return agentsSlice.filter { item in
            switch active {
            case .all: return true
            case .mac(let id): return item.macId == id
            }
        }
    }

    public func agentSections(filter: AgentFilter? = nil) -> [AgentSection] {
        AgentSection.grouped(agentItems(filter: filter), expandedFolds: expandedAgentFolds)
    }

    public func toggleAgentFold(_ parentId: String) {
        expandedAgentFolds.formSymmetricDifference([parentId])
    }

    public func agent(id: String) -> AgentItem? {
        agentsSlice.first { $0.id == id }
    }

    /// The Agent of a page: the live one, or the last known version of one that is gone.
    public func displayAgent(id: String) -> AgentItem? {
        agent(id: id) ?? retainedAgents[id]?.item
    }

    public func watchState(id: String) -> WatchState? {
        watchesSlice[id]
    }

    /// Whether the row of an Agent shows what it does right now: its tool, its step count and when it last did something.
    /// A Mac that was asked for a lean list (`Caps.leanAgents`) leaves those out of the list for a working Agent nobody
    /// watches, so the phone holds old values for it, and an old value misleads more than none does. The Agent the user
    /// has open is the one that is watched, and the Mac keeps its row current (docs/specs/ios-traffic-reduction.md §3.2).
    public func showsLiveActivity(of item: AgentItem) -> Bool {
        guard item.view.state == "working",
              macsSlice.first(where: { $0.id == item.macId })?.caps.leanAgents == true
        else { return true }
        return agentPath.contains(item.id)
    }

    public var waitingAgentCount: Int { agentsSlice.filter { $0.view.state == "waiting" }.count }

    /// Macs a task can be started on (online and told the phone may).
    public var taskMacs: [MacState] {
        macsSlice.filter { $0.link == .online && $0.caps.newTask }
    }

    // MARK: opening

    public func openAgent(macId: String, agentKey: String) {
        tab = .agents
        let id = AgentItem.key(macId, agentKey)
        guard agentPath.last != id else { return }
        agentPath = [id]
    }

    /// Opens what a tapped notification is about: the Agent of a follow notification (`follow.*`,
    /// whose `rid` is the Agent key), else the request. `hint` is what the notification said; the
    /// request page shows it until the request itself has reached the phone.
    public func openNotification(macId: String, rid: String, kind: String?, hint: NotificationHint? = nil) {
        if kind?.hasPrefix("follow.") == true {
            openAgent(macId: macId, agentKey: rid)
        } else {
            if let hint { hints[CachedRequest.key(macId, rid)] = hint }
            let backend = backend
            Task { await backend.prioritizeRequest(macId: macId, requestId: rid) }
            open(macId: macId, requestId: rid)
        }
    }

    /// A notification that arrives while the app is open is redundant when the app already shows
    /// what it is about (the in-app banner covers new requests and follow events).
    public func coversNotification(macId: String, rid: String, kind: String?) -> Bool {
        guard state.foreground else { return false }
        if kind?.hasPrefix("follow.") == true {
            return state.agent(macId: macId, agentKey: rid) != nil
        }
        return item(id: macId + "/" + rid) != nil
    }

    /// A notification arrived while the app is open for a request the phone does not hold. A Mac pushes
    /// a request only when the phone did not acknowledge it in time, so the phone's link or session to
    /// that Mac is broken: have the engine look into it now (`RemoteBackend.checkLink`) rather than
    /// leave the inbox empty until the user pulls it down. Not for the news that a request was handled
    /// (`resolved`), nor for an Agent's (`follow.*`): neither says anything about the inbox.
    public func noteUnknownRequest(macId: String, rid: String, kind: String?) {
        guard state.foreground, let kind, kind != "resolved", !kind.hasPrefix("follow.") else { return }
        // A request that was here a moment ago (it ended, or was answered on this phone) is not missing.
        guard displayItem(id: CachedRequest.key(macId, rid)) == nil else { return }
        let backend = backend
        Task { await backend.checkLink(macId: macId) }
    }

    /// Opens or closes the live frames of the Agent a page shows.
    func setWatch(_ id: String, open: Bool) {
        guard let (macId, agentKey) = AgentItem.split(id) else { return }
        let backend = backend
        Task { await backend.watch(macId: macId, agentKey: agentKey, open: open) }
    }

    func presentFollowEvent(macId: String, event: FollowEvent) {
        guard state.foreground else { return }
        let id = AgentItem.key(macId, event.agentKey)
        // The page of that Agent shows it already.
        if tab == .agents, agentPath.last == id { return }
        arrivalTick += 1
        show(Banner(
            kind: .agent(macId: macId, agentKey: event.agentKey, event: event.kind),
            title: event.title.isEmpty ? event.project : event.title,
            subtitle: event.preview.isEmpty ? event.project : event.preview
        ))
    }

    // MARK: actions

    /// Follows or unfollows an Agent: the Mac tells the phone about its first result (`done` or `failed`).
    /// The app has no button for it (the Macs follow the tasks the phone starts); UI test runs ask for
    /// a follow at launch. Returns `false` when the Mac refused or could not be reached.
    @discardableResult
    public func setFollow(_ item: AgentItem, on: Bool) async -> Bool {
        do {
            try await backend.setFollow(macId: item.macId, agentKey: item.agentKey, on: on)
            return true
        } catch BackendError.rejected(let reason) where reason == "limit" {
            // The Mac's follow list is full: no one is waiting for an answer, the caller gets `false`.
        } catch {
            show(Banner(kind: .warning, title: item.macName, subtitle: error.localizedDescription))
        }
        return false
    }

    public func interject(
        _ item: AgentItem, text: String, files: [UploadSource], clientMsgId: String?, progress: @escaping @Sendable (Double) -> Void
    ) async throws -> InterjectOutcome {
        try await backend.sendInterject(
            macId: item.macId, agentKey: item.agentKey, text: text, files: files, clientMsgId: clientMsgId, progress: progress
        )
    }

    private static let pendingRecallsKey = "ah.agent.pendingRecalls"

    private func storedPendingRecallId(for agentKey: String) -> String? {
        (defaults.dictionary(forKey: Self.pendingRecallsKey) as? [String: String])?[agentKey]
    }

    private func setPendingRecallId(_ id: String?, for item: AgentItem, on composer: InterjectComposer) {
        composer.pendingRecallId = id
        var map = (defaults.dictionary(forKey: Self.pendingRecallsKey) as? [String: String]) ?? [:]
        if let id {
            map[item.id] = id
        } else {
            map.removeValue(forKey: item.id)
        }
        if map.isEmpty {
            defaults.removeObject(forKey: Self.pendingRecallsKey)
        } else {
            defaults.set(map, forKey: Self.pendingRecallsKey)
        }
    }

    /// The message form of an Agent's page (kept while the page may still be open).
    public func interjectComposer(for item: AgentItem) -> InterjectComposer {
        if let existing = interjectComposers[item.id] { return existing }
        let composer = InterjectComposer(key: item.id)
        composer.pendingRecallId = storedPendingRecallId(for: item.id)
        interjectComposers[item.id] = composer
        return composer
    }

    /// Uploads the attachments and sends the message; the form is emptied once the Mac took it.
    @discardableResult
    public func send(_ composer: InterjectComposer, to item: AgentItem) async throws -> InterjectOutcome {
        if composer.needsDeliveryReview { throw BackendError.rejected("controlUnknown") }
        if composer.isSending || composer.isRecalling { throw BackendError.rejected("controlStarting") }
        composer.isSending = true
        composer.uploadProgress = nil
        defer {
            composer.isSending = false
            composer.uploadProgress = nil
        }
        // A send whose outcome is unknown is repeated under the same id: the Mac answers it from its journal.
        let id = composer.pendingMessageId ?? Bytes.newMsgId()
        composer.pendingMessageId = id
        do {
            let outcome = try await backend.sendInterject(
                macId: item.macId, agentKey: item.agentKey, text: composer.trimmedText, files: try composer.sources(), clientMsgId: id,
                progress: { fraction in Task { @MainActor in composer.uploadProgress = fraction } }
            )
            composer.reset()
            noteNotificationLimit(outcome, item: item)
            return outcome
        } catch {
            // Unknown delivery must keep its identity: a new one could submit the message twice.
            if case BackendError.rejected(let reason) = error {
                if ["desktopUnknown", "controlUnknown", "interrupted", "conflict", "terminalLeftover"].contains(reason) {
                    composer.needsDeliveryReview = true
                } else {
                    composer.pendingMessageId = nil
                    composer.rotateUploadIds()
                }
            }
            throw error
        }
    }

    /// A send whose outcome is unknown is checked against the original chat before the next one.
    public func needsAgentDeliveryReview(_ item: AgentItem) -> Bool {
        interjectComposer(for: item).needsDeliveryReview
    }

    public func confirmAgentDeliveryReviewed(_ item: AgentItem) {
        interjectComposer(for: item).confirmDeliveryReviewed()
    }

    private func noteNotificationLimit(_ outcome: InterjectOutcome, item: AgentItem) {
        if outcome.notificationRegistered == false {
            show(Banner(kind: .warning, title: item.macName, subtitle: String(localized: "Message sent. The notification limit has been reached.")))
        }
    }

    /// Withdraws the messages still waiting for an Agent.
    public func clearInterject(_ item: AgentItem) async throws {
        let composer = interjectComposer(for: item)
        guard !composer.isDraftLocked else {
            throw BackendError.rejected("controlStarting")
        }
        _ = try await backend.clearInterject(macId: item.macId, agentKey: item.agentKey)
    }

    /// Takes editable text back without withdrawing other queued entries on Macs that support atomic recall.
    public func recallInterject(_ item: AgentItem) async throws -> String {
        let composer = interjectComposer(for: item)
        guard !composer.isDraftLocked else {
            throw BackendError.rejected("controlStarting")
        }
        composer.isRecalling = true
        defer { composer.isRecalling = false }

        let hadPendingRecall = composer.pendingRecallId != nil
        let recallId = composer.pendingRecallId ?? Bytes.newMsgId()
        setPendingRecallId(recallId, for: item, on: composer)
        do {
            let info = try await backend.queryInterject(
                macId: item.macId, agentKey: item.agentKey, editable: true, take: true, clientMsgId: recallId
            )
            guard info.recalled != nil else { throw BackendError.rejected("unsupported") }
            setPendingRecallId(nil, for: item, on: composer)
            return info.text ?? ""
        } catch BackendError.rejected(let reason) {
            setPendingRecallId(nil, for: item, on: composer)
            throw BackendError.rejected(reason)
        } catch let error as BackendError where !hadPendingRecall && (error == .macOffline || error == .unavailable("busy")) {
            setPendingRecallId(nil, for: item, on: composer)
            throw error
        }
    }

    public func dismissPendingRecall(_ item: AgentItem) {
        let composer = interjectComposer(for: item)
        setPendingRecallId(nil, for: item, on: composer)
    }

    // MARK: new tasks

    private static let taskMacKey = "ah.task.mac"

    /// Opens on an explicit Mac, else the last manually picked Mac that can start tasks, else the first available.
    /// Optional `prompt` prefills the text editor without skipping workspace/permission review or Face ID confirmation.
    public func presentNewTask(macId: String? = nil, prompt: String? = nil) {
        pendingNewTaskPrefill = nil
        let available = taskMacs
        let remembered = defaults.string(forKey: Self.taskMacKey)
        guard let target = macId ?? available.first(where: { $0.id == remembered })?.id ?? available.first?.id else { return }
        // Clear any task-progress view so NewTaskSheet displays the new prefilled form.
        viewingTask = nil
        let composer = TaskComposer(macId: target)
        if let cleaned = Self.cleanTaskPrompt(prompt) {
            composer.text = cleaned
        }
        taskComposer = composer
        let backend = backend
        Task { await backend.loadTaskOptions(macId: target) }
    }

    /// Foreground intent entry point: switches to `.agents` and opens `NewTaskSheet` with optional
    /// device/prompt prefill. Preserves any already-open non-empty composer draft, never truncates
    /// oversized prompts (so the user can edit them in-app), and reports unavailable targets instead
    /// of silently dropping prompts.
    @discardableResult
    public func openNewTask(macId: String? = nil, prompt: String? = nil) -> NewTaskOpenOutcome {
        tab = .agents
        let cleaned = Self.cleanTaskPrompt(prompt)
        if let existing = taskComposer, existing.hasContent {
            show(Banner(
                kind: .warning,
                title: String(localized: "New task"),
                subtitle: String(localized: "Finish or discard your open task before starting another one.")
            ))
            return .preservedExistingDraft
        }
        guard hasState, state.foreground else {
            pendingNewTaskPrefill = PendingNewTaskPrefill(macId: macId, prompt: cleaned)
            return .deferred
        }
        if let macId {
            guard let mac = state.macs.first(where: { $0.id == macId }) else {
                pendingNewTaskPrefill = nil
                show(Banner(kind: .warning, title: String(localized: "Device is no longer paired.")))
                return .deviceNotFound(macId)
            }
            if mac.link == .connecting {
                pendingNewTaskPrefill = PendingNewTaskPrefill(macId: macId, prompt: cleaned)
                return .deferred
            }
            if mac.link != .online {
                pendingNewTaskPrefill = nil
                show(Banner(kind: .warning, title: String(localized: "\(mac.name) is not reachable right now.")))
                return .deviceOffline(mac.name)
            }
            if !mac.caps.newTask {
                pendingNewTaskPrefill = nil
                show(Banner(kind: .warning, title: String(localized: "Update AskHuman on \(mac.name) to use this action.")))
                return .deviceUnsupported(mac.name)
            }
            presentNewTask(macId: macId, prompt: cleaned)
            return .opened
        }
        if !taskMacs.isEmpty {
            presentNewTask(macId: nil, prompt: cleaned)
            return .opened
        }
        if state.macs.isEmpty {
            pendingNewTaskPrefill = nil
            show(Banner(kind: .warning, title: String(localized: "No paired devices yet.")))
            return .noPairedDevices
        }
        if state.macs.contains(where: { $0.link == .connecting }) {
            pendingNewTaskPrefill = PendingNewTaskPrefill(macId: nil, prompt: cleaned)
            return .deferred
        }
        pendingNewTaskPrefill = nil
        show(Banner(kind: .warning, title: String(localized: "No device is ready to start a new task right now.")))
        return .noEligibleDevices
    }

    /// Opens the first visible top Inbox item (matching Inbox projection), or switches to the Inbox
    /// tab when empty. If cold launch has not delivered initial state or foreground sync is still
    /// running, holds the request until the first inbox snapshot arrives or sync settles.
    public func openTopPendingRequest() {
        tab = .inbox
        if let top = topVisibleInboxItem {
            pendingOpenTopRequest = false
            open(macId: top.macId, requestId: top.requestId)
            return
        }
        if !hasState || !state.foreground || state.macs.contains(where: { $0.link == .connecting }) {
            pendingOpenTopRequest = true
        } else {
            pendingOpenTopRequest = false
        }
    }

    func consumePendingOpenTopRequestIfReady() {
        guard pendingOpenTopRequest else { return }
        guard tab == .inbox, inboxPath.isEmpty else {
            pendingOpenTopRequest = false
            return
        }
        if let top = topVisibleInboxItem {
            pendingOpenTopRequest = false
            open(macId: top.macId, requestId: top.requestId)
            return
        }
        guard hasState, state.foreground else { return }
        if !state.macs.contains(where: { $0.link == .connecting }) {
            pendingOpenTopRequest = false
        }
    }

    func consumePendingNewTaskPrefillIfReady() {
        guard let prefill = pendingNewTaskPrefill else { return }
        if taskComposer?.hasContent == true {
            pendingNewTaskPrefill = nil
            show(Banner(
                kind: .warning,
                title: String(localized: "New task"),
                subtitle: String(localized: "Finish or discard your open task before starting another one.")
            ))
            return
        }
        // Wait until foreground transport begins before judging Direct or Broker Macs offline.
        guard hasState, state.foreground else { return }
        if let macId = prefill.macId {
            guard let mac = state.macs.first(where: { $0.id == macId }) else {
                pendingNewTaskPrefill = nil
                show(Banner(kind: .warning, title: String(localized: "Device is no longer paired.")))
                return
            }
            if mac.link == .online && mac.caps.newTask {
                presentNewTask(macId: macId, prompt: prefill.prompt)
            } else if mac.link != .connecting {
                pendingNewTaskPrefill = nil
                if mac.link != .online {
                    show(Banner(kind: .warning, title: String(localized: "\(mac.name) is not reachable right now.")))
                } else {
                    show(Banner(kind: .warning, title: String(localized: "Update AskHuman on \(mac.name) to use this action.")))
                }
            }
            return
        }
        if !taskMacs.isEmpty {
            presentNewTask(macId: nil, prompt: prefill.prompt)
        } else if !state.macs.contains(where: { $0.link == .connecting }) {
            pendingNewTaskPrefill = nil
            let title = state.macs.isEmpty
                ? String(localized: "No paired devices yet.")
                : String(localized: "No device is ready to start a new task right now.")
            show(Banner(kind: .warning, title: title))
        }
    }

    private static func cleanTaskPrompt(_ raw: String?) -> String? {
        guard let raw else { return nil }
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    /// Closes the new task sheet. A task that was sent keeps going.
    public func dismissNewTask() {
        pendingNewTaskPrefill = nil
        taskComposer?.discard()
        taskComposer = nil
        viewingTask = nil
    }

    /// Shows how a task that was sent is doing.
    public func presentTaskProgress(_ id: String) {
        viewingTask = id
    }

    /// Whether the new task sheet is up.
    public var isTaskSheetPresented: Bool { taskComposer != nil || viewingTask != nil }

    /// Tasks still on their way to an Agent, or that never got there: the Agents tab lists them.
    public var openTasks: [TaskProgress] {
        state.tasks.filter { !$0.foundAgent }
    }

    public func selectTaskMac(_ macId: String) {
        guard let composer = taskComposer else { return }
        // Only an explicit choice replaces the preference; a temporary fallback never does.
        defaults.set(macId, forKey: Self.taskMacKey)
        guard composer.macId != macId else { return }
        composer.switchMac(to: macId)
        lastTaskSkillsKey = nil
        let backend = backend
        Task { await backend.loadTaskOptions(macId: macId) }
    }

    public func reloadTaskOptions() {
        guard let macId = taskComposer?.macId else { return }
        let backend = backend
        Task { await backend.loadTaskOptions(macId: macId, forceReload: true, agentKind: nil) }
    }

    public func refreshTaskModels() {
        guard let composer = taskComposer else { return }
        let macId = composer.macId
        let agentKind = composer.agentKind
        let backend = backend
        Task { await backend.loadTaskOptions(macId: macId, forceReload: true, agentKind: agentKind) }
    }

    public func isRefreshingTaskModels(for macId: String) -> Bool {
        state.refreshingTaskOptions.contains(macId)
    }

    /// Picks an Agent and restores this phone's submitted model and effort preference for it.
    public func selectTaskAgent(_ kind: String) {
        taskComposer?.selectAgent(kind)
        taskOptionsArrived()
    }

    /// Chooses a workspace; its TODOs are asked for.
    public func selectTaskWorkspace(_ workspaceId: String) {
        guard let composer = taskComposer else { return }
        composer.workspaceId = workspaceId
        composer.todoId = nil
        let macId = composer.macId
        let backend = backend
        Task { await backend.loadTaskTodos(macId: macId, workspaceId: workspaceId) }
        loadTaskSkillsForSelection()
    }

    /// Fills in the form's defaults once the choices of its Mac are there.
    public func taskOptionsArrived() {
        guard let composer = taskComposer, case .ready(let options)? = state.taskOptions[composer.macId] else { return }
        let before = composer.workspaceId
        composer.applyDefaults(options: options, defaults: defaults)
        if let workspaceId = composer.workspaceId, workspaceId != before, state.todos(macId: composer.macId, workspaceId: workspaceId) == nil {
            let macId = composer.macId
            let backend = backend
            Task { await backend.loadTaskTodos(macId: macId, workspaceId: workspaceId) }
        }
        loadTaskSkillsForSelection()
    }

    public func taskSkillsSupported(for macId: String) -> Bool {
        state.macs.first { $0.id == macId }?.caps.taskSkills == true
    }

    public func taskSkillsState(for composer: TaskComposer) -> TaskSkillsState? {
        guard let key = taskSkillsKey(for: composer) else { return nil }
        return state.taskSkills[key]
    }

    public func loadTaskSkills(forceReload: Bool = false) {
        guard let composer = taskComposer, let key = taskSkillsKey(for: composer) else { return }
        loadTaskSkills(key, forceReload: forceReload)
    }

    private func taskSkillsKey(for composer: TaskComposer) -> TaskSkillsKey? {
        guard taskSkillsSupported(for: composer.macId), let workspaceId = composer.workspaceId,
              let agentKind = composer.agentKind else { return nil }
        return TaskSkillsKey(macId: composer.macId, workspaceId: workspaceId, agentKind: agentKind)
    }

    private func loadTaskSkillsForSelection() {
        // Engine snapshots also reapply defaults. Fetch once per selection, including after an
        // options refresh that moves the form to a new workspace.
        let key = taskComposer.flatMap { taskSkillsKey(for: $0) }
        guard key != lastTaskSkillsKey else { return }
        lastTaskSkillsKey = key
        if let key { loadTaskSkills(key, forceReload: false) }
    }

    private func loadTaskSkills(_ key: TaskSkillsKey, forceReload: Bool) {
        lastTaskSkillsKey = key
        let backend = backend
        Task {
            await backend.loadTaskSkills(
                macId: key.macId, workspaceId: key.workspaceId, agentKind: key.agentKind, forceReload: forceReload
            )
        }
    }

    /// Sends the form. Returns the id of the task to watch, or `nil` when the form is incomplete.
    public func createTask() async throws -> String? {
        guard let composer = taskComposer, case .ready(let options)? = state.taskOptions[composer.macId],
              var draft = composer.draft(
                options: options, skillsSupported: taskSkillsSupported(for: composer.macId), skillsState: taskSkillsState(for: composer)
              )
        else { return nil }
        composer.remember(options: options, defaults: defaults)
        draft.files = try composer.sources()
        composer.isSending = true
        composer.uploadProgress = draft.files.isEmpty ? nil : 0
        defer { composer.isSending = false; composer.uploadProgress = nil }
        return try await backend.createTask(macId: composer.macId, draft: draft, progress: { [weak composer] fraction in
            Task { @MainActor in
                guard let composer, composer.isSending else { return }
                composer.uploadProgress = fraction
            }
        })
    }

    public func task(id: String) -> TaskProgress? {
        state.tasks.first { $0.id == id }
    }

    public func retryTask(_ id: String) async throws {
        try await backend.retryTask(id: id)
    }

    public func dismissTask(_ id: String) async {
        await backend.dismissTask(id: id)
    }

    public func takeSlot(_ mac: MacState) async throws {
        try await backend.takeSlot(macId: mac.id)
    }
}
