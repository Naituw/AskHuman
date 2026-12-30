import AppIntents
import Foundation
import AHCore
import AHProtocol
import AHStore

// MARK: - Paired Device (offline Keychain-backed)

struct PairedDeviceEntity: AppEntity, Identifiable, Hashable, Sendable {
    static let typeDisplayRepresentation = TypeDisplayRepresentation(
        name: "Paired Device",
        numericFormat: "\(placeholder: .int) paired devices"
    )
    static let defaultQuery = PairedDeviceQuery()

    let id: String

    @Property(title: "Name")
    var name: String

    let iconSymbol: String
    let disambiguator: String?

    init(id: String, name: String, iconSymbol: String = "desktopcomputer", disambiguator: String? = nil) {
        self.id = id
        self.iconSymbol = iconSymbol
        self.disambiguator = disambiguator
        self.name = name
    }

    init(snapshot: PairedDeviceSnapshot, disambiguator: String? = nil) {
        self.init(id: snapshot.id, name: snapshot.name, iconSymbol: snapshot.iconSymbol, disambiguator: disambiguator)
    }

    var displayRepresentation: DisplayRepresentation {
        DisplayRepresentation(
            title: IntentDialogHelper.verbatimResource(name),
            subtitle: disambiguator.map(IntentDialogHelper.verbatimResource),
            image: .init(systemName: iconSymbol)
        )
    }

    static func == (lhs: PairedDeviceEntity, rhs: PairedDeviceEntity) -> Bool {
        lhs.id == rhs.id
    }

    func hash(into hasher: inout Hasher) {
        hasher.combine(id)
    }
}

struct PairedDeviceQuery: EntityStringQuery, Sendable {
    func entities(for identifiers: [String]) async throws -> [PairedDeviceEntity] {
        let wanted = Set(identifiers)
        let all = await IntentRuntime.pairedDevicesOffline()
        let entities = Self.makeEntities(from: all)
        return entities.filter { wanted.contains($0.id) }
    }

    func entities(matching string: String) async throws -> [PairedDeviceEntity] {
        let needle = string.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let all = await IntentRuntime.pairedDevicesOffline()
        let entities = Self.makeEntities(from: all)
        guard !needle.isEmpty else { return entities }
        return entities.filter {
            $0.name.lowercased().contains(needle)
                || ($0.disambiguator?.lowercased().contains(needle) ?? false)
        }
    }

    func suggestedEntities() async throws -> [PairedDeviceEntity] {
        let all = await IntentRuntime.pairedDevicesOffline()
        return Self.makeEntities(from: all)
    }

    private static func makeEntities(from devices: [PairedDeviceSnapshot]) -> [PairedDeviceEntity] {
        var nameCounts: [String: Int] = [:]
        for device in devices {
            nameCounts[device.name.lowercased(), default: 0] += 1
        }
        return devices.map { device in
            let isDuplicate = (nameCounts[device.name.lowercased()] ?? 0) > 1
            let subtitle: String?
            if isDuplicate {
                if device.macName.lowercased() != device.name.lowercased(), !device.macName.isEmpty {
                    subtitle = device.macName
                } else {
                    let transport = device.isDirectMode ? String(localized: "Direct") : String(localized: "Relay")
                    subtitle = "\(transport) · \(device.id.prefix(6))"
                }
            } else {
                subtitle = nil
            }
            return PairedDeviceEntity(snapshot: device, disambiguator: subtitle)
        }
    }
}

// MARK: - Pending Request (instant cached + partial-offline safe live refresh)

struct PendingRequestEntity: AppEntity, Identifiable, Hashable, Sendable {
    static let typeDisplayRepresentation = TypeDisplayRepresentation(
        name: "Pending Request",
        numericFormat: "\(placeholder: .int) pending requests"
    )
    static let defaultQuery = PendingRequestQuery()

    let id: String
    let macId: String
    let requestId: String
    let kind: String
    let isAwayReport: Bool

    @Property(title: "Title")
    var title: String

    @Property(title: "Preview")
    var preview: String

    @Property(title: "Device")
    var deviceName: String

    @Property(title: "Agent")
    var agentName: String

