import Foundation

enum RequestPageRole: Equatable {
    case note, question
}

extension InboxItem {
    var pageRole: RequestPageRole? {
        guard let ask = view?.ask, !ask.todoQueue else { return nil }
        return ask.isNote ? .note : .question
    }

    var sessionKey: NoteGroupKey? { NoteGroupKey(self) }
}

/// The session that sent the requests. The same project and session can be open on two Macs.
public struct NoteGroupKey: Hashable, Sendable {
    public let macId: String
    public let projectKey: String
    public let agentKind: String
    public let sessionId: String

    public init?(_ item: InboxItem) {
        guard item.pageRole != nil, item.hasProject,
              let agentKey = item.view!.agentKey, let colon = agentKey.firstIndex(of: ":") else { return nil }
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

/// One inbox row. Placement, card order, preview and action ownership are independent.
public struct NoteGroupRow: Identifiable, Equatable, Sendable {
    public let members: [InboxItem]
    public let notes: [InboxItem]
    public let question: InboxItem?
    public let placementAnchor: InboxItem
    public let newest: InboxItem
    public var anchor: InboxItem { placementAnchor }
    public var displayed: InboxItem { question ?? newest }
    public var representative: InboxItem { question ?? anchor }
    public var id: String { anchor.id }
    public var count: Int { members.count }
    public var isGroup: Bool { count > 1 }
    public let unread: Bool
    public let hasDraft: Bool
    public let isSending: Bool
    public let hasFailure: Bool

    fileprivate init(_ ordered: [InboxItem], hasDraft: (InboxItem) -> Bool) {
        placementAnchor = ordered[0]
        newest = ordered[ordered.count - 1]
        let question = ordered.first { $0.pageRole == .question }
        self.question = question
        let notes = ordered.filter { $0.pageRole == .note }
        self.notes = notes
        let members = question.map { notes + [$0] } ?? ordered
        self.members = members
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
    let rowBySessionKey: [NoteGroupKey: NoteGroupRow]
}

/// Projects a section at its placement anchors. A held mixed visit reserves the question it admitted.
func projectRequestPages(
    _ items: [InboxItem], openVisit: NoteVisit? = nil,
    hasDraft: (InboxItem) -> Bool
) -> NoteGroupProjection {
    enum RowKey: Hashable {
        case request(String)
        case session(NoteGroupKey)
    }
    let finished = openVisit?.terminalIDs ?? []
    let eligible = items.filter { !finished.contains($0.id) }
    let groups = Dictionary(grouping: eligible) { member in
        if let key = member.sessionKey { return RowKey.session(key) }
        return .request(member.id)
    }
    var rowByMemberID: [String: NoteGroupRow] = [:]
    var rowBySessionKey: [NoteGroupKey: NoteGroupRow] = [:]
    func record(_ row: NoteGroupRow) {
        for member in row.members { rowByMemberID[member.id] = row }
    }
    for (bucket, members) in groups {
        let ordered = members.sorted(by: notePrecedes)
        switch bucket {
        case .request:
            record(NoteGroupRow(ordered, hasDraft: hasDraft))
        case .session(let key):
            let questions = ordered.filter { $0.pageRole == .question }
            let questionID: String?
            // The reservation keeps whole the cards a page still holds; a page with none left has nothing to protect.
            if let openVisit, openVisit.key == key, !openVisit.isEmpty, let held = openVisit.reservedQuestionID {
                questionID = held
            } else {
                questionID = questions.count == 1 ? questions[0].id : nil
            }
            let page = ordered.filter { $0.pageRole == .note || $0.id == questionID }
            if !page.isEmpty {
                let row = NoteGroupRow(page, hasDraft: hasDraft)
                record(row)
                rowBySessionKey[key] = row
            }
            for question in questions where question.id != questionID {
                record(NoteGroupRow([question], hasDraft: hasDraft))
            }
        }
    }
    let rows = eligible.compactMap { member -> NoteGroupRow? in
        let row = rowByMemberID[member.id]!
        return row.id == member.id ? row : nil
    }
    return NoteGroupProjection(rows: rows, rowByMemberID: rowByMemberID, rowBySessionKey: rowBySessionKey)
}
