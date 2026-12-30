import Foundation
import AHProtocol
import AHStore

// Headless Todo intents reusing QuickTodoComposer's remembered target defaults, TodoSources/TodoRows
// projection rules, iCloud multi-Mac failover semantics, and clientMsgId idempotency (never queuing
// offline writes).

/// Target project reference carried by `TodoProjectEntity` and `TodoItemEntity`.
public struct TodoProjectTarget: Sendable, Equatable, Hashable {
    public var macId: String
    public var macName: String
    public var projectId: String
    public var projectName: String
    public var projectHint: String?
    public var icloudRepo: String?

    public var viaICloud: Bool { icloudRepo != nil }

    public static func icloudKey(repo: String) -> String { "icloud|" + repo }
    public static func macKey(macId: String, projectId: String) -> String { "mac|" + macId + "|" + projectId }

    public var entityId: String {
        icloudRepo.map(Self.icloudKey) ?? Self.macKey(macId: macId, projectId: projectId)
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

    public init(listed: TodoListedProject, source: TodoSource) {
        let normalizedRepo: String?
        if source == .icloud && !listed.isOnlyOnItsMac,
           let trimmed = listed.repo?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty {
            normalizedRepo = trimmed
        } else {
            normalizedRepo = nil
        }
        self.init(
            macId: listed.macId, macName: listed.macName, projectId: listed.id,
            projectName: listed.name, projectHint: listed.hint, icloudRepo: normalizedRepo
        )
    }
}

/// One projected Todo project row derived from per-Mac cached `TodoProjects` snapshots via `TodoRows`.
public struct ProjectedTodoProject: Identifiable, Sendable, Equatable, Hashable {
    public var target: TodoProjectTarget
    public var pending: UInt64
    public var history: UInt64
    public var scope: String
    public var section: String
    public var macs: [String]
    public var isOnlyOnItsMac: Bool

    public var id: String { target.entityId }

    public init(
        target: TodoProjectTarget, pending: UInt64 = 0, history: UInt64 = 0,
        scope: String = "local", section: String = "withTodos", macs: [String] = [], isOnlyOnItsMac: Bool = false
    ) {
        self.target = target
        self.pending = pending
        self.history = history
        self.scope = scope
        self.section = section
        self.macs = macs
        self.isOnlyOnItsMac = isOnlyOnItsMac
    }

    public init(listed: TodoListedProject, source: TodoSource) {
        self.init(
            target: TodoProjectTarget(listed: listed, source: source),
            pending: listed.pending,
            history: listed.row.history,
            scope: listed.scope,
            section: listed.row.section,
            macs: listed.row.macs,
            isOnlyOnItsMac: listed.isOnlyOnItsMac
        )
    }
}

/// One grouped section of projected Todo projects for sectioned Shortcuts pickers.
public struct ProjectedTodoSection: Identifiable, Sendable, Equatable {
    public enum Kind: Sendable, Equatable, Hashable {
        case defaultProject
        case withTodos(macName: String?)
        case synced
        case recent(macName: String?)
        case localOnly(macId: String, macName: String)
        case empty
    }

    public var id: String
    public var kind: Kind
    public var items: [ProjectedTodoProject]

    public init(id: String, kind: Kind, items: [ProjectedTodoProject]) {
        self.id = id
        self.kind = kind
        self.items = items
    }
}

/// Outcome of resolving an explicit or remembered Todo project target.
public enum TodoTargetResolution: Sendable, Equatable {
    case resolved(TodoProjectTarget)
    case needsSelection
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
    /// Active claim agent on a pending todo (`nil` for completed items).
    public var claimedBy: String?
    /// Agent that completed a finished todo (`nil` for pending items).
    public var doneBy: String?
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
        self.doneBy = nil
        self.reminderOnly = item.reminderOnly
    }

    public init(project: TodoProjectTarget, done item: TodoDoneItem) {
        self.id = Self.entityId(projectEntityId: project.entityId, todoId: item.id)
        self.todoId = item.id
        self.text = item.text
        self.project = project
        self.isCompleted = true
        self.claimedBy = nil
        self.doneBy = item.doneBy
        self.reminderOnly = false
    }
}