    @Property(title: "Project")
    var projectName: String

    @Property(title: "Note Only")
    var isNote: Bool

    @Property(title: "Escalated")
    var isEscalated: Bool

    init(snapshot: PendingQuestionSnapshot) {
        self.id = snapshot.id
        self.macId = snapshot.macId
        self.requestId = snapshot.requestId
        self.kind = snapshot.kind
        self.isAwayReport = snapshot.isAwayReport
        self.title = snapshot.title
        self.preview = snapshot.preview
        self.deviceName = snapshot.macName
        self.agentName = snapshot.agentName
        self.projectName = snapshot.projectName
        self.isNote = snapshot.isNote
        self.isEscalated = snapshot.isEscalated
    }

    var displayRepresentation: DisplayRepresentation {
        var context: [String] = []
        if kind == "confirm" {
            context.append(String(localized: "Confirmation"))
        } else if isAwayReport {
            context.append(String(localized: "Away report"))
        } else if isNote {
            context.append(String(localized: "Note"))
        }
        if !deviceName.isEmpty { context.append(deviceName) }
        if !projectName.isEmpty { context.append(projectName) }
        if !agentName.isEmpty && agentName.caseInsensitiveCompare(title) != .orderedSame {
            context.append(agentName)
        }
        let header = context.joined(separator: " · ")
        let subtitleText: String
        if preview.isEmpty {
            subtitleText = header
        } else if header.isEmpty {
            subtitleText = preview
        } else {
            subtitleText = "\(header) — \(preview)"
        }

        let symbol: String
        if isNote {
            symbol = "note.text"
        } else if kind == "confirm" {
            symbol = "checkmark.shield.fill"
        } else if isEscalated {
            symbol = "exclamationmark.bubble.fill"
        } else {
            symbol = "questionmark.bubble.fill"
        }
        return DisplayRepresentation(
            title: IntentDialogHelper.verbatimResource(title),
            subtitle: subtitleText.isEmpty ? nil : IntentDialogHelper.verbatimResource(subtitleText),
            image: .init(systemName: symbol)
        )
    }

    static func == (lhs: PendingRequestEntity, rhs: PendingRequestEntity) -> Bool {
        lhs.id == rhs.id
    }

    func hash(into hasher: inout Hasher) {
        hasher.combine(id)
    }
}

