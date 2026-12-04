/// The requests that joined or left a request page, in card order.
public struct NoteVisitDelta: Equatable, Sendable {
    public let entered: [String]
    public let departed: [String]
}

/// An open page keeps the identity it was opened with as cards arrive and leave.
public struct NoteVisit: Equatable, Sendable {
    public let id: String
    public let key: NoteGroupKey?
    public private(set) var members: [InboxItem]
    public private(set) var questionID: String?
    /// A question that has shared this visit with notes remains its only possible question.
    public private(set) var reservedQuestionID: String?
    /// Retained for a cancellation confirmed after the question ended, including a retry of just its notes.
    var finishedQuestion: FinishedRequest?
    public private(set) var admittedIDs: Set<String>
    public private(set) var terminalIDs: Set<String> = []
    /// The newest readable card, kept when the final request ends.
    public private(set) var lastReadable: InboxItem
    /// The card whose reply slot is open. At most one is; a card that leaves takes the slot with it.
    public private(set) var expandedID: String?
    /// The person picked a slot (or was writing in one): the default one no longer follows the newest card.
    public private(set) var chosen = false
    public static let webLimit = 4
    public private(set) var webIDs: Set<String> = []
    public private(set) var lastReadableHadWeb = false

    public var notes: [InboxItem] { members.filter { $0.id != questionID } }
    public var question: InboxItem? { newest.flatMap { $0.id == questionID ? $0 : nil } }
    public var anchor: InboxItem? { members.min(by: notePrecedes) }
    public var newest: InboxItem? { members.last }
    public var isGroup: Bool { members.count > 1 }
    public var isLast: Bool { members.count == 1 }
    public var isEmpty: Bool { members.isEmpty }

    init(opener: InboxItem, row: NoteGroupRow) {
        id = opener.id
        let owner = row.representative
        key = owner.sessionKey
        members = row.members
        questionID = owner.view!.ask!.isNote ? nil : owner.id
        reservedQuestionID = row.isGroup ? questionID : nil
        admittedIDs = Set(row.members.map(\.id))
        lastReadable = row.displayed
        expandedID = questionID == nil ? row.newest.id : nil
        updateWebIDs()
    }

    public func contains(_ id: String) -> Bool {
        id == self.id || terminalIDs.contains(id) || members.contains { $0.id == id }
    }

    /// The person chose a card's slot (pressed its row, or is writing in it).
    public mutating func open(_ id: String) {
        guard notes.contains(where: { $0.id == id }) else { return }
        expandedID = id
        chosen = true
    }

    /// The open slot gave way (its reply was finished, or it was left with nothing in it). The choice stands.
    public mutating func collapse() {
        expandedID = nil
    }

    /// Follows the inbox. `filled` says whether a card holds a reply (text or attachments): the default open slot
    /// moves to a newcomer only while nobody has chosen one and the slot holds nothing, so that arrivals never take
    /// over a field somebody is using.
    @discardableResult
    mutating func reconcile(projection: NoteGroupProjection, filled: (String) -> Bool) -> NoteVisitDelta {
        let before = notes.last?.id
        let wasMixed = question != nil
        let candidates: [InboxItem]
        if let key {
            if let questionID, reservedQuestionID == nil {
                // A visit opened on a separate question cannot take the notes while two questions are waiting.
                candidates = projection.rowByMemberID[questionID]?.members ?? []
            } else {
                candidates = projection.rowBySessionKey[key]?.members ?? []
            }
        } else {
            // A visit without a grouping key follows only its opener.
            candidates = projection.rowByMemberID[id]?.members.filter { $0.id == id } ?? []
        }
        // A page lives on through the cards it admitted: the rest of the session folds in beside one of them, never alone.
        let live = candidates.contains { admittedIDs.contains($0.id) } ? candidates : []
        if questionID == nil, let last = live.last, projection.rowByMemberID[last.id]!.question?.id == last.id {
            questionID = last.id
        }
        let delta = replaceMembers(with: live)
        if !wasMixed, question == nil, !chosen, let before, let newest = notes.last?.id, newest != before,
           expandedID == before, !filled(before) {
            expandedID = newest
        }
        return delta
    }

    /// Records a finish routed to this visit, even if the inbox snapshot already removed the card.
    @discardableResult
    public mutating func markFinished(_ id: String) -> NoteVisitDelta {
        terminalIDs.insert(id)
        return replaceMembers(with: members.filter { $0.id != id })
    }

    private mutating func replaceMembers(with next: [InboxItem]) -> NoteVisitDelta {
        let previous = members.map(\.id)
        let incoming = next.map(\.id)
        let oldIDs = Set(previous)
        let nextIDs = Set(incoming)
        let delta = NoteVisitDelta(
            entered: incoming.filter { !oldIDs.contains($0) },
            departed: previous.filter { !nextIDs.contains($0) }
        )
        members = next
        admittedIDs.formUnion(nextIDs)
        if let question, isGroup { reservedQuestionID = question.id }
        updateWebIDs()
        if let expandedID, !nextIDs.contains(expandedID) { self.expandedID = nil }
        return delta
    }

    /// Retain occupied grants, then offer vacancies to the question and the newest notes.
    private mutating func updateWebIDs() {
        // A summary has no body to draw: a retained question can be reconciled with one before its page is retired.
        let candidates = members.filter { $0.view?.ask?.hasMarkdownBody == true }
        webIDs.formIntersection(candidates.map(\.id))
        for member in candidates.reversed() {
            if webIDs.count == Self.webLimit { break }
            webIDs.insert(member.id)
        }
        if let newest, newest.view != nil {
            lastReadable = newest
            // Notes that never shared a page with a question draw their last card in the web renderer, as they always did.
            lastReadableHadWeb = questionID == nil || webIDs.contains(newest.id)
        }
    }
}
