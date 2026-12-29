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

    init(id: String, name: String, iconSymbol: String = "desktopcomputer") {
        self.id = id
        self.iconSymbol = iconSymbol
        self.name = name
    }

    init(snapshot: PairedDeviceSnapshot) {
        self.init(id: snapshot.id, name: snapshot.name, iconSymbol: snapshot.iconSymbol)
    }

    var displayRepresentation: DisplayRepresentation {
        DisplayRepresentation(
            title: IntentDialogHelper.verbatimResource(name),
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
        let service = await IntentRuntime.offlineService()
        let devices = await service.pairedDevices()
        return devices.filter { wanted.contains($0.id) }.map(PairedDeviceEntity.init(snapshot:))
    }

    func entities(matching string: String) async throws -> [PairedDeviceEntity] {
        let needle = string.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let service = await IntentRuntime.offlineService()
        let devices = await service.pairedDevices()
        guard !needle.isEmpty else { return devices.map(PairedDeviceEntity.init(snapshot:)) }
        return devices
            .filter { $0.name.lowercased().contains(needle) }
            .map(PairedDeviceEntity.init(snapshot:))
    }

    func suggestedEntities() async throws -> [PairedDeviceEntity] {
        let service = await IntentRuntime.offlineService()
        let devices = await service.pairedDevices()
        return devices.map(PairedDeviceEntity.init(snapshot:))
    }
}

// MARK: - Pending Request (cached + live inbox)

struct PendingRequestEntity: AppEntity, Identifiable, Hashable, Sendable {
    static let typeDisplayRepresentation = TypeDisplayRepresentation(
        name: "Pending Question",
        numericFormat: "\(placeholder: .int) pending questions"
    )
    static let defaultQuery = PendingRequestQuery()

    let id: String
    let macId: String
    let requestId: String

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
        self.title = snapshot.title
        self.preview = snapshot.preview
        self.deviceName = snapshot.macName
        self.agentName = snapshot.agentName
        self.projectName = snapshot.projectName
        self.isNote = snapshot.isNote
        self.isEscalated = snapshot.isEscalated
    }

    var displayRepresentation: DisplayRepresentation {
        let subtitleText = preview.isEmpty ? deviceName : "\(deviceName) · \(preview)"
        let symbol = isNote ? "note.text" : (isEscalated ? "exclamationmark.bubble.fill" : "questionmark.bubble.fill")
        return DisplayRepresentation(
            title: IntentDialogHelper.verbatimResource(title),
            subtitle: IntentDialogHelper.verbatimResource(subtitleText),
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
        let wanted = Set(identifiers)
        let items = await loadSnapshots(allowLiveRefresh: true)
        return items.filter { wanted.contains($0.id) }.map(PendingRequestEntity.init(snapshot:))
    }

    func entities(matching string: String) async throws -> [PendingRequestEntity] {
        let needle = string.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let items = await loadSnapshots(allowLiveRefresh: true)
        guard !needle.isEmpty else { return items.map(PendingRequestEntity.init(snapshot:)) }
        return items.filter {
            $0.title.lowercased().contains(needle)
                || $0.preview.lowercased().contains(needle)
                || $0.projectName.lowercased().contains(needle)
                || $0.macName.lowercased().contains(needle)
        }.map(PendingRequestEntity.init(snapshot:))
    }

    func suggestedEntities() async throws -> [PendingRequestEntity] {
        let items = await loadSnapshots(allowLiveRefresh: true)
        return items.map(PendingRequestEntity.init(snapshot:))
    }

    private func loadSnapshots(allowLiveRefresh: Bool) async -> [PendingQuestionSnapshot] {
        let service = await IntentRuntime.service()
        let cached = await service.cachedPendingQuestions()
        guard allowLiveRefresh else { return cached }
        if let report = try? await service.pendingQuestions(timeout: 8), !report.items.isEmpty || report.unreachableMacNames.isEmpty {
            return report.items
        }
        return cached
    }
}