struct PendingRequestQuery: EntityStringQuery, Sendable {
    func entities(for identifiers: [String]) async throws -> [PendingRequestEntity] {
        guard !identifiers.isEmpty else { return [] }
        let offline = await IntentRuntime.offlineService()
        let cached = await offline.cachedPendingQuestions()
        let cachedById = Dictionary(cached.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        if identifiers.allSatisfy({ cachedById[$0] != nil }) {
            return identifiers.compactMap { cachedById[$0].map(PendingRequestEntity.init(snapshot:)) }
        }
        let service = await IntentRuntime.service()
        let refreshed = await service.pendingQuestionsWithOfflineFallback(timeout: 8)
        let byId = Dictionary(refreshed.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        return identifiers.compactMap { byId[$0].map(PendingRequestEntity.init(snapshot:)) }
    }

    func entities(matching string: String) async throws -> IntentItemCollection<PendingRequestEntity> {
        let words = string.lowercased().split(whereSeparator: \.isWhitespace)
        let items = await loadSnapshotsFast()
        let filtered: [PendingQuestionSnapshot]
        if words.isEmpty {
            filtered = items
        } else {
            filtered = items.filter { item in
                let haystack = [item.title, item.preview, item.projectName, item.agentName, item.macName]
                    .joined(separator: "\n")
                    .lowercased()
                return words.allSatisfy { haystack.contains($0) }
            }
        }
        return Self.sectionedCollection(from: filtered)
    }

    func suggestedEntities() async throws -> IntentItemCollection<PendingRequestEntity> {
        let items = await loadSnapshotsFast()
        return Self.sectionedCollection(from: items)
    }

    /// Returns cached pending requests immediately without waiting on unrelated offline Macs;
    /// falls back to a live partial-offline-safe refresh only on a cold empty cache.
    private func loadSnapshotsFast() async -> [PendingQuestionSnapshot] {
        let offline = await IntentRuntime.offlineService()
        let cached = await offline.cachedPendingQuestions()
        if !cached.isEmpty {
            return cached
        }
        let service = await IntentRuntime.service()
        return await service.pendingQuestionsWithOfflineFallback(timeout: 8)
    }

    private static func sectionedCollection(from items: [PendingQuestionSnapshot]) -> IntentItemCollection<PendingRequestEntity> {
        let groups = IntentService.groupPendingQuestions(items)
        let distinctMacs = Set(groups.map(\.macId))
        let showMac = distinctMacs.count > 1
        let sections: [IntentItemSection<PendingRequestEntity>] = groups.map { group in
            let titleText: String
            if group.projectName.isEmpty {
                titleText = group.macName
            } else if showMac && !group.macName.isEmpty {
                titleText = "\(group.projectName) · \(group.macName)"
            } else {
                titleText = group.projectName
            }
            return IntentItemSection(
                IntentDialogHelper.verbatimResource(titleText),
                items: group.items.map(PendingRequestEntity.init(snapshot:))
            )
        }
        return IntentItemCollection(sections: sections)
    }
}

// MARK: - Agent Session (localized state + sectioned picker + scoped lookup)

struct AgentSessionEntity: AppEntity, Identifiable, Hashable, Sendable {
    static let typeDisplayRepresentation = TypeDisplayRepresentation(
        name: "Agent Session",
        numericFormat: "\(placeholder: .int) agent sessions"
    )
    static let defaultQuery = AgentSessionQuery()

    let id: String
    let macId: String
    let agentKey: String
    let sessionId: String

    @Property(title: "Title")
    var title: String

    @Property(title: "Device")
    var deviceName: String

    @Property(title: "Agent")
    var agentName: String

    @Property(title: "Project")
    var projectName: String

    @Property(title: "State")
    var state: AgentSessionStateOption

    init(snapshot: AgentSessionSnapshot) {
        self.id = snapshot.id
        self.macId = snapshot.macId
        self.agentKey = snapshot.agentKey
        self.sessionId = snapshot.sessionId
        self.title = snapshot.title
        self.deviceName = snapshot.macName
        self.agentName = snapshot.agentName
        self.projectName = snapshot.projectName
        self.state = AgentSessionStateOption(snapshot: snapshot)
    }

    var displayRepresentation: DisplayRepresentation {
        let subtitleText = "\(deviceName) · \(agentName) · \(state.localizedTitle)"
        return DisplayRepresentation(
            title: IntentDialogHelper.verbatimResource(title),
            subtitle: IntentDialogHelper.verbatimResource(subtitleText),
            image: .init(systemName: state.symbol)
        )
    }

    static func == (lhs: AgentSessionEntity, rhs: AgentSessionEntity) -> Bool {
        lhs.id == rhs.id
    }

    func hash(into hasher: inout Hasher) {
        hasher.combine(id)
    }
}

struct AgentSessionQuery: EntityStringQuery, Sendable {
    func entities(for identifiers: [String]) async throws -> [AgentSessionEntity] {
        guard !identifiers.isEmpty else { return [] }
        let service = await IntentRuntime.service()
        let resolved = await service.agentSessions(identifiers: identifiers, timeout: 8)
        return resolved.map(AgentSessionEntity.init(snapshot:))
    }

    func entities(matching string: String) async throws -> IntentItemCollection<AgentSessionEntity> {
        let words = string.lowercased().split(whereSeparator: \.isWhitespace)
        let sessions = await Self.loadSessions(includeEnded: true)
        let filtered: [AgentSessionSnapshot]
        if words.isEmpty {
            filtered = sessions
        } else {
            filtered = sessions.filter { item in
                let haystack = [item.title, item.projectName, item.agentName, item.macName]
                    .joined(separator: "\n")
                    .lowercased()
                return words.allSatisfy { haystack.contains($0) }
            }
        }
        return Self.sectionedCollection(from: filtered)
    }

    func suggestedEntities() async throws -> IntentItemCollection<AgentSessionEntity> {
        let sessions = await Self.loadSessions(includeEnded: true)
        return Self.sectionedCollection(from: sessions)
    }

    static func loadSessions(includeEnded: Bool) async -> [AgentSessionSnapshot] {
        let hasLive = await IntentRuntime.hasLiveRuntime
        if hasLive {
            let offline = await IntentRuntime.offlineService()
            let cached = await offline.cachedAgentSessions()
            if !cached.isEmpty {
                return includeEnded ? cached : cached.filter { !$0.isEnded }
            }
        }
        let service = await IntentRuntime.service()
        let report = try? await service.activeAgents(stateFilter: .all, timeout: 8)
        let all = report?.agents ?? []
        return includeEnded ? all : all.filter { !$0.isEnded }
    }

    static func sectionedCollection(from sessions: [AgentSessionSnapshot]) -> IntentItemCollection<AgentSessionEntity> {
        let buckets: [(key: String, title: LocalizedStringResource)] = [
            ("waiting", "Waiting for You"),
            ("working", "Working"),
            ("idle", "Idle"),
            ("ended", "Ended"),
        ]
        var sections: [IntentItemSection<AgentSessionEntity>] = []
        for bucket in buckets {
            let matched = sessions
                .filter { $0.state == bucket.key }
                .map(AgentSessionEntity.init(snapshot:))
            if !matched.isEmpty {
                sections.append(IntentItemSection(bucket.title, items: matched))
            }
        }
        return IntentItemCollection(sections: sections)
    }
}

/// Picker options provider for `SetSessionAwayIntent` that excludes ended sessions while keeping
/// `AgentSessionEntity` compatible with chaining from `GetActiveAgentsIntent`.
struct MutableAgentSessionOptionsProvider: DynamicOptionsProvider, Sendable {
    func results() async throws -> IntentItemCollection<AgentSessionEntity> {
        let sessions = await AgentSessionQuery.loadSessions(includeEnded: false)
        return AgentSessionQuery.sectionedCollection(from: sessions)
    }
}

// MARK: - Todo Project (instant per-Mac snapshot projection via TodoSources/TodoRows)

struct TodoProjectEntity: AppEntity, Identifiable, Hashable, Sendable {
    static let typeDisplayRepresentation = TypeDisplayRepresentation(
        name: "Todo Project",
        numericFormat: "\(placeholder: .int) todo projects"
    )
    static let defaultQuery = TodoProjectQuery()

    let id: String
    let macId: String
    let projectId: String
    let icloudRepo: String?
    let hint: String?
    let isOnlyOnItsMac: Bool

    @Property(title: "Name")
    var name: String

    @Property(title: "Device")
    var deviceName: String

    @Property(title: "Synced via iCloud")
    var viaICloud: Bool

    @Property(title: "Open Todos")
    var pendingCount: Int

    init(projected: ProjectedTodoProject) {
        self.id = projected.id
        self.macId = projected.target.macId
        self.projectId = projected.target.projectId
        self.icloudRepo = projected.target.icloudRepo
        self.hint = projected.target.projectHint
        self.isOnlyOnItsMac = projected.isOnlyOnItsMac
        self.name = projected.target.projectName
        self.deviceName = projected.target.macName
        self.viaICloud = projected.target.viaICloud
        self.pendingCount = Int(projected.pending)
    }

    var target: TodoProjectTarget {
        TodoProjectTarget(
            macId: macId, macName: deviceName, projectId: projectId,
            projectName: name, projectHint: hint, icloudRepo: icloudRepo
        )
    }

    var displayRepresentation: DisplayRepresentation {
        var parts: [String] = []
        if let hint, !hint.isEmpty {
            parts.append(hint)
        }
        if viaICloud {
            parts.append("iCloud")
        } else if isOnlyOnItsMac && !deviceName.isEmpty {
            parts.append(String(localized: "Only on \(deviceName)"))
        } else if !deviceName.isEmpty {
            parts.append(deviceName)
        }
        if pendingCount > 0 {
            parts.append(String(localized: "\(pendingCount) open"))
        }
        let subtitleText = parts.joined(separator: " · ")
        return DisplayRepresentation(
            title: IntentDialogHelper.verbatimResource(name),
            subtitle: subtitleText.isEmpty ? nil : IntentDialogHelper.verbatimResource(subtitleText),
            image: .init(systemName: viaICloud ? "icloud" : "folder")
        )
    }

    static func == (lhs: TodoProjectEntity, rhs: TodoProjectEntity) -> Bool {
        lhs.id == rhs.id
    }

    func hash(into hasher: inout Hasher) {
        hasher.combine(id)
    }
}

struct TodoProjectQuery: EntityStringQuery, Sendable {
    func entities(for identifiers: [String]) async throws -> [TodoProjectEntity] {
        guard !identifiers.isEmpty else { return [] }
        let offline = await IntentRuntime.offlineService()
        let cached = await offline.resolveCachedTodoProjects(identifiers: identifiers)
        if cached.count == identifiers.count {
            return cached.map(TodoProjectEntity.init(projected:))
        }
        let started = await IntentRuntime.service()
        _ = await started.refreshTodoProjects(macIds: nil, timeout: 8)
        let refreshed = await started.resolveCachedTodoProjects(identifiers: identifiers)
        return refreshed.map(TodoProjectEntity.init(projected:))
    }

    func entities(matching string: String) async throws -> IntentItemCollection<TodoProjectEntity> {
        let sections = await loadSectionsFast(query: string)
        return Self.makeCollection(from: sections)
    }

    func suggestedEntities() async throws -> IntentItemCollection<TodoProjectEntity> {
        let sections = await loadSectionsFast(query: "")
        return Self.makeCollection(from: sections)
    }

    /// Returns cached per-Mac snapshot projection immediately without waiting on unrelated offline Macs;
    /// refreshes all Macs on cold cache or only newly paired Macs that have no snapshot yet (skipping
    /// per-keystroke refreshes when local search already finds matches).
    private func loadSectionsFast(query: String) async -> [ProjectedTodoSection] {
        let offline = await IntentRuntime.offlineService()
        let hasCached = await offline.hasCachedTodoProjects()
        let missing = await offline.missingTodoSnapshotMacIds()
        if hasCached && missing.isEmpty {
            return await offline.projectedTodoSections(query: query)
        }
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        if hasCached && !trimmed.isEmpty {
            let localMatches = await offline.projectedTodoSections(query: trimmed)
            if !localMatches.isEmpty {
                return localMatches
            }
        }
        let service = await IntentRuntime.service()
        if !hasCached {
            _ = await service.refreshTodoProjects(macIds: nil, timeout: 8)
        } else {
            _ = await service.refreshTodoProjects(macIds: Set(missing), timeout: 4)
        }
        return await service.projectedTodoSections(query: query)
    }

    private static func makeCollection(from sections: [ProjectedTodoSection]) -> IntentItemCollection<TodoProjectEntity> {
        let items = sections.map { section in
            IntentItemSection(
                sectionTitle(for: section.kind),
                items: section.items.map(TodoProjectEntity.init(projected:))
            )
        }
        return IntentItemCollection(sections: items)
    }

    private static func sectionTitle(for kind: ProjectedTodoSection.Kind) -> LocalizedStringResource {
        switch kind {
        case .defaultProject:
            return "Default Project"
        case .withTodos(let macName):
            if let macName, !macName.isEmpty {
                return "Todo projects · \(macName)"
            }
            return "Todo projects"
        case .synced:
            return "Synced with iCloud"
        case .recent(let macName):
            if let macName, !macName.isEmpty {
                return "Recent projects · \(macName)"
            }
            return "Recent projects"
        case .localOnly(_, let macName):
            return "Only on \(macName)"
        case .empty:
            return "No todos yet"
        }
    }
}

// MARK: - Todo Item

struct TodoItemEntity: AppEntity, Identifiable, Hashable, Sendable {
    static let typeDisplayRepresentation = TypeDisplayRepresentation(
        name: "Todo Item",
        numericFormat: "\(placeholder: .int) todos"
    )
    static let defaultQuery = TodoItemQuery()

    let id: String
    let todoId: String
    let macId: String
    let projectId: String
    let icloudRepo: String?
    let projectHint: String?
    let claimedBy: String?
    let doneBy: String?
    let reminderOnly: Bool

    @Property(title: "Text")
    var text: String

    @Property(title: "Project")
    var projectName: String

    @Property(title: "Device")
    var deviceName: String

    @Property(title: "Completed")
    var isCompleted: Bool

    init(snapshot: TodoItemSnapshot) {
        self.id = snapshot.id
        self.todoId = snapshot.todoId
        self.macId = snapshot.project.macId
        self.projectId = snapshot.project.projectId
        self.icloudRepo = snapshot.project.icloudRepo
        self.projectHint = snapshot.project.projectHint
        self.claimedBy = snapshot.claimedBy
        self.doneBy = snapshot.doneBy
        self.reminderOnly = snapshot.reminderOnly
        self.text = snapshot.text
        self.projectName = snapshot.project.projectName
        self.deviceName = snapshot.project.macName
        self.isCompleted = snapshot.isCompleted
    }

    init(added: AddedTodoResult) {
        self.id = TodoItemSnapshot.entityId(projectEntityId: added.project.entityId, todoId: added.todoId)
        self.todoId = added.todoId
        self.macId = added.project.macId
        self.projectId = added.project.projectId
        self.icloudRepo = added.project.icloudRepo
        self.projectHint = added.project.projectHint
        self.claimedBy = nil
        self.doneBy = nil
        self.reminderOnly = false
        self.text = added.text
        self.projectName = added.project.projectName
        self.deviceName = added.project.macName
        self.isCompleted = false
    }

    var projectTarget: TodoProjectTarget {
        TodoProjectTarget(
            macId: macId, macName: deviceName, projectId: projectId,
            projectName: projectName, projectHint: projectHint, icloudRepo: icloudRepo
        )
    }

    var displayRepresentation: DisplayRepresentation {
        var parts: [String] = []
        if !projectName.isEmpty { parts.append(projectName) }
        let location = icloudRepo != nil ? "iCloud" : deviceName
        if !location.isEmpty { parts.append(location) }
        if isCompleted {
            if let doneBy, !doneBy.isEmpty {
                let label = TodoAgentName.label(doneBy)
                parts.append(String(localized: "Completed by \(label)"))
            } else {
                parts.append(String(localized: "Completed"))
            }
        } else if reminderOnly {
            parts.append(String(localized: "Reminder only"))
        } else if let claimedBy, !claimedBy.isEmpty {
            let label = TodoAgentName.label(claimedBy)
            parts.append(String(localized: "In progress · \(label)"))
        }
        let subtitleText = parts.joined(separator: " · ")
        return DisplayRepresentation(
            title: IntentDialogHelper.verbatimResource(text),
            subtitle: subtitleText.isEmpty ? nil : IntentDialogHelper.verbatimResource(subtitleText),
            image: .init(systemName: isCompleted ? "checkmark.circle.fill" : "circle")
        )
    }

    static func == (lhs: TodoItemEntity, rhs: TodoItemEntity) -> Bool {
        lhs.id == rhs.id
    }

    func hash(into hasher: inout Hasher) {
        hasher.combine(id)
    }
}

struct TodoItemQuery: EntityStringQuery, Sendable {
    @IntentParameterDependency<CompleteTodoIntent>(\.$project)
    var completeTodoIntent

    func entities(for identifiers: [String]) async throws -> [TodoItemEntity] {
        guard !identifiers.isEmpty else { return [] }
        let service = await IntentRuntime.service()
        let snapshots = await service.todoItems(identifiers: identifiers, timeout: 8)
        let byId = Dictionary(snapshots.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        return identifiers.compactMap { byId[$0].map(TodoItemEntity.init(snapshot:)) }
    }

    func entities(matching string: String) async throws -> [TodoItemEntity] {
        let words = string.lowercased().split(whereSeparator: \.isWhitespace)
        let items = await loadOpenItems()
        guard !words.isEmpty else { return items.map(TodoItemEntity.init(snapshot:)) }
        return items
            .filter { item in
                let haystack = [item.text, item.project.projectName].joined(separator: "\n").lowercased()
                return words.allSatisfy { haystack.contains($0) }
            }
            .map(TodoItemEntity.init(snapshot:))
    }

    func suggestedEntities() async throws -> [TodoItemEntity] {
        let items = await loadOpenItems()
        return items.map(TodoItemEntity.init(snapshot:))
    }

    private func loadOpenItems() async -> [TodoItemSnapshot] {
        let service = await IntentRuntime.service()
        let explicit = completeTodoIntent?.project.target
        guard case .resolved(let target)? = try? await service.resolveTodoTarget(explicit: explicit) else {
            return []
        }
        guard let list = try? await service.getTodos(
            project: target, includeCompleted: false, recordPreferredICloudMac: false, timeout: 8
        ) else {
            return []
        }
        return list.items
    }
}

// MARK: - Computer Status (structured return value for GetComputerStatusIntent)

struct ComputerStatusEntity: AppEntity, Identifiable, Hashable, Sendable {
    static let typeDisplayRepresentation = TypeDisplayRepresentation(name: "Computer Status")
    static let defaultQuery = ComputerStatusQuery()

    let id: String

    @Property(title: "Device")
    var deviceName: String

    @Property(title: "Online")
    var isOnline: Bool

    @Property(title: "Online Devices")
    var onlineCount: Int

    @Property(title: "Total Devices")
    var totalCount: Int

    @Property(title: "Mode")
    var mode: ComputerStatusModeOption

    @Property(title: "Away Note")
    var awayNote: String?

    @Property(title: "Auto-Replies")
    var autoRepliesCount: Int

    @Property(title: "Pending Questions")
    var pendingQuestionsCount: Int

    @Property(title: "Escalated Waiting")
    var escalatedWaitingCount: Int

    @Property(title: "Working Agents")
    var workingAgentsCount: Int

    init(summary: ComputerStatusSummary) {
        self.id = summary.devices.map(\.id).joined(separator: ",")
        if summary.devices.count == 1, let only = summary.devices.first {
            self.deviceName = only.name
        } else if summary.isAllPairedDevices {
            self.deviceName = String(localized: "All paired devices")
        } else {
            self.deviceName = String(localized: "\(summary.devices.count) devices")
        }
        self.isOnline = summary.isOnline
        self.onlineCount = summary.onlineCount
        self.totalCount = summary.totalCount
        self.mode = ComputerStatusModeOption(coreStatusMode: summary.statusMode)
        self.awayNote = summary.awayNote
        self.autoRepliesCount = summary.autoRepliesCount
        self.pendingQuestionsCount = summary.pendingQuestionsCount
        self.escalatedWaitingCount = summary.escalatedWaitingCount
        self.workingAgentsCount = summary.workingAgentsCount
    }

    var displayRepresentation: DisplayRepresentation {
        let statusWord = IntentFormatting.statusModeLabel(mode.coreStatusMode)
        return DisplayRepresentation(
            title: IntentDialogHelper.verbatimResource(deviceName),
            subtitle: IntentDialogHelper.verbatimResource(statusWord),
            image: .init(systemName: isOnline ? "desktopcomputer" : "desktopcomputer.trianglebadge.exclamationmark")
        )
    }

    static func == (lhs: ComputerStatusEntity, rhs: ComputerStatusEntity) -> Bool {
        lhs.id == rhs.id
    }

    func hash(into hasher: inout Hasher) {
        hasher.combine(id)
    }
}

struct ComputerStatusQuery: EntityQuery, Sendable {
    func entities(for identifiers: [String]) async throws -> [ComputerStatusEntity] {
        guard !identifiers.isEmpty else { return [] }
        let service = await IntentRuntime.service()
        let groups: [[String]] = identifiers.map { identifier in
            identifier.split(separator: ",").map(String.init).filter { !$0.isEmpty }
        }
        let summaries = await service.computerStatusForGroups(groups: groups, timeout: 8)
        var seenIds = Set<String>()
        return summaries.compactMap { summary -> ComputerStatusEntity? in
            guard let summary else { return nil }
            let entity = ComputerStatusEntity(summary: summary)
            return seenIds.insert(entity.id).inserted ? entity : nil
        }
    }
}