public struct ProjectTodosResult: Sendable, Equatable {
    public var project: TodoProjectTarget
    public var items: [TodoItemSnapshot]
    public var pendingTotal: UInt64
    public var historyTotal: UInt64
    public var returnedPendingCount: Int
    public var returnedCompletedCount: Int

    public init(
        project: TodoProjectTarget, items: [TodoItemSnapshot],
        pendingTotal: UInt64, historyTotal: UInt64 = 0,
        returnedPendingCount: Int? = nil, returnedCompletedCount: Int? = nil
    ) {
        self.project = project
        self.items = items
        self.pendingTotal = pendingTotal
        self.historyTotal = historyTotal
        self.returnedPendingCount = returnedPendingCount ?? items.filter { !$0.isCompleted }.count
        self.returnedCompletedCount = returnedCompletedCount ?? items.filter(\.isCompleted).count
    }
}

public enum CompleteTodoOutcome: Sendable, Equatable {
    case completed
    case notOpen
}

extension IntentService {
    /// Whether any currently paired Mac has a locally cached `TodoProjects` snapshot.
    public func hasCachedTodoProjects() async -> Bool {
        let pairedIds = Set(await pairedDevices().map(\.id))
        guard !pairedIds.isEmpty else { return false }
        return store.todoProjectSnapshots().keys.contains { pairedIds.contains($0) }
    }

    /// Paired Macs that support Todos (`caps.todos == true`) and do not yet have any cached snapshot.
    public func missingTodoSnapshotMacIds() async -> [String] {
        let devices = await pairedDevices()
        let cachedIds = Set(store.todoProjectSnapshots().keys)
        return devices.filter { $0.caps.todos && !cachedIds.contains($0.id) }.map(\.id)
    }

    /// Flat list of all projected Todo projects across cached per-Mac snapshots (including empty
    /// projects and a valid remembered Quick Todo target).
    public func cachedProjectedTodoProjects() async -> [ProjectedTodoProject] {
        let context = await todoProjectionContext()
        let built = buildTodoProjection(context: context, query: "", includeEmpty: true)
        var out = built.orderedItems
        if let validDefault = validQuickTodoTarget(devices: context.devices) {
            let defaultId = TodoProjectTarget(quickTarget: validDefault).entityId
            let matchedExisting = built.byId[defaultId] != nil
                || (!validDefault.viaICloud && built.byMacProject[Self.macProjectLookupKey(validDefault.macId, validDefault.projectId)] != nil)
            if !matchedExisting && shouldSynthesizeDefault(validDefault, context: context) {
                out.insert(synthesizedProjectedProject(from: validDefault), at: 0)
            }
        }
        return out
    }

    /// Resolves specific `TodoProjectEntity` identifiers from local snapshots, supporting both
    /// canonical `icloud|<repo>` / `mac|<macId>|<projectId>` keys and Mac-scoped IDs for projects
    /// on a syncing Mac (e.g. chosen via `.mac(macId)` on a single Mac).
    public func resolveCachedTodoProjects(identifiers: [String]) async -> [ProjectedTodoProject] {
        guard !identifiers.isEmpty else { return [] }
        let context = await todoProjectionContext()
        let built = buildTodoProjection(context: context, query: "", includeEmpty: true)
        let validDefault = validQuickTodoTarget(devices: context.devices)
        let synthesizedDefault: ProjectedTodoProject? = validDefault.flatMap { target in
            shouldSynthesizeDefault(target, context: context) ? synthesizedProjectedProject(from: target) : nil
        }

        return identifiers.compactMap { identifier in
            if let hit = built.byId[identifier] { return hit }
            if let (macId, projectId) = Self.splitLocalProjectKey(identifier) {
                if let hit = built.byMacProject[Self.macProjectLookupKey(macId, projectId)] {
                    var macScoped = hit
                    macScoped.target.icloudRepo = nil
                    return macScoped
                }
                if let snap = context.snapshots[macId],
                   let row = snap.projects.projects.first(where: { $0.id == projectId }) {
                    let macName = context.macStates.first(where: { $0.id == macId })?.name ?? snap.macName
                    let target = TodoProjectTarget(
                        macId: macId, macName: macName, projectId: row.id,
                        projectName: row.name, projectHint: row.hint, icloudRepo: nil
                    )
                    return ProjectedTodoProject(
                        target: target, pending: row.pending, history: row.history,
                        scope: row.scope, section: row.section, macs: row.macs,
                        isOnlyOnItsMac: row.scope == "localOnly" || row.scope == "local"
                    )
                }
            }
            if let synthesizedDefault, synthesizedDefault.id == identifier {
                return synthesizedDefault
            }
            return nil
        }
    }