// MARK: - Agent Session (live agents snapshot)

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
    var state: String

    init(snapshot: AgentSessionSnapshot) {
        self.id = snapshot.id
        self.macId = snapshot.macId
        self.agentKey = snapshot.agentKey
        self.sessionId = snapshot.sessionId
        self.title = snapshot.title
        self.deviceName = snapshot.macName
        self.agentName = snapshot.agentName
        self.projectName = snapshot.projectName
        self.state = snapshot.state
    }

    var displayRepresentation: DisplayRepresentation {
        let subtitleText = "\(deviceName) · \(agentName) · \(state)"
        let symbol: String
        switch state {
        case "waiting": symbol = "questionmark.bubble.fill"
        case "working": symbol = "bolt.fill"
        case "ended": symbol = "checkmark.circle"
        default: symbol = "circle"
        }
        return DisplayRepresentation(
            title: IntentDialogHelper.verbatimResource(title),
            subtitle: IntentDialogHelper.verbatimResource(subtitleText),
            image: .init(systemName: symbol)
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
        let wanted = Set(identifiers)
        let service = await IntentRuntime.service()
        let report = try? await service.activeAgents(stateFilter: .all, timeout: 8)
        let live = report?.agents ?? []
        return live.filter { wanted.contains($0.id) }.map(AgentSessionEntity.init(snapshot:))
    }

    func entities(matching string: String) async throws -> [AgentSessionEntity] {
        let needle = string.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let service = await IntentRuntime.service()
        let report = try? await service.activeAgents(stateFilter: .all, timeout: 8)
        let live = report?.agents ?? []
        guard !needle.isEmpty else { return live.map(AgentSessionEntity.init(snapshot:)) }
        return live.filter {
            $0.title.lowercased().contains(needle)
                || $0.projectName.lowercased().contains(needle)
                || $0.agentName.lowercased().contains(needle)
                || $0.macName.lowercased().contains(needle)
        }.map(AgentSessionEntity.init(snapshot:))
    }

    func suggestedEntities() async throws -> [AgentSessionEntity] {
        let service = await IntentRuntime.service()
        let report = try? await service.activeAgents(stateFilter: .all, timeout: 8)
        return (report?.agents ?? []).map(AgentSessionEntity.init(snapshot:))
    }
}

