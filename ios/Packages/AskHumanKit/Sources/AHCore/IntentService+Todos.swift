import Foundation
import AHProtocol
import AHStore

// Headless Todo intents reusing QuickTodoComposer's remembered target defaults, iCloud multi-Mac
// failover semantics, and clientMsgId idempotency (never queuing offline writes).

/// Target project reference carried by `TodoProjectEntity` and `TodoItemEntity`.
public struct TodoProjectTarget: Sendable, Equatable, Hashable {
    public var macId: String
    public var macName: String
    public var projectId: String
    public var projectName: String
    public var projectHint: String?
    public var icloudRepo: String?

    public var viaICloud: Bool { icloudRepo != nil }

    public var entityId: String {
        icloudRepo.map(CachedTodoProject.icloudKey) ?? CachedTodoProject.macKey(macId: macId, projectId: projectId)
    }

    public init(
        macId: String, macName: String, projectId: String, projectName: String,
        projectHint: String? = nil, icloudRepo: String? = nil
    ) {
        self.macId = macId
        self.macName = macName
        self.projectId = projectId
        self.projectName = projectName
        self.projectHint = projectHint
        self.icloudRepo = icloudRepo
    }

    public init(quickTarget: QuickTodoTarget) {
        self.init(
            macId: quickTarget.macId, macName: quickTarget.macName, projectId: quickTarget.projectId,
            projectName: quickTarget.projectName, projectHint: quickTarget.projectHint, icloudRepo: quickTarget.icloudRepo
        )
    }

    public init(cached: CachedTodoProject) {
        self.init(
            macId: cached.macId, macName: cached.macName, projectId: cached.projectId,
            projectName: cached.name, projectHint: cached.hint, icloudRepo: cached.icloudRepo
        )
    }
}

public struct AddedTodoResult: Sendable, Equatable {
    public var todoId: String
    public var text: String
    public var project: TodoProjectTarget
}

public struct TodoItemSnapshot: Identifiable, Sendable, Equatable {
    public var id: String
    public var todoId: String
    public var text: String
    public var project: TodoProjectTarget
    public var isCompleted: Bool
    public var claimedBy: String?
    public var reminderOnly: Bool

    public static func entityId(projectEntityId: String, todoId: String) -> String {
        projectEntityId + "::" + todoId
    }

    public init(project: TodoProjectTarget, pending item: TodoItem) {
        self.id = Self.entityId(projectEntityId: project.entityId, todoId: item.id)
        self.todoId = item.id
        self.text = item.text
        self.project = project
        self.isCompleted = false
        self.claimedBy = item.claimedBy
        self.reminderOnly = item.reminderOnly
    }

    public init(project: TodoProjectTarget, done item: TodoDoneItem) {
        self.id = Self.entityId(projectEntityId: project.entityId, todoId: item.id)
        self.todoId = item.id
        self.text = item.text
        self.project = project
        self.isCompleted = true
        self.claimedBy = item.doneBy
        self.reminderOnly = false
    }
}

public struct ProjectTodosResult: Sendable, Equatable {
    public var project: TodoProjectTarget
    public var items: [TodoItemSnapshot]
    public var pendingTotal: UInt64
}

public enum CompleteTodoOutcome: Sendable, Equatable {
    case completed
    case alreadyHandled
}

extension IntentService {
    /// Cached todo projects available instantly offline for AppIntents pickers.
    public func cachedTodoProjects() -> [CachedTodoProject] {
        store.cachedTodoProjects()
    }

    /// Refreshes todo projects from all reachable Macs supporting `caps.todos`, updating `LocalStore`.
    public func refreshTodoProjects(timeout: TimeInterval = 10) async -> [CachedTodoProject] {
        let devices = await pairedDevices()
        guard !devices.isEmpty else { return store.cachedTodoProjects() }
        let refreshed: [CachedTodoProject]? = try? await backend.withBackgroundLease(
            macIds: nil, readiness: .todos, timeout: timeout
        ) { snapshot in
            for mac in snapshot.state.macs where snapshot.readyMacIds.contains(mac.id) && mac.caps.todos {
                if let reply = try? await backend.todoProjects(macId: mac.id) {
                    if let mode = TodoMode(rawValue: reply.mode) {
                        preferences.saveTodoMode(mode, for: mac.id)
                        if mode == .icloud { preferences.setLastICloudMacId(mac.id) }
                    }
                    // `PhoneEngine.todoProjects` also merges into `LocalStore`, and doing it here covers `MockBackend`.
                    store.mergeTodoProjects(reply, macId: mac.id, macName: mac.name, now: clock.now())
                }
            }
            return store.cachedTodoProjects()
        }
        return refreshed ?? store.cachedTodoProjects()
    }

