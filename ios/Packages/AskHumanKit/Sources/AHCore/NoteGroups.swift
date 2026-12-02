import Foundation

enum RequestPageRole: Equatable {
    case note, question
}

extension InboxItem {
    var pageRole: RequestPageRole? {
        guard let ask = view?.ask, !ask.todoQueue else { return nil }
        return ask.isNote ? .note : .question
    }

    var sessionKey: NoteGroupKey? { NoteGroupKey(sessionOf: self) }
}

/// The session that sent the requests. The same project and session can be open on two Macs.
public struct NoteGroupKey: Hashable, Sendable {
    public let macId: String
    public let projectKey: String
    public let agentKind: String
    public let sessionId: String

    public init?(_ item: InboxItem) {
        guard item.pageRole == .note else { return nil }
        self.init(sessionOf: item)
    }

    fileprivate init?(sessionOf item: InboxItem) {
        guard item.hasProject,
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

    fileprivate init(_ ordered: [PageMember], hasDraft: (InboxItem) -> Bool) {
        placementAnchor = ordered[0].item
        newest = ordered[ordered.count - 1].item
        let question = ordered.first { $0.role == .question }?.item
        self.question = question
        notes = ordered.filter { $0.role == .note }.map(\.item)
        let members = ordered.filter { $0.role != .question }.map(\.item) + (question.map { [$0] } ?? [])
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

fileprivate struct PageMember {
    let item: InboxItem
    let role: RequestPageRole?
}

/// The inbox view still presents note-only rows until request pages are wired into the UI.
public func projectNoteGroups(_ items: [InboxItem], hasDraft: (InboxItem) -> Bool) -> NoteGroupProjection {
    projectRequestPages(items, includeQuestions: false, hasDraft: hasDraft)
}

/// Projects a section at its placement anchors. A held mixed visit reserves the question it admitted.
func projectRequestPages(
    _ items: [InboxItem], includeQuestions: Bool, openVisit: NoteVisit? = nil,
    finishedIDs: Set<String> = [], hasDraft: (InboxItem) -> Bool
) -> NoteGroupProjection {
    enum RowKey: Hashable {
        case request(String)
        case session(NoteGroupKey)
    }
    let eligible = items.filter { !finishedIDs.contains($0.id) }.map { item in
        let role = item.pageRole
        return PageMember(item: item, role: role == .question && !includeQuestions ? nil : role)
    }
    let groups = Dictionary(grouping: eligible) { member in
        if member.role != nil, let key = member.item.sessionKey { return RowKey.session(key) }
        return .request(member.item.id)
    }
    var rowByMemberID: [String: NoteGroupRow] = [:]
    var rowBySessionKey: [NoteGroupKey: NoteGroupRow] = [:]
    func record(_ row: NoteGroupRow) {
        for member in row.members { rowByMemberID[member.id] = row }
    }
    for (bucket, members) in groups {
        let ordered = members.sorted { notePrecedes($0.item, $1.item) }
        switch bucket {
        case .request:
            record(NoteGroupRow(ordered, hasDraft: hasDraft))
        case .session(let key):
            let questions = ordered.filter { $0.role == .question }
            let questionID: String?
            if let openVisit, openVisit.key == key, let held = openVisit.reservedQuestionID {
                questionID = held
            } else {
                questionID = questions.count == 1 ? questions[0].item.id : nil
            }
            let page = ordered.filter { $0.role == .note || $0.item.id == questionID }
            if !page.isEmpty {
                let row = NoteGroupRow(page, hasDraft: hasDraft)
                record(row)
                rowBySessionKey[key] = row
            }
            for question in questions where question.item.id != questionID {
                record(NoteGroupRow([question], hasDraft: hasDraft))
            }
        }
    }
    let rows = eligible.compactMap { member -> NoteGroupRow? in
        let row = rowByMemberID[member.item.id]!
        return row.id == member.item.id ? row : nil
    }
    return NoteGroupProjection(rows: rows, rowByMemberID: rowByMemberID, rowBySessionKey: rowBySessionKey)
}
