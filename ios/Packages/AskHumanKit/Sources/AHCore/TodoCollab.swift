import Foundation
import Observation
import AHProtocol

// Todos as a place Agents and the person work together (docs/specs/todo-collaboration.md): who is on a todo, what
// waits for the person, the thread of notes and questions, and the links messages hold to a todo. The Macs own all of
// it; this only shows what they said and carries the few things the person writes.

// MARK: standing

/// How a todo stands, in the words of `RefView.state` and `TodoDetail.state`.
public enum TodoStanding: String, Sendable, Equatable {
    case pending, claimed, waiting, done, gone
    /// A word a newer Mac made up: shown as no state at all.
    case unknown

    public init(wire: String) { self = TodoStanding(rawValue: wire) ?? .unknown }
}

/// What the phone knows about the todos a message links to: which Mac told it, and how each linked todo stood when it
/// did. Built from a request's or an exchange's `refs`.
public struct TodoRefs: Equatable, Sendable {
    /// The Mac to ask for a todo the person opens (the one the message came from).
    public var macId: String
    public private(set) var standings: [String: TodoStanding]

    public init(macId: String, refs: [RefView]) {
        self.macId = macId
        var standings: [String: TodoStanding] = [:]
        for ref in refs where ref.kind == "todo" {
            standings[ref.id] = TodoStanding(wire: ref.state)
        }
        self.standings = standings
    }

    public var isEmpty: Bool { standings.isEmpty }

    /// The state words by todo id, as the web page takes them (`AH.render` option `todoRefs`). A todo whose state the
    /// phone cannot read is left out: its chip has no state.
    public var words: [String: String] {
        standings.compactMapValues { $0 == .unknown ? nil : $0.rawValue }
    }
}

// MARK: rows

/// What a todo of a project's list says about who is on it (docs/specs/todo-collaboration.md D3, D17): the one thing the
/// row's tag shows. A question that waits for the person comes before a claim, as on the Mac.
public enum TodoRowStatus: Equatable, Sendable {
    case plain
    /// A reminder for the person: no Agent claims or completes it.
    case reminder
    /// A question on its thread waits for the person's answer; `by` is the Agent working on it, when one is.
    case waiting(by: String?)
    /// An Agent works on it.
    case working(by: String)
}

extension TodoItem {
    public var status: TodoRowStatus {
        if waiting { return .waiting(by: claimedBy) }
        if let claimedBy { return .working(by: claimedBy) }
        if reminderOnly { return .reminder }
        return .plain
    }

    /// The row has something to say besides the todo's text: a tag, a thread. What the detail page is for.
    public var hasCollaboration: Bool { status != .plain || thread > 0 }
}

// MARK: one todo

/// What became of a note the person wrote.
public enum TodoNoteResult: Equatable, Sendable {
    /// The Mac has it on the thread.
    case sent
    /// Not sent: the text cannot be a note.
    case refused(TodoTextError)
    /// Sent, but the Mac did not take it (or did not answer): the page says why; the text is still the person's to resend.
    case failed
}

/// The page of one todo (docs/specs/todo-collaboration.md D5-D7): its state, who is on it, its thread of notes and
/// questions, and the few things the person can do there: write a note, take the claim away from an Agent, turn "remind
/// me only" on or off. The Mac it asks is the one the person's link or list came from.
///
/// Like `TodosStore`, it shows what the Mac last said; a write is sent, and the page is asked for again when it was
/// answered. Nothing is kept: the todo lives on the Mac.
@MainActor
@Observable
public final class TodoDetailStore {
    public enum Phase: Equatable, Sendable {
        case loading
        case loaded
        case failed(TodoFailure)
    }

    public let macId: String
    public let todoId: String
    public private(set) var detail: TodoDetail?
    public private(set) var phase = Phase.loading
    /// A write waits for the Mac's answer.
    public private(set) var writing = false
    public private(set) var lastSentNoteID: String?
    public private(set) var notice: TodoNoticeItem?

    @ObservationIgnored private let backend: RemoteBackend
    @ObservationIgnored private var noticeSerial = 0
    @ObservationIgnored private var readTask: Task<Void, Never>?

    public init(backend: RemoteBackend, macId: String, todoId: String) {
        self.backend = backend
        self.macId = macId
        self.todoId = todoId
    }

