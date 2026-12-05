import Foundation

enum RequestPageRole: Equatable {
    case note, question
}

extension InboxItem {
    var pageRole: RequestPageRole? {
        guard let ask = view?.ask, !ask.todoQueue else { return nil }
        return ask.isNote ? .note : .question
    }

    var sessionKey: RequestSessionKey? { RequestSessionKey(self) }
}

/// The session that sent the requests. The same project and session can be open on two Macs.
public struct RequestSessionKey: Hashable, Sendable {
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

/// One inbox row. Placement, card order, preview and action ownership are independent.
public struct RequestPageRow: Identifiable, Equatable, Sendable {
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
    public let reportCount: Int

    public enum FoldedTag: Equatable, Sendable {
        case report, reports(Int), addedReports(Int)
        case note, notes(Int), addedNotes(Int)
    }

    /// A report gets its own tag before the ordinary note count.
    public var reportTags: (report: FoldedTag, notes: FoldedTag?)? {
        guard reportCount > 0 else { return nil }
        let ordinary = notes.count - reportCount
        if question != nil {
            return (.addedReports(reportCount), ordinary > 0 ? .addedNotes(ordinary) : nil)
        }
        let report: FoldedTag = reportCount == 1 ? .report : .reports(reportCount)
        switch ordinary {
        case 0: return (report, nil)
        case 1: return (report, .note)
        default: return (report, .notes(ordinary))
        }
    }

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
        reportCount = notes.count { $0.view!.ask!.awayReport }
        members = ordered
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

public struct RequestPageProjection: Sendable {
    public let rows: [RequestPageRow]
    public let rowByMemberID: [String: RequestPageRow]
}

/// Projects a section at its placement anchors. A held mixed visit reserves the question it admitted.
func projectRequestPages(
    _ items: [InboxItem], openVisit: NoteVisit? = nil,
    hasDraft: (InboxItem) -> Bool
) -> RequestPageProjection {
    let finished = openVisit?.terminalIDs ?? []
    let eligible = items.filter { !finished.contains($0.id) }
    let groups = Dictionary(grouping: eligible, by: \.sessionKey)
    var rowByMemberID: [String: RequestPageRow] = [:]
    func record(_ members: [InboxItem]) {
        guard !members.isEmpty else { return }
        let row = RequestPageRow(members, hasDraft: hasDraft)
        for member in members { rowByMemberID[member.id] = row }
    }
    for (key, members) in groups {
        guard let key else {
            for item in members { record([item]) }
            continue
        }
        let questions = members.filter { $0.pageRole == .question }
        let question: InboxItem?
        let boundary: InboxItem?
        let held: Set<String>?
        if let visit = openVisit, visit.key == key, !visit.isEmpty, let reserved = visit.reservedQuestion {
            question = questions.first { $0.id == reserved.id }
            boundary = question ?? reserved
            // While questions compete, or after ours ends, only the admitted prefix is reserved.
            held = questions.count == 1 && question != nil ? nil : visit.admittedIDs
        } else {
            question = questions.count == 1 ? questions[0] : nil
            boundary = question
            held = nil
        }

        // One missing sequence selects the legacy clock for the entire session, including its retained boundary.
        let bySequence = members.allSatisfy { $0.view!.sequence != nil } && (boundary.map { $0.view!.sequence != nil } ?? true)
        func precedes(_ a: InboxItem, _ b: InboxItem) -> Bool {
            if bySequence {
                let lhs = a.view!.sequence!, rhs = b.view!.sequence!
                if lhs != rhs { return lhs < rhs }
            } else if a.summary.createdAt != b.summary.createdAt {
                return a.summary.createdAt < b.summary.createdAt
            }
            return a.requestId.utf8.lexicographicallyPrecedes(b.requestId.utf8)
        }

        let notes = members.filter { $0.pageRole == .note }.sorted(by: precedes)
        if let boundary {
            var prefix: [InboxItem] = [], separate: [InboxItem] = []
            for note in notes {
                if precedes(note, boundary), held?.contains(note.id) != false {
                    prefix.append(note)
                } else { separate.append(note) }
            }
            if let question { prefix.append(question) }
            record(prefix)
            // An ended question reserves only the open page. Its successor can take the other notes.
            if question == nil, questions.count == 1 {
                let next = questions[0]
                let split = separate.firstIndex { !precedes($0, next) } ?? separate.endIndex
                record(Array(separate[..<split]) + [next])
                record(Array(separate[split...]))
                continue
            }
            record(separate)
        } else {
            record(notes)
        }
        for other in questions where other.id != question?.id { record([other]) }
    }
    let rows = eligible.compactMap { member -> RequestPageRow? in
        let row = rowByMemberID[member.id]!
        return row.id == member.id ? row : nil
    }
    return RequestPageProjection(rows: rows, rowByMemberID: rowByMemberID)
}