    /// Adds a todo to the explicit project or `QuickTodoComposer`'s remembered default target.
    /// Reuses iCloud multi-Mac failover and idempotent `clientMsgId` retry; fails cleanly offline.
    public func addTodo(
        text rawText: String,
        project: TodoProjectTarget? = nil,
        clientMsgId: String? = nil,
        timeout: TimeInterval = 13
    ) async throws -> AddedTodoResult {
        let body: String
        switch TodoText.validate(rawText) {
        case .success(let valid):
            body = valid
        case .failure(.empty):
            throw IntentServiceError.todoEmpty
        case .failure(.tooLong):
            throw IntentServiceError.todoTooLong(limit: Wire.todoTextMaxChars)
        }

        let target = try resolveWriteTarget(explicit: project)
        let leaseIds: Set<String>? = target.viaICloud ? nil : [target.macId]

        return try await backend.withBackgroundLease(macIds: leaseIds, readiness: .todos, timeout: timeout) { snapshot in
            let route = try await resolveTodoRoute(for: target, snapshot: snapshot)
            let msgId = clientMsgId ?? UUID().uuidString
            let operation = TodoMutation.add(localId: msgId, text: body)
                .operation(clientMsgId: msgId, projectId: route.projectId)
            let ack = try await applyTodoIdempotent(macId: route.macId, macName: route.macName, operation: operation)
            switch ack.status {
            case "ok":
                let resolvedProject = TodoProjectTarget(
                    macId: route.macId, macName: route.macName, projectId: route.projectId,
                    projectName: target.projectName, projectHint: target.projectHint, icloudRepo: target.icloudRepo
                )
                return AddedTodoResult(todoId: ack.todoId ?? msgId, text: body, project: resolvedProject)
            case "notFound":
                throw IntentServiceError.todoProjectGone(target.viaICloud ? nil : route.macName)
            case "rejected":
                throw IntentServiceError.todoRefused(ack.reason ?? "")
            default:
                throw IntentServiceError.todoSaveFailed
            }
        }
    }

    /// Reads pending (and optionally recently completed) todos for a project.
    public func getTodos(
        project: TodoProjectTarget? = nil,
        includeCompleted: Bool = false,
        timeout: TimeInterval = 13
    ) async throws -> ProjectTodosResult {
        let explicitOrDefault = project
            ?? preferences.quickTodoTarget().map(TodoProjectTarget.init(quickTarget:))
            ?? store.cachedTodoProjects().first.map(TodoProjectTarget.init(cached:))

        let leaseIds: Set<String>? = explicitOrDefault.flatMap { $0.viaICloud ? nil : [$0.macId] }
        return try await backend.withBackgroundLease(macIds: leaseIds, readiness: .todos, timeout: timeout) { snapshot in
            let target: TodoProjectTarget
            if let existing = explicitOrDefault {
                target = existing
            } else {
                // Cold first use with no cached projects yet: discover from online Macs.
                guard let discovered = await discoverFirstTodoProject(snapshot: snapshot) else {
                    throw IntentServiceError.noTodoProjectSelected
                }
                target = discovered
            }

            let route = try await resolveTodoRoute(for: target, snapshot: snapshot)
            let list: ProjectTodos
            do {
                list = try await backend.todoList(macId: route.macId, projectId: route.projectId)
            } catch BackendError.macOffline, BackendError.unknownMac {
                throw IntentServiceError.deviceOffline(route.macName)
            } catch BackendError.timedOut {
                throw IntentServiceError.timedOut
            } catch BackendError.rejected("unsupported") {
                throw IntentServiceError.deviceUnsupported(route.macName)
            } catch {
                throw IntentServiceError.backendFailure(error.localizedDescription)
            }

            guard list.found else {
                throw IntentServiceError.todoProjectGone(target.viaICloud ? nil : route.macName)
            }
            let resolvedProject = TodoProjectTarget(
                macId: route.macId, macName: route.macName, projectId: route.projectId,
                projectName: list.name.isEmpty ? target.projectName : list.name,
                projectHint: target.projectHint, icloudRepo: target.icloudRepo
            )
            var items = list.pending.map { TodoItemSnapshot(project: resolvedProject, pending: $0) }
            if includeCompleted {
                items.append(contentsOf: list.history.map { TodoItemSnapshot(project: resolvedProject, done: $0) })
            }
            return ProjectTodosResult(project: resolvedProject, items: items, pendingTotal: list.pendingTotal)
        }
    }