    // MARK: derived

    /// The page has a todo to show (the Mac has it).
    public var found: Bool { detail?.found == true }

    /// Whether the thread takes a note: not on a todo that is finished or not on the Mac.
    public var acceptsNotes: Bool {
        guard let detail, detail.found else { return false }
        return detail.state != "done" && detail.state != "gone"
    }

    /// The Agent working on the todo that the person may take it away from.
    public var releasable: String? {
        guard let detail, detail.found, detail.state != "done" else { return nil }
        return detail.claimedBy
    }

    /// Whether "remind me only" can be turned on or off: only for a todo still in the queue.
    public var remindable: Bool { acceptsNotes }

    /// The thread's entries the phone can show, oldest first: a kind it does not know is skipped.
    public var entries: [TodoThreadEntry] {
        (detail?.thread ?? []).filter { $0.kind == "note" || $0.kind == "question" }
    }

    /// How many entries of the thread the Mac left out because they did not fit one message (the oldest ones).
    public var leftOut: Int {
        guard let detail else { return 0 }
        return max(0, Int(detail.threadTotal) - detail.thread.count)
    }

    // MARK: reading

    /// Asks the Mac for the todo. The first call shows a loading state; later ones keep what is on screen until the
    /// answer comes, and a failure then is only a notice.
    public func load() async {
        await enqueueLoad().value
    }

    // The engine has one reply mailbox per todo. Queue pushes behind any pull or post-write read.
    @discardableResult
    func enqueueLoad() -> Task<Void, Never> {
        let task = Task { [readTask] in
            await readTask?.value
            await fetch()
        }
        readTask = task
        return task
    }

    private func fetch() async {
        if detail == nil { phase = .loading }
        do {
            let reply = try await backend.todoDetail(macId: macId, todoId: todoId)
            detail = reply
            phase = .loaded
        } catch {
            if detail == nil {
                phase = .failed(TodoFailure.of(error))
            } else {
                post(Self.notice(for: error))
            }
        }
    }

    // MARK: writing

    /// Writes a note on the thread, as the person.
    @discardableResult
    public func addNote(_ raw: String) async -> TodoNoteResult {
        switch TodoText.validate(raw) {
        case .failure(let error): return .refused(error)
        case .success(let text):
            let previous = entries.last?.id
            guard await write("note", text: text) else { return .failed }
            if let last = entries.last, last.human, last.id != previous { lastSentNoteID = last.id }
            return .sent
        }
    }

    /// Takes the claim away from the Agent working on the todo.
    public func release() async { _ = await write("release") }

    /// Turns "remind me only" on or off.
    public func setReminder(_ on: Bool) async { _ = await write("remind", on: on) }

    /// `true` when the Mac took the write.
    private func write(_ kind: String, text: String? = nil, on: Bool? = nil) async -> Bool {
        guard !writing, let project = detail?.project?.id else { return false }
        writing = true
        defer { writing = false }
        let operation = TodoOperation(
            clientMsgId: Bytes.newMsgId(), id: project, op: kind, todoId: todoId, text: text, on: on
        )
        var ack: TodoAck?
        var failure: Error?
        // A lost answer is asked for again once; the id makes the repeat harmless.
        for _ in 0..<2 {
            do {
                ack = try await backend.todoApply(macId: macId, operation: operation)
                break
            } catch BackendError.timedOut {
                failure = BackendError.timedOut
            } catch {
                failure = error
                break
            }
        }
        var took = false
        if let ack {
            switch ack.status {
            case "ok": took = true
            case "notFound": post(.changedElsewhere)
            case "rejected": post(.refused(ack.reason ?? ""))
            default: post(.notSaved)
            }
        } else if let failure {
            post(Self.notice(for: failure))
        }
        // Whatever the Mac said, the page shows what is there now.
        await load()
        return took
    }

    // MARK: notices

    private static func notice(for error: Error) -> TodoNotice {
        switch error as? BackendError {
        case .macOffline?, .unknownMac?: return .offline
        default: return .unconfirmed
        }
    }

    private func post(_ notice: TodoNotice) {
        noticeSerial += 1
        self.notice = TodoNoticeItem(id: noticeSerial, notice: notice)
    }

    public func dismissNotice(_ id: Int) {
        if notice?.id == id { notice = nil }
    }
}