// MARK: - Todo Project (cached offline in LocalStore + refreshed live)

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

    @Property(title: "Name")
    var name: String

    @Property(title: "Device")
    var deviceName: String

    @Property(title: "Synced via iCloud")
    var viaICloud: Bool

    @Property(title: "Open Todos")
    var pendingCount: Int

    let hint: String?

    init(cached: CachedTodoProject) {
        self.id = cached.id
        self.macId = cached.macId
        self.projectId = cached.projectId
        self.icloudRepo = cached.icloudRepo
        self.hint = cached.hint
        self.name = cached.name
        self.deviceName = cached.macName
        self.viaICloud = cached.viaICloud
        self.pendingCount = Int(cached.pending)
    }

    init(target: TodoProjectTarget, pendingCount: Int = 0) {
        self.id = target.entityId
        self.macId = target.macId
        self.projectId = target.projectId
        self.icloudRepo = target.icloudRepo
        self.hint = target.projectHint
        self.name = target.projectName
        self.deviceName = target.macName
        self.viaICloud = target.viaICloud
        self.pendingCount = pendingCount
    }

    var target: TodoProjectTarget {
        TodoProjectTarget(
            macId: macId, macName: deviceName, projectId: projectId,
            projectName: name, projectHint: hint, icloudRepo: icloudRepo
        )
    }

    var displayRepresentation: DisplayRepresentation {
        let location = viaICloud ? "iCloud" : deviceName
        let subtitleText = hint.map { "\($0) · \(location)" } ?? location
        return DisplayRepresentation(
            title: IntentDialogHelper.verbatimResource(name),
            subtitle: IntentDialogHelper.verbatimResource(subtitleText),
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
        let wanted = Set(identifiers)
        let service = await IntentRuntime.offlineService()
        let cached = service.cachedTodoProjects()
        let matchedCached = cached.filter { wanted.contains($0.id) }
        if matchedCached.count == wanted.count {
            return matchedCached.map(TodoProjectEntity.init(cached:))
        }
        let started = await IntentRuntime.service()
        let refreshed = await started.refreshTodoProjects(timeout: 8)
        return refreshed.filter { wanted.contains($0.id) }.map(TodoProjectEntity.init(cached:))
    }

    func entities(matching string: String) async throws -> [TodoProjectEntity] {
        let needle = string.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let projects = await loadProjects()
        guard !needle.isEmpty else { return projects.map(TodoProjectEntity.init(cached:)) }
        return projects.filter {
            $0.name.lowercased().contains(needle)
                || ($0.hint?.lowercased().contains(needle) ?? false)
                || $0.macName.lowercased().contains(needle)
        }.map(TodoProjectEntity.init(cached:))
    }

    func suggestedEntities() async throws -> [TodoProjectEntity] {
        let projects = await loadProjects()
        return projects.map(TodoProjectEntity.init(cached:))
    }

    private func loadProjects() async -> [CachedTodoProject] {
        let service = await IntentRuntime.service()
        let refreshed = await service.refreshTodoProjects(timeout: 8)
        if !refreshed.isEmpty { return refreshed }
        return service.cachedTodoProjects()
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
        DisplayRepresentation(
            title: IntentDialogHelper.verbatimResource(text),
            subtitle: IntentDialogHelper.verbatimResource(projectName),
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
    func entities(for identifiers: [String]) async throws -> [TodoItemEntity] {
        let wanted = Set(identifiers)
        let service = await IntentRuntime.service()
        let cachedProjects = service.cachedTodoProjects()
        let projectsById = Dictionary(cachedProjects.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })

        // Group requested item IDs by their encoded project prefix (`<projectEntityId>::<todoId>`).
        var byProject: [String: Set<String>] = [:]
        for identifier in wanted {
            guard let range = identifier.range(of: "::", options: .backwards) else { continue }
            let projectKey = String(identifier[..<range.lowerBound])
            let todoId = String(identifier[range.upperBound...])
            byProject[projectKey, default: []].insert(todoId)
        }

        var results: [TodoItemEntity] = []
        for (projectKey, todoIds) in byProject {
            let target: TodoProjectTarget?
            if let cached = projectsById[projectKey] {
                target = TodoProjectTarget(cached: cached)
            } else {
                let refreshed = await service.refreshTodoProjects(timeout: 8)
                target = refreshed.first(where: { $0.id == projectKey }).map(TodoProjectTarget.init(cached:))
            }
            guard let target, let list = try? await service.getTodos(project: target, includeCompleted: true, timeout: 8) else {
                continue
            }
            for item in list.items where todoIds.contains(item.todoId) {
                results.append(TodoItemEntity(snapshot: item))
            }
        }
        return results
    }

    func entities(matching string: String) async throws -> [TodoItemEntity] {
        let needle = string.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let service = await IntentRuntime.service()
        guard let list = try? await service.getTodos(project: nil, includeCompleted: false, timeout: 8) else { return [] }
        let items = list.items
        guard !needle.isEmpty else { return items.map(TodoItemEntity.init(snapshot:)) }
        return items
            .filter { $0.text.lowercased().contains(needle) }
            .map(TodoItemEntity.init(snapshot:))
    }

    func suggestedEntities() async throws -> [TodoItemEntity] {
        let service = await IntentRuntime.service()
        guard let list = try? await service.getTodos(project: nil, includeCompleted: false, timeout: 8) else { return [] }
        return list.items.map(TodoItemEntity.init(snapshot:))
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

    @Property(title: "Mode")
    var mode: ComputerModeOption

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
        } else {
            self.deviceName = String(localized: "All devices")
        }
        self.isOnline = summary.isOnline
        self.mode = ComputerModeOption(coreMode: summary.mode)
        self.awayNote = summary.awayNote
        self.autoRepliesCount = summary.autoRepliesCount
        self.pendingQuestionsCount = summary.pendingQuestionsCount
        self.escalatedWaitingCount = summary.escalatedWaitingCount
        self.workingAgentsCount = summary.workingAgentsCount
    }

    var displayRepresentation: DisplayRepresentation {
        let statusWord = isOnline ? IntentFormatting.modeLabel(mode.coreMode) : String(localized: "Offline")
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
        let service = await IntentRuntime.service()
        let ids = identifiers.flatMap { $0.split(separator: ",").map(String.init) }.filter { !$0.isEmpty }
        guard let summary = try? await service.computerStatus(targetMacIds: ids.isEmpty ? nil : ids, timeout: 8) else {
            return []
        }
        return [ComputerStatusEntity(summary: summary)]
    }
}