    /// Resolves multiple `TodoItemSnapshot` entities in a single background command lease so
    /// Shortcuts entity lookups never bounce MQTT/Direct connections per project.
    public func todoItems(
        identifiers: [String], timeout: TimeInterval = 10
    ) async -> [TodoItemSnapshot] {
        var byProject: [String: Set<String>] = [:]
        var orderedProjects: [String] = []
        for identifier in identifiers {
            guard let range = identifier.range(of: "::", options: .backwards) else { continue }
            let projectKey = String(identifier[..<range.lowerBound])
            let todoId = String(identifier[range.upperBound...])
            if byProject[projectKey] == nil { orderedProjects.append(projectKey) }
            byProject[projectKey, default: []].insert(todoId)
        }
        guard !orderedProjects.isEmpty else { return [] }

        let resolved: [TodoItemSnapshot]? = try? await backend.withBackgroundLease(
            macIds: nil, readiness: .todos, timeout: timeout
        ) { snapshot in
            var cachedById = Dictionary(
                store.cachedTodoProjects().map { ($0.id, $0) },
                uniquingKeysWith: { first, _ in first }
            )
            if orderedProjects.contains(where: { cachedById[$0] == nil }) {
                for mac in snapshot.state.macs where snapshot.readyMacIds.contains(mac.id) && mac.caps.todos {
                    if let reply = try? await backend.todoProjects(macId: mac.id) {
                        if let mode = TodoMode(rawValue: reply.mode) {
                            preferences.saveTodoMode(mode, for: mac.id)
                            if mode == .icloud { preferences.setLastICloudMacId(mac.id) }
                        }
                        store.mergeTodoProjects(reply, macId: mac.id, macName: mac.name, now: clock.now())
                    }
                }
                cachedById = Dictionary(
                    store.cachedTodoProjects().map { ($0.id, $0) },
                    uniquingKeysWith: { first, _ in first }
                )
            }

            var items: [TodoItemSnapshot] = []
            for projectKey in orderedProjects {
                guard let cached = cachedById[projectKey], let wantedTodoIds = byProject[projectKey] else { continue }
                let target = TodoProjectTarget(cached: cached)
                guard let route = try? await resolveTodoRoute(for: target, snapshot: snapshot),
                      let list = try? await backend.todoList(macId: route.macId, projectId: route.projectId),
                      list.found
                else { continue }
                let resolvedProject = TodoProjectTarget(
                    macId: route.macId, macName: route.macName, projectId: route.projectId,
                    projectName: list.name.isEmpty ? target.projectName : list.name,
                    projectHint: target.projectHint, icloudRepo: target.icloudRepo
                )
                for item in list.pending where wantedTodoIds.contains(item.id) {
                    items.append(TodoItemSnapshot(project: resolvedProject, pending: item))
                }
                for item in list.history where wantedTodoIds.contains(item.id) {
                    items.append(TodoItemSnapshot(project: resolvedProject, done: item))
                }
            }
            return items
        }
        return resolved ?? []
    }

    /// Marks a todo complete via idempotent `clientMsgId`; fails cleanly when unreachable.
    public func completeTodo(
        project: TodoProjectTarget,
        todoId: String,
        clientMsgId: String? = nil,
        timeout: TimeInterval = 13
    ) async throws -> CompleteTodoOutcome {
        let leaseIds: Set<String>? = project.viaICloud ? nil : [project.macId]
        return try await backend.withBackgroundLease(macIds: leaseIds, readiness: .todos, timeout: timeout) { snapshot in
            let route = try await resolveTodoRoute(for: project, snapshot: snapshot)
            let msgId = clientMsgId ?? UUID().uuidString
            let operation = TodoMutation.complete(id: todoId)
                .operation(clientMsgId: msgId, projectId: route.projectId)
            let ack = try await applyTodoIdempotent(macId: route.macId, macName: route.macName, operation: operation)
            switch ack.status {
            case "ok":
                return .completed
            case "notFound":
                return .alreadyHandled
            case "rejected":
                throw IntentServiceError.todoRefused(ack.reason ?? "")
            default:
                throw IntentServiceError.todoSaveFailed
            }
        }
    }