    /// Sectioned Todo project projection derived from per-Mac cached `TodoProjects` snapshots via
    /// `TodoSources` and `TodoRows` without touching `lastICloudMacId` or mutating ranking.
    /// - Initial suggestions (`query` empty): hides the collapsed `.empty` section unless empty
    ///   projects are the only available destinations, and surfaces a valid remembered Quick Todo
    ///   target once at the top under `.defaultProject`.
    /// - Search (`query` non-empty): matches via `TodoRows.matches` and reveals matching `.empty` rows.
    public func projectedTodoSections(query: String = "") async -> [ProjectedTodoSection] {
        let context = await todoProjectionContext()
        let trimmedQuery = query.trimmingCharacters(in: .whitespacesAndNewlines)
        let searching = !trimmedQuery.isEmpty

        let built = buildTodoProjection(context: context, query: trimmedQuery, includeEmpty: searching)
        let defaultMatch = resolveDefaultMatch(context: context, built: built, query: trimmedQuery)

        var sections: [ProjectedTodoSection]
        if let excludeId = defaultMatch?.dedupeId {
            sections = built.sections.compactMap { section in
                let remaining = section.items.filter { $0.id != excludeId }
                guard !remaining.isEmpty else { return nil }
                return ProjectedTodoSection(id: section.id, kind: section.kind, items: remaining)
            }
        } else {
            sections = built.sections
        }

        // When not searching and no non-empty destinations (including Default Project) exist,
        // reveal the empty section so users are not shown a blank picker.
        if !searching && defaultMatch == nil && sections.isEmpty && !built.hiddenEmptyItems.isEmpty {
            sections = [ProjectedTodoSection(id: "empty", kind: .empty, items: built.hiddenEmptyItems)]
        }

        if let defaultItem = defaultMatch?.item {
            sections.insert(
                ProjectedTodoSection(id: "default", kind: .defaultProject, items: [defaultItem]),
                at: 0
            )
        }
        return sections
    }

    /// Refreshes per-Mac `TodoProjects` snapshots concurrently from reachable targeted Macs (`macIds == nil`
    /// targets all paired Macs) supporting `caps.todos`. Never mutates `lastICloudMacId`; `RemoteBackend.todoProjects`
    /// owns caching.
    @discardableResult
    public func refreshTodoProjects(macIds: Set<String>? = nil, timeout: TimeInterval = 10) async -> [ProjectedTodoProject] {
        let devices = await pairedDevices()
        guard !devices.isEmpty else { return [] }
        let pairedIds = Set(devices.map(\.id))
        let scopedLease: Set<String>?
        if let macIds {
            let valid = macIds.intersection(pairedIds)
            guard !valid.isEmpty else { return await cachedProjectedTodoProjects() }
            scopedLease = valid
        } else {
            scopedLease = nil
        }
        let _: Void? = try? await backend.withBackgroundLease(
            macIds: scopedLease, readiness: .todos, timeout: timeout
        ) { snapshot in
            await fetchTodoProjectsConcurrently(snapshot: snapshot, scopedMacIds: scopedLease)
        }
        return await cachedProjectedTodoProjects()
    }

