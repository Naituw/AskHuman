import Foundation
import AHProtocol
import AHStore

// Marks and titles of sessions as the screens use them (docs/specs/session-marks.md §6). The marks are the Macs': the
// phone shows the table each Mac last sent and asks the Mac that owns a session to change it.

extension AppStore {
    /// The mark on a session of a Mac, if it has one.
    public func mark(macId: String, agentKey: String?) -> MarkView? {
        marksSlice.mark(macId: macId, agentKey: agentKey)
    }

    public func mark(of item: InboxItem) -> MarkView? { mark(macId: item.macId, agentKey: item.view?.agentKey) }

    public func mark(of agent: AgentItem) -> MarkView? { mark(macId: agent.macId, agentKey: agent.view.key) }

    public func mark(of entry: HistoryEntry) -> MarkView? { mark(macId: entry.macId, agentKey: entry.request.agentKey) }

    /// Whether the phone can ask this Mac to change a mark or a title now: it answers marks and it is reachable.
    public func canEditSessions(macId: String) -> Bool {
        guard let mac = macsSlice.first(where: { $0.id == macId }) else { return false }
        return mac.caps.sessionMarks && mac.link == .online
    }

    /// What stops the edit of a session of this Mac, as the words the editor shows, or `nil` when it can go ahead.
    public func sessionEditBlock(macId: String) -> SessionEditBlock? {
        guard let mac = macsSlice.first(where: { $0.id == macId }) else { return .unknownMac }
        guard mac.caps.sessionMarks || mac.link != .online else { return .tooOld }
        guard mac.link == .online else { return .offline }
        return nil
    }

    /// The editor of a session's mark and title: what it starts from and the marks to offer.
    public func markEditorContext(macId: String, agentKey: String) -> MarkEditorContext {
        let current = mark(macId: macId, agentKey: agentKey)
        return MarkEditorContext(
            current: current,
            suggestedColor: marksSlice.nextFreeColor(macId: macId),
            common: marksSlice.commonMarks(macId: macId, skip: current)
        )
    }

    /// The mark page of the new task form: what it starts from and the marks to offer. The task has no session yet, so
    /// the colour suggested is one no session of the Mac wears and the marks offered are all those in use.
    public func newTaskMarkContext(_ composer: TaskComposer) -> MarkEditorContext {
        MarkEditorContext(
            current: composer.markInput?.mark,
            suggestedColor: marksSlice.nextFreeColor(macId: composer.macId),
            common: marksSlice.commonMarks(macId: composer.macId, skip: nil)
        )
    }

    /// Puts a mark on a session, or takes it off; returns the mark as the Mac stored it.
    @discardableResult
    public func setMark(_ mark: MarkView?, macId: String, agentKey: String) async throws -> MarkView? {
        try await backend.editSessionMark(macId: macId, agentKey: agentKey, mark: mark)
    }

    /// Gives a session the title the person typed.
    @discardableResult
    public func setTitle(_ title: String, macId: String, agentKey: String) async throws -> SessionTitleView {
        try await backend.editSessionTitle(macId: macId, agentKey: agentKey, title: title)
    }
}

/// The session a mark and title editor works on.
public struct SessionMarkTarget: Identifiable, Equatable, Sendable {
    public var macId: String
    public var macName: String
    /// `{kind}:{sessionId}`.
    public var agentKey: String
    public var agent: AgentRef
    /// The title the lists show for the session now, when it has one.
    public var title: String?

    public init(macId: String, macName: String, agentKey: String, agent: AgentRef, title: String?) {
        self.macId = macId
        self.macName = macName
        self.agentKey = agentKey
        self.agent = agent
        self.title = title
    }

    public var id: String { macId + "|" + agentKey }
}

/// Why a session of a Mac cannot be edited from the phone right now.
public enum SessionEditBlock: Sendable, Equatable {
    case unknownMac
    /// The Mac predates marks and takes no edit.
    case tooOld
    case offline
}

/// What the editor of a session's mark and title starts from.
public struct MarkEditorContext: Sendable, Equatable {
    public var current: MarkView?
    /// The colour offered when the session has no mark yet: one no session of the Mac uses.
    public var suggestedColor: String
    /// The marks in use on the Mac, most used first, without the session's own.
    public var common: [MarkView]
}