    // MARK: routing & idempotency helpers

    private struct ResolvedTodoRoute {
        var macId: String
        var macName: String
        var projectId: String
    }

    private func resolveWriteTarget(explicit: TodoProjectTarget?) throws -> TodoProjectTarget {
        if let explicit { return explicit }
        if let remembered = preferences.quickTodoTarget() {
            return TodoProjectTarget(quickTarget: remembered)
        }
        throw IntentServiceError.noTodoProjectSelected
    }

    private func resolveTodoRoute(
        for target: TodoProjectTarget, snapshot: BackgroundLeaseSnapshot
    ) async throws -> ResolvedTodoRoute {
        let macs = snapshot.state.macs
        func macName(_ id: String) -> String { macs.first { $0.id == id }?.name ?? target.macName }

        guard let repo = target.icloudRepo else {
            guard let mac = macs.first(where: { $0.id == target.macId }) else {
                throw IntentServiceError.deviceNotFound(target.macName)
            }
            guard snapshot.readyMacIds.contains(mac.id) && mac.link == .online else {
                throw IntentServiceError.deviceOffline(mac.name)
            }
            guard mac.caps.todos else {
                throw IntentServiceError.deviceUnsupported(mac.name)
            }
            return ResolvedTodoRoute(macId: mac.id, macName: mac.name, projectId: target.projectId)
        }

        let modes = preferences.todoModes()
        let candidates = TodoSources.icloudCandidates(
            macs: macs.filter { snapshot.readyMacIds.contains($0.id) },
            modes: modes,
            lastUsed: target.macId,
            failed: []
        )
        if candidates.contains(target.macId) && !target.projectId.isEmpty {
            return ResolvedTodoRoute(macId: target.macId, macName: macName(target.macId), projectId: target.projectId)
        }
        for id in candidates {
            guard let reply = try? await backend.todoProjects(macId: id) else { continue }
            if let mode = TodoMode(rawValue: reply.mode) {
                preferences.saveTodoMode(mode, for: id)
            }
            store.mergeTodoProjects(reply, macId: id, macName: macName(id), now: clock.now())
            guard TodoMode(rawValue: reply.mode) == .icloud,
                  let row = reply.projects.first(where: { $0.repo == repo })
            else { continue }
            preferences.setLastICloudMacId(id)
            return ResolvedTodoRoute(macId: id, macName: macName(id), projectId: row.id)
        }
        throw IntentServiceError.icloudUnreachable
    }

    private func discoverFirstTodoProject(snapshot: BackgroundLeaseSnapshot) async -> TodoProjectTarget? {
        for mac in snapshot.state.macs where snapshot.readyMacIds.contains(mac.id) && mac.caps.todos {
            if let reply = try? await backend.todoProjects(macId: mac.id) {
                if let mode = TodoMode(rawValue: reply.mode) {
                    preferences.saveTodoMode(mode, for: mac.id)
                }
                store.mergeTodoProjects(reply, macId: mac.id, macName: mac.name, now: clock.now())
            }
        }
        return store.cachedTodoProjects().first.map(TodoProjectTarget.init(cached:))
    }

    private func applyTodoIdempotent(
        macId: String, macName: String, operation: TodoOperation
    ) async throws -> TodoAck {
        var lastError: Error?
        // Retry once on timeout under the exact same `clientMsgId` so the Mac replays idempotently.
        for _ in 0..<2 {
            do {
                return try await backend.todoApply(macId: macId, operation: operation)
            } catch BackendError.timedOut {
                lastError = BackendError.timedOut
            } catch {
                lastError = error
                break
            }
        }
        switch lastError as? BackendError {
        case .timedOut?:
            throw IntentServiceError.timedOut
        case .macOffline?, .unknownMac?:
            throw IntentServiceError.deviceOffline(macName)
        case .rejected("unsupported")?:
            throw IntentServiceError.deviceUnsupported(macName)
        case .rejected(let reason)?, .unavailable(let reason)?, .invalid(let reason)?:
            throw IntentServiceError.todoRefused(reason)
        default:
            throw IntentServiceError.todoSaveFailed
        }
    }
}