    /// Shared target resolver for `AddTodoIntent` and `GetTodosIntent`:
    /// unpaired devices -> explicit selection -> valid remembered `QuickTodoTarget` -> needs selection.
    /// Never falls back to an arbitrary cached project and never mutates the global Quick Todo default.
    public func resolveTodoTarget(explicit: TodoProjectTarget?) async throws -> TodoTargetResolution {
        let devices = await pairedDevices()
        guard !devices.isEmpty else { throw IntentServiceError.noPairedDevices }
        if let explicit { return .resolved(explicit) }
        if let remembered = validQuickTodoTarget(devices: devices) {
            return .resolved(TodoProjectTarget(quickTarget: remembered))
        }
        return .needsSelection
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

        let target: TodoProjectTarget
        if let project {
            target = project
        } else {
            guard case .resolved(let resolved) = try await resolveTodoTarget(explicit: nil) else {
                throw IntentServiceError.noTodoProjectSelected
            }
            target = resolved
        }
        let leaseIds: Set<String>? = target.viaICloud ? nil : [target.macId]

        return try await backend.withBackgroundLease(macIds: leaseIds, readiness: .todos, timeout: timeout) { snapshot in
            let route = try await resolveTodoRoute(for: target, snapshot: snapshot, recordPreferredICloudMac: true)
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
                clearQuickTodoTargetIfMatching(target)
                throw IntentServiceError.todoProjectGone(target.viaICloud ? nil : route.macName)
            case "rejected":
                throw IntentServiceError.todoRefused(ack.reason ?? "")
            default:
                throw IntentServiceError.todoSaveFailed
            }
        }
    }

    /// Reads pending (and optionally recently completed) todos for a project.
    /// Pass `recordPreferredICloudMac: false` for passive picker browsing so opening a picker never
    /// changes the user's preferred iCloud serving Mac.
    public func getTodos(
        project: TodoProjectTarget? = nil,
        includeCompleted: Bool = false,
        recordPreferredICloudMac: Bool = true,
        timeout: TimeInterval = 13
    ) async throws -> ProjectTodosResult {
        let target: TodoProjectTarget
        if let project {
            target = project
        } else {
            guard case .resolved(let resolved) = try await resolveTodoTarget(explicit: nil) else {
                throw IntentServiceError.noTodoProjectSelected
            }
            target = resolved
        }

        let leaseIds: Set<String>? = target.viaICloud ? nil : [target.macId]
        return try await backend.withBackgroundLease(macIds: leaseIds, readiness: .todos, timeout: timeout) { snapshot in
            let route = try await resolveTodoRoute(
                for: target, snapshot: snapshot, recordPreferredICloudMac: recordPreferredICloudMac
            )
            let list: ProjectTodos
            do {
                list = try await backend.todoList(macId: route.macId, projectId: route.projectId)
            } catch BackendError.macOffline, BackendError.unknownMac {
                throw IntentServiceError.deviceOffline(route.macName)
            } catch BackendError.timedOut {
                throw IntentServiceError.timedOut
            } catch BackendError.rejected("unsupported") {
                throw IntentServiceError.deviceUnsupported(route.macName)
            } catch let error as BackendError {
                throw Self.mapBackendError(error)
            } catch {
                throw IntentServiceError.backendFailure(error.localizedDescription)
            }

            guard list.found else {
                clearQuickTodoTargetIfMatching(target)
                throw IntentServiceError.todoProjectGone(target.viaICloud ? nil : route.macName)
            }
            let resolvedProject = Self.resolvedProjectTarget(target: target, route: route, listName: list.name)
            let pendingItems = list.pending.map { TodoItemSnapshot(project: resolvedProject, pending: $0) }
            let completedItems = includeCompleted ? list.history.map { TodoItemSnapshot(project: resolvedProject, done: $0) } : []
            return ProjectTodosResult(
                project: resolvedProject,
                items: pendingItems + completedItems,
                pendingTotal: list.pendingTotal,
                historyTotal: list.historyTotal,
                returnedPendingCount: pendingItems.count,
                returnedCompletedCount: completedItems.count
            )
        }
    }

    /// Resolves multiple `TodoItemSnapshot` entities in a single background command lease so
    /// Shortcuts entity lookups never bounce MQTT/Direct connections per project, scoping the lease
    /// strictly to encoded Mac(s) when every requested project is local.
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

        let initialResolved = await resolveCachedTodoProjects(identifiers: orderedProjects)
        var cachedById = Dictionary(initialResolved.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })

        // Scope lease to specific Macs when every requested project is a known local Mac project.
        var localLeaseMacs = Set<String>()
        var needsAllMacs = false
        for projectKey in orderedProjects {
            if let cached = cachedById[projectKey], !cached.target.viaICloud {
                localLeaseMacs.insert(cached.target.macId)
            } else if let (macId, _) = Self.splitLocalProjectKey(projectKey) {
                localLeaseMacs.insert(macId)
            } else {
                needsAllMacs = true
                break
            }
        }
        let leaseMacIds: Set<String>? = needsAllMacs || localLeaseMacs.isEmpty ? nil : localLeaseMacs

        let resolved: [TodoItemSnapshot]? = try? await backend.withBackgroundLease(
            macIds: leaseMacIds, readiness: .todos, timeout: timeout
        ) { snapshot in
            if orderedProjects.contains(where: { cachedById[$0] == nil }) {
                await fetchTodoProjectsConcurrently(snapshot: snapshot, scopedMacIds: leaseMacIds)
                let refreshed = await resolveCachedTodoProjects(identifiers: orderedProjects)
                cachedById = Dictionary(refreshed.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
            }

            var items: [TodoItemSnapshot] = []
            for projectKey in orderedProjects {
                guard let cached = cachedById[projectKey], let wantedTodoIds = byProject[projectKey] else { continue }
                let target = cached.target
                guard let route = try? await resolveTodoRoute(for: target, snapshot: snapshot, recordPreferredICloudMac: false),
                      let list = try? await backend.todoList(macId: route.macId, projectId: route.projectId),
                      list.found
                else { continue }
                let resolvedProject = Self.resolvedProjectTarget(target: target, route: route, listName: list.name)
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

    /// Marks a todo complete via idempotent `clientMsgId`; distinguishes missing project (`unknownProject`)
    /// from a todo item that is no longer open, and fails cleanly when unreachable.
    public func completeTodo(
        project: TodoProjectTarget,
        todoId: String,
        clientMsgId: String? = nil,
        timeout: TimeInterval = 13
    ) async throws -> CompleteTodoOutcome {
        let leaseIds: Set<String>? = project.viaICloud ? nil : [project.macId]
        return try await backend.withBackgroundLease(macIds: leaseIds, readiness: .todos, timeout: timeout) { snapshot in
            let route = try await resolveTodoRoute(for: project, snapshot: snapshot, recordPreferredICloudMac: true)
            let msgId = clientMsgId ?? UUID().uuidString
            let operation = TodoMutation.complete(id: todoId)
                .operation(clientMsgId: msgId, projectId: route.projectId)
            let ack = try await applyTodoIdempotent(macId: route.macId, macName: route.macName, operation: operation)
            switch ack.status {
            case "ok":
                return .completed
            case "notFound":
                if ack.reason == "unknownProject" {
                    clearQuickTodoTargetIfMatching(project)
                    throw IntentServiceError.todoProjectGone(project.viaICloud ? nil : route.macName)
                }
                return .notOpen
            case "rejected":
                throw IntentServiceError.todoRefused(ack.reason ?? "")
            default:
                throw IntentServiceError.todoSaveFailed
            }
        }
    }

    // MARK: single-pass projection helpers

    private struct ProjectionSource {
        var kind: TodoSource
        var macName: String?
        var listed: [TodoListedProject]
    }

    private struct TodoProjectionContext {
        var devices: [PairedDeviceSnapshot]
        var macStates: [MacState]
        var snapshots: [String: CachedMacTodoProjects]
        var sources: [ProjectionSource]
        var icloudServingMacId: String?
    }

    private struct BuiltTodoProjection {
        var sections: [ProjectedTodoSection]
        var hiddenEmptyItems: [ProjectedTodoProject]
        var orderedItems: [ProjectedTodoProject]
        var byId: [String: ProjectedTodoProject]
        var byMacProject: [String: ProjectedTodoProject]
    }

    private struct DefaultMatch {
        var item: ProjectedTodoProject
        var dedupeId: String
    }

    private static func macProjectLookupKey(_ macId: String, _ projectId: String) -> String {
        macId + "|" + projectId
    }

    private func todoProjectionContext() async -> TodoProjectionContext {
        let devices = await pairedDevices()
        let liveMacs = await backend.currentState().macs
        let liveById = Dictionary(liveMacs.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        let pairedIds = Set(devices.map(\.id))

        let macStates: [MacState] = devices.map { device in
            if let live = liveById[device.id] { return live }
            return MacState(
                id: device.id, name: device.name, macName: device.macName, alias: nil,
                link: .macOffline, caps: device.caps, slot: nil, pairedAt: Date.distantPast,
                lastSeenAt: nil, pendingCount: 0, pushStatus: nil, isDirectMode: device.isDirectMode
            )
        }

        let snapshots = store.todoProjectSnapshots().filter { pairedIds.contains($0.key) }
        var effectiveModes = preferences.todoModes()
        for (macId, snap) in snapshots {
            if let mode = TodoMode(rawValue: snap.projects.mode) {
                effectiveModes[macId] = mode
            }
        }

        let icloudStates = macStates.filter { mac in
            guard let snap = snapshots[mac.id] else { return false }
            return TodoMode(rawValue: snap.projects.mode) == .icloud
        }
        let localStates = macStates.filter { mac in
            guard let snap = snapshots[mac.id] else { return false }
            return TodoMode(rawValue: snap.projects.mode) != .icloud
        }

        var sources: [ProjectionSource] = []
        var icloudServingMacId: String?
        if !icloudStates.isEmpty {
            let lastUsed = preferences.lastICloudMacId()
            // Prefer an online iCloud Mac with a cached snapshot; when offline, rank all cached iCloud Macs
            // deterministically using `TodoSources.icloudCandidates`.
            let onlineCandidates = TodoSources.icloudCandidates(
                macs: icloudStates, modes: effectiveModes, lastUsed: lastUsed
            )
            let servingId: String
            if let online = onlineCandidates.first {
                servingId = online
            } else {
                let offlineEligible = icloudStates.map { mac -> MacState in
                    var eligible = mac
                    eligible.link = .online
                    eligible.caps.todos = true
                    return eligible
                }
                servingId = TodoSources.icloudCandidates(
                    macs: offlineEligible, modes: effectiveModes, lastUsed: lastUsed
                ).first ?? icloudStates[0].id
            }
            icloudServingMacId = servingId
            if let servingSnap = snapshots[servingId] {
                var others: [String: TodoProjects] = [:]
                for mac in icloudStates where mac.id != servingId {
                    if let otherSnap = snapshots[mac.id] {
                        others[mac.id] = otherSnap.projects
                    }
                }
                let listed = TodoRows.listed(
                    servingSnap.projects, of: .icloud, servedBy: servingId, macs: macStates, others: others
                )
                sources.append(ProjectionSource(kind: .icloud, macName: nil, listed: listed))
            }
        }

        for mac in localStates {
            guard let snap = snapshots[mac.id] else { continue }
            let listed = TodoRows.listed(snap.projects, of: .mac(mac.id), servedBy: mac.id, macs: macStates, others: [:])
            sources.append(ProjectionSource(kind: .mac(mac.id), macName: mac.name, listed: listed))
        }

        return TodoProjectionContext(
            devices: devices, macStates: macStates, snapshots: snapshots,
            sources: sources, icloudServingMacId: icloudServingMacId
        )
    }

    /// Runs `TodoRows.sections` once per source to produce ordered sections, hidden empty rows,
    /// and lookup indices in a single pass.
    private func buildTodoProjection(
        context: TodoProjectionContext, query: String, includeEmpty: Bool
    ) -> BuiltTodoProjection {
        let multiSource = context.sources.count > 1
        var seenIds = Set<String>()
        var sections: [ProjectedTodoSection] = []
        var mergedEmpty: [ProjectedTodoProject] = []
        var orderedItems: [ProjectedTodoProject] = []
        var byId: [String: ProjectedTodoProject] = [:]
        var byMacProject: [String: ProjectedTodoProject] = [:]

        for source in context.sources {
            let todoSections = TodoRows.sections(
                listed: source.listed, source: source.kind, query: query, emptyExpanded: true
            )
            let localMacLabel = multiSource ? source.macName : nil
            for section in todoSections {
                var items: [ProjectedTodoProject] = []
                for listed in section.rows {
                    let projected = ProjectedTodoProject(listed: listed, source: source.kind)
                    guard seenIds.insert(projected.id).inserted else { continue }
                    items.append(projected)
                    orderedItems.append(projected)
                    byId[projected.id] = projected
                    byMacProject[Self.macProjectLookupKey(listed.macId, listed.id)] = projected
                }
                guard !items.isEmpty else { continue }
                switch section.kind {
                case .empty:
                    mergedEmpty.append(contentsOf: items)
                case .withTodos:
                    sections.append(ProjectedTodoSection(
                        id: source.kind.stored + "|withTodos", kind: .withTodos(macName: localMacLabel), items: items
                    ))
                case .synced:
                    sections.append(ProjectedTodoSection(id: "icloud|synced", kind: .synced, items: items))
                case .recent:
                    sections.append(ProjectedTodoSection(
                        id: source.kind.stored + "|recent", kind: .recent(macName: localMacLabel), items: items
                    ))
                case .localOnly:
                    let macId = section.macId ?? items[0].target.macId
                    let macName = context.macStates.first(where: { $0.id == macId })?.name ?? items[0].target.macName
                    sections.append(ProjectedTodoSection(
                        id: "localOnly|" + macId, kind: .localOnly(macId: macId, macName: macName), items: items
                    ))
                }
            }
        }

        let hiddenEmptyItems: [ProjectedTodoProject]
        if includeEmpty {
            if !mergedEmpty.isEmpty {
                sections.append(ProjectedTodoSection(id: "empty", kind: .empty, items: mergedEmpty))
            }
            hiddenEmptyItems = []
        } else {
            hiddenEmptyItems = mergedEmpty
        }

        return BuiltTodoProjection(
            sections: sections,
            hiddenEmptyItems: hiddenEmptyItems,
            orderedItems: orderedItems,
            byId: byId,
            byMacProject: byMacProject
        )
    }

    /// Mirrors `QuickTodoComposer.target` validity rules: a local target for an unpaired Mac counts as none;
    /// an iCloud target stays valid while any Mac is paired.
    private func validQuickTodoTarget(devices: [PairedDeviceSnapshot]) -> QuickTodoTarget? {
        guard var remembered = preferences.quickTodoTarget() else { return nil }
        if let device = devices.first(where: { $0.id == remembered.macId }) {
            remembered.macName = device.name
            return remembered
        }
        return remembered.viaICloud && !devices.isEmpty ? remembered : nil
    }

    private func resolveDefaultMatch(
        context: TodoProjectionContext, built: BuiltTodoProjection, query: String
    ) -> DefaultMatch? {
        guard let remembered = validQuickTodoTarget(devices: context.devices) else { return nil }
        let wantedId = TodoProjectTarget(quickTarget: remembered).entityId

        if let hit = built.byId[wantedId] {
            return DefaultMatch(item: hit, dedupeId: hit.id)
        }
        // Single syncing Mac where Quick Todo selected the synced project via `.mac(macId)`:
        // match by `(macId, projectId)` so the Default Project section still appears and deduplicates.
        if !remembered.viaICloud,
           let hit = built.byMacProject[Self.macProjectLookupKey(remembered.macId, remembered.projectId)] {
            return DefaultMatch(item: hit, dedupeId: hit.id)
        }

        // If its owning Mac/iCloud snapshot has not been cached yet (or was truncated), still surface the valid default.
        guard shouldSynthesizeDefault(remembered, context: context) else { return nil }
        let synthesized = synthesizedProjectedProject(from: remembered)
        if query.isEmpty {
            return DefaultMatch(item: synthesized, dedupeId: synthesized.id)
        }
        let row = TodoProjectRow(
            id: remembered.projectId, name: remembered.projectName, hint: remembered.projectHint,
            repo: remembered.icloudRepo, scope: remembered.viaICloud ? "synced" : "local"
        )
        let listed = TodoListedProject(macId: remembered.macId, macName: remembered.macName, row: row)
        return TodoRows.matches(listed, query: query) ? DefaultMatch(item: synthesized, dedupeId: synthesized.id) : nil
    }

    private func shouldSynthesizeDefault(_ target: QuickTodoTarget, context: TodoProjectionContext) -> Bool {
        if target.viaICloud {
            guard let servingId = context.icloudServingMacId, let snap = context.snapshots[servingId] else {
                return true
            }
            return snap.projects.truncated
        }
        guard let snap = context.snapshots[target.macId] else { return true }
        return snap.projects.truncated
    }

    private func synthesizedProjectedProject(from target: QuickTodoTarget) -> ProjectedTodoProject {
        ProjectedTodoProject(
            target: TodoProjectTarget(quickTarget: target),
            pending: 0,
            history: 0,
            scope: target.viaICloud ? "synced" : "local",
            section: target.viaICloud ? "synced" : "withTodos",
            macs: [],
            isOnlyOnItsMac: !target.viaICloud
        )
    }

    private func clearQuickTodoTargetIfMatching(_ target: TodoProjectTarget) {
        guard let remembered = preferences.quickTodoTarget() else { return }
        if TodoProjectTarget(quickTarget: remembered).entityId == target.entityId
            || (!remembered.viaICloud && remembered.macId == target.macId && remembered.projectId == target.projectId) {
            preferences.clearQuickTodoTarget()
        }
    }

    private func fetchTodoProjectsConcurrently(
        snapshot: BackgroundLeaseSnapshot, scopedMacIds: Set<String>? = nil
    ) async {
        let readyMacs = snapshot.state.macs.filter { mac in
            snapshot.readyMacIds.contains(mac.id)
                && mac.caps.todos
                && (scopedMacIds == nil || scopedMacIds!.contains(mac.id))
        }
        guard !readyMacs.isEmpty else { return }
        let backend = self.backend
        let fetched: [(String, TodoProjects)] = await withTaskGroup(of: (String, TodoProjects)?.self) { group in
            for mac in readyMacs {
                let macId = mac.id
                group.addTask {
                    guard let reply = try? await backend.todoProjects(macId: macId) else { return nil }
                    return (macId, reply)
                }
            }
            var results: [(String, TodoProjects)] = []
            for await entry in group {
                if let entry { results.append(entry) }
            }
            return results
        }
        for (macId, reply) in fetched {
            if let mode = TodoMode(rawValue: reply.mode) {
                preferences.saveTodoMode(mode, for: macId)
            }
        }
    }

    // MARK: routing & idempotency helpers

    private struct ResolvedTodoRoute {
        var macId: String
        var macName: String
        var projectId: String
    }

    private static func splitLocalProjectKey(_ key: String) -> (macId: String, projectId: String)? {
        guard key.hasPrefix("mac|") else { return nil }
        let rest = key.dropFirst(4)
        guard let sep = rest.firstIndex(of: "|") else { return nil }
        let macId = String(rest[..<sep])
        let projectId = String(rest[rest.index(after: sep)...])
        guard !macId.isEmpty, !projectId.isEmpty else { return nil }
        return (macId, projectId)
    }

    /// Preserves the repository-facing project name for iCloud targets so failover Macs with a
    /// different checkout basename do not replace the user-facing project name.
    private static func resolvedProjectTarget(
        target: TodoProjectTarget, route: ResolvedTodoRoute, listName: String
    ) -> TodoProjectTarget {
        let name: String
        if target.viaICloud && !target.projectName.isEmpty {
            name = target.projectName
        } else {
            name = listName.isEmpty ? target.projectName : listName
        }
        return TodoProjectTarget(
            macId: route.macId, macName: route.macName, projectId: route.projectId,
            projectName: name, projectHint: target.projectHint, icloudRepo: target.icloudRepo
        )
    }

    private func resolveTodoRoute(
        for target: TodoProjectTarget,
        snapshot: BackgroundLeaseSnapshot,
        recordPreferredICloudMac: Bool
    ) async throws -> ResolvedTodoRoute {
        let macs = snapshot.state.macs
        guard !macs.isEmpty else { throw IntentServiceError.noPairedDevices }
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
            if recordPreferredICloudMac {
                preferences.setLastICloudMacId(target.macId)
            }
            return ResolvedTodoRoute(macId: target.macId, macName: macName(target.macId), projectId: target.projectId)
        }
        for id in candidates {
            guard let reply = try? await backend.todoProjects(macId: id) else { continue }
            if let mode = TodoMode(rawValue: reply.mode) {
                preferences.saveTodoMode(mode, for: id)
            }
            guard TodoMode(rawValue: reply.mode) == .icloud,
                  let row = reply.projects.first(where: { $0.repo == repo })
            else { continue }
            if recordPreferredICloudMac {
                preferences.setLastICloudMacId(id)
            }
            return ResolvedTodoRoute(macId: id, macName: macName(id), projectId: row.id)
        }
        throw IntentServiceError.icloudUnreachable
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
