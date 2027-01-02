import Foundation
import AHProtocol
import AHStore

// Todos of the Macs (docs/specs/ios-todos.md §7): a Mac's projects, the todos of a project, writes to
// them, and the nudge that tells the screen something changed.
//
// Each wire request has one reply, routed by key. Concurrent readers of a project's list share
// the request until the reply arrives. The engine keeps no list cache.

/// The answer a request to a Mac waits for. The mailboxes (`todoBoxes`) began as the todo screen's and now hold
/// every request-and-one-answer read of a Mac (a session's history too): one place that fails them all when the
/// link drops, the Mac goes away or the pairing is removed.
enum TodoReply: Sendable {
    case projects(TodoProjects)
    case list(ProjectTodos)
    case ack(TodoAck)
    case history(SessionHistory)
    case exchange(HistoryExchange)
    case attachmentLink(AssetLink)
    case detail(TodoDetail)
    case sessionEdit(SessionEditResult)
}

extension PhoneEngine {
    static let todoReadTimeout: TimeInterval = 10
    static let todoWriteTimeout: TimeInterval = 20

    static func todoProjectsKey(_ macId: String) -> String { "p|" + macId }
    static func todoListKey(_ macId: String, _ projectId: String) -> String { "l|" + macId + "|" + projectId }
    static func todoAckKey(_ clientMsgId: String) -> String { "a|" + clientMsgId }
    static func todoDetailKey(_ macId: String, _ todoId: String) -> String { "g|" + macId + "|" + todoId }

    // MARK: answers

    func onTodoProjects(_ macId: String, _ message: TodoProjects) {
        deliverTodo(.projects(message), key: Self.todoProjectsKey(macId), from: macId)
    }

    func onTodoList(_ macId: String, _ message: ProjectTodos) {
        deliverTodo(.list(message), key: Self.todoListKey(macId, message.id), from: macId)
    }

    func onTodoAck(_ macId: String, _ message: TodoAck) {
        deliverTodo(.ack(message), key: Self.todoAckKey(message.clientMsgId), from: macId)
    }

    func onTodoDetail(_ macId: String, _ message: TodoDetail) {
        deliverTodo(.detail(message), key: Self.todoDetailKey(macId, message.todoId), from: macId)
    }

    /// An answer nobody waits for any more (the request timed out) is dropped.
    func deliverTodo(_ reply: TodoReply, key: String, from macId: String) {
        guard todoBoxes[key]?.owner == macId else { return }
        todoBoxes[key]?.deliver(reply)
    }

    func onTodoChanged(_ macId: String, _ message: TodoChanged) {
        guard wantedTodoWatches.contains(macId) else { return }
        emit(.todoChanged(macId: macId, rev: message.rev))
    }

    // MARK: requests

    public func todoProjects(macId: String) async throws -> TodoProjects {
        let reply = try await todoRequest(
            TodoProjectsGet(), macId: macId, key: Self.todoProjectsKey(macId), timeout: Self.todoReadTimeout
        )
        guard case .projects(let projects) = reply else { throw BackendError.invalid("reply") }
        let macName = macs[macId]?.record.displayName ?? ""
        store.saveTodoProjectSnapshot(projects, macId: macId, macName: macName, now: clock.now())
        return projects
    }

