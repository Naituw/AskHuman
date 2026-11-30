import Foundation

/// The session that sent a note. The same project and session can be open on two Macs.
public struct NoteGroupKey: Hashable, Sendable {
    public let macId: String
    public let projectKey: String
    public let agentKind: String
    public let sessionId: String

    public init?(_ item: InboxItem) {
        guard item.view?.ask?.isNote == true, item.hasProject,
              let agentKey = item.view?.agentKey, let colon = agentKey.firstIndex(of: ":") else { return nil }
        let kind = agentKey[..<colon]
        let session = agentKey[agentKey.index(after: colon)...]
        guard !kind.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              !session.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        macId = item.macId
        projectKey = item.summary.project.key
        agentKind = String(kind)
        sessionId = String(session)
    }
}

/// The order of cards on a note page, including notes created in the same millisecond.
func notePrecedes(_ lhs: InboxItem, _ rhs: InboxItem) -> Bool {
    (lhs.summary.createdAt, lhs.requestId) < (rhs.summary.createdAt, rhs.requestId)
}

/// One inbox row. Its oldest request places the row and its newest supplies the preview.
public struct NoteGroupRow: Identifiable, Equatable, Sendable {
    public let members: [InboxItem]
    public var anchor: InboxItem { members[0] }
    public var newest: InboxItem { members[count - 1] }
    public var id: String { anchor.id }
    public var count: Int { members.count }
    public var isGroup: Bool { count > 1 }
    public let unread: Bool
    public let hasDraft: Bool
    public let isSending: Bool
    public let hasFailure: Bool

    fileprivate init(members: [InboxItem], hasDraft: (InboxItem) -> Bool) {
        self.members = members.sorted(by: notePrecedes)
        unread = members.contains(where: \.unread)
        self.hasDraft = members.contains(where: hasDraft)
        var sending = false
        var failed = false
        for member in members {
            // A reply the Mac refused (it wants a wake, or takes no replies now) is told on its card, not as a failure.
            switch member.noteReplyRejection == nil ? member.state : .pending {
            case .sending: sending = true
            case .failed: failed = true
            case .pending: break
            }
        }
        isSending = sending
        hasFailure = failed
    }
}

public struct NoteGroupProjection: Sendable {
    public let rows: [NoteGroupRow]
    public let rowByMemberID: [String: NoteGroupRow]
}

/// Folds the notes in one inbox section, preserving the section's order at each row's anchor.
public func projectNoteGroups(_ items: [InboxItem], hasDraft: (InboxItem) -> Bool) -> NoteGroupProjection {
    enum RowKey: Hashable {
        case request(String)
        case session(NoteGroupKey)
    }
    let groups = Dictionary(grouping: items) { item in
        NoteGroupKey(item).map(RowKey.session) ?? .request(item.id)
    }
    var rowByMemberID: [String: NoteGroupRow] = [:]
    for members in groups.values {
        let row = NoteGroupRow(members: members, hasDraft: hasDraft)
        for member in members { rowByMemberID[member.id] = row }
    }
    let rows = items.compactMap { item -> NoteGroupRow? in
        guard let row = rowByMemberID[item.id], row.id == item.id else { return nil }
        return row
    }
    return NoteGroupProjection(rows: rows, rowByMemberID: rowByMemberID)
}