    public func todoList(macId: String, projectId: String) async throws -> ProjectTodos {
        let key = Self.todoListKey(macId, projectId)
        let reader = UUID()
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                if todoListReaders[key] == nil {
                    Task { await readTodoList(macId: macId, projectId: projectId, key: key) }
                }
                todoListReaders[key, default: [:]][reader] = continuation
            }
        } onCancel: {
            Task { await self.cancelTodoListReader(reader, key: key) }
        }
    }

    private func cancelTodoListReader(_ reader: UUID, key: String) {
        // The reply has no request ID. Keep the read until it ends, even if another page takes over.
        todoListReaders[key]?.removeValue(forKey: reader)?.resume(throwing: BackendError.cancelled)
    }

    private func readTodoList(macId: String, projectId: String, key: String) async {
        let result: Result<ProjectTodos, Error>
        do {
            let reply = try await todoRequest(
                TodoListGet(id: projectId), macId: macId, key: key, timeout: Self.todoReadTimeout
            )
            guard case .list(let list) = reply else { throw BackendError.invalid("reply") }
            result = .success(list)
        } catch {
            result = .failure(error)
        }
        todoListReaders.removeValue(forKey: key)?.values.forEach { $0.resume(with: result) }
    }

    /// One todo by its id alone, with its thread: what a link in a message names (docs/specs/todo-collaboration.md 6.3).
    /// A todo the Mac does not have is an answer (`found == false`), not an error. Only a Mac that announced
    /// `Caps.messageRefs` can be asked; the others throw `.rejected("unsupported")`.
    public func todoDetail(macId: String, todoId: String) async throws -> TodoDetail {
        let reply = try await todoRequest(
            TodoGet(todoId: todoId), macId: macId, key: Self.todoDetailKey(macId, todoId), timeout: Self.todoReadTimeout,
            supported: { $0.messageRefs }
        )
        guard case .detail(let detail) = reply else { throw BackendError.invalid("reply") }
        return detail
    }

    /// Sends a write and waits for the Mac's verdict. A refusal is an answer, not an error: it comes back as
    /// a `TodoAck` with the project's current list. Only the lack of an answer throws; the write may then
    /// have happened, and sending the same `operation` again (same `clientMsgId`) is safe.
    public func todoApply(macId: String, operation: TodoOperation) async throws -> TodoAck {
        let reply = try await todoRequest(
            operation, macId: macId, key: Self.todoAckKey(operation.clientMsgId), timeout: Self.todoWriteTimeout
        )
        guard case .ack(let ack) = reply else { throw BackendError.invalid("reply") }
        return ack
    }

    /// Asks the Mac to say when its todos change (`todo.changed`), until switched off. The wish survives
    /// reconnects: the Mac forgets subscriptions with the connection, so it is repeated after every handshake.
    public func todoWatch(macId: String, on: Bool) async {
        if on { wantedTodoWatches.insert(macId) } else { wantedTodoWatches.remove(macId) }
        guard macs[macId]?.sync == .synced, macs[macId]?.caps?.todos == true else { return }
        await send(TodoWatch(on: on), to: macId)
    }

    /// After a handshake: subscribe again where the screen still wants it.
    func reopenTodoWatch(_ macId: String) async {
        guard wantedTodoWatches.contains(macId), macs[macId]?.caps?.todos == true else { return }
        await send(TodoWatch(on: true), to: macId)
    }

    /// Sends `message` and waits for the one answer routed to `key`. `supported` says whether the Mac announced
    /// what the request needs (the todos by default).
    func todoRequest<M: WireMessage>(
        _ message: M, macId: String, key: String, timeout: TimeInterval, supported: (Caps) -> Bool = { $0.todos }
    ) async throws -> TodoReply {
        guard macs[macId]?.sync == .synced else { throw BackendError.macOffline }
        guard let caps = macs[macId]?.caps, supported(caps) else { throw BackendError.rejected("unsupported") }
        guard todoBoxes[key] == nil else { throw BackendError.unavailable("busy") }
        todoBoxes[key] = ReplyMailbox(owner: macId)
        defer {
            todoBoxes[key] = nil
            cancelTimer("todo." + key)
        }
        guard await send(message, to: macId) else { throw BackendError.macOffline }
        return try await nextTodoReply(key, timeout: timeout)
    }

    private func nextTodoReply(_ key: String, timeout: TimeInterval) async throws -> TodoReply {
        if let queued = todoBoxes[key]?.popReply() { return queued }
        after("todo." + key, timeout) { engine in await engine.failTodoWait(key, with: BackendError.timedOut) }
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (cont: CheckedContinuation<TodoReply, Error>) in
                if todoBoxes[key] != nil {
                    todoBoxes[key]?.waiter = cont
                } else {
                    cont.resume(throwing: BackendError.cancelled)
                }
            }
        } onCancel: {
            Task { await self.failTodoWait(key, with: BackendError.cancelled) }
        }
    }

    func failTodoWait(_ key: String, with error: BackendError) {
        todoBoxes[key]?.fail(error)
    }

    /// The Mac (or the connection) went away: whoever waits for it is told (all Macs when `macId` is `nil`).
    func failTodos(for macId: String?, with error: BackendError) {
        for (key, box) in todoBoxes where macId == nil || box.owner == macId {
            todoBoxes[key]?.fail(error)
        }
    }
}
