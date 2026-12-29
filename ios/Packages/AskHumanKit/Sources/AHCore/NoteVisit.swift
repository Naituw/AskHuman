/// The requests that joined or left a request page, in card order.
public struct NoteVisitDelta: Equatable, Sendable {
    public let entered: [String]
    public let departed: [String]
}

/// An open page keeps the identity it was opened with as cards arrive and leave.
public struct NoteVisit: Equatable, Sendable {
    public let id: String
    public let epoch: UInt64
    public var key: RequestSessionKey? { lastReadable.sessionKey }
    public private(set) var members: [InboxItem]
    public private(set) var questionID: String?
    /// A question that has shared this visit with notes remains its only possible question.
    private(set) var reservedQuestion: InboxItem?
    public var reservedQuestionID: String? { reservedQuestion?.id }
    /// Retained for a cancellation confirmed after the question ended, including a retry of just its notes.
    var finishedQuestion: FinishedRequest?
    public private(set) var admittedIDs: Set<String>
    public private(set) var terminalIDs: Set<String> = []
    /// The newest readable card, kept when the final request ends.
    public private(set) var lastReadable: InboxItem
    /// The card whose reply slot is open. At most one is; a card that leaves takes the slot with it.
    public private(set) var expandedID: String?
    var focusedReplyID: String?
    /// The person picked a slot (or was writing in one): the default one no longer follows the newest card.
    public private(set) var chosen = false
    public static let webLimit = 4
    public private(set) var webIDs: Set<String> = []
    public private(set) var lastReadableHadWeb = false
    /// Notes in this visit that actually appeared in the visible viewport or were explicitly opened.
    public private(set) var seenNoteIDs: Set<String> = []
    /// Live unseen notes currently sitting off-screen above the visible viewport, in card order.
    public private(set) var unseenAboveNoteIDs: [String] = []

    public var notes: [InboxItem] { members.filter { $0.id != questionID } }
    public var question: InboxItem? { newest.flatMap { $0.id == questionID ? $0 : nil } }
    public var anchor: InboxItem? { members.first }
    public var newest: InboxItem? { members.last }
    public var isGroup: Bool { members.count > 1 }
    public var isLast: Bool { members.count == 1 }
    public var isEmpty: Bool { members.isEmpty }

    /// A live question can make a cached wake or off route interjectable. A refusal stays until reopened.
    public func wakeRefreshQuestionID(for item: InboxItem) -> String? {
        guard let ask = item.view?.ask, ask.isNote, ask.noteReplyMode != .interject, item.noteReplyRejection == nil else { return nil }
        return question?.id
    }

    init(opener: InboxItem, row: RequestPageRow, epoch: UInt64 = 0) {
        self.epoch = epoch
        id = opener.id
        let owner = row.representative
        members = row.members
        questionID = owner.view!.ask!.isNote ? nil : owner.id
        reservedQuestion = row.isGroup ? row.question : nil
        admittedIDs = Set(row.members.map(\.id))
        lastReadable = row.displayed
        expandedID = questionID == nil ? row.newest.id : nil
        updateWebIDs()
    }

    public func contains(_ id: String) -> Bool {
        (id == self.id && admittedIDs.contains(id)) || terminalIDs.contains(id) || members.contains { $0.id == id }
    }

    public func isNoteSeen(_ id: String) -> Bool { seenNoteIDs.contains(id) }

    /// The person chose a card's slot (pressed its row, or is writing in it).
    public mutating func open(_ id: String) {
        guard notes.contains(where: { $0.id == id }) else { return }
        expandedID = id
        chosen = true
        seenNoteIDs.insert(id)
        unseenAboveNoteIDs.removeAll { $0 == id }
    }

    public mutating func markNotesSeen<S: Sequence>(_ ids: S) where S.Element == String {
        let liveNotes = Set(notes.map(\.id))
        let valid = ids.filter { liveNotes.contains($0) }
        guard !valid.isEmpty else { return }
        seenNoteIDs.formUnion(valid)
        unseenAboveNoteIDs.removeAll { seenNoteIDs.contains($0) }
    }

    public mutating func updateNoteVisibility(visible: [String], unseenAbove: [String]) {
        let liveNotes = Set(notes.map(\.id))
        for id in visible where liveNotes.contains(id) {
            seenNoteIDs.insert(id)
        }
        var dedup = Set<String>()
        unseenAboveNoteIDs = unseenAbove.filter { id in
            liveNotes.contains(id) && !seenNoteIDs.contains(id) && dedup.insert(id).inserted
        }
    }

    /// The open slot gave way (its reply was finished, or it was left with nothing in it). The choice stands.
    public mutating func collapse() {
        expandedID = nil
    }

    /// Follows the inbox. `filled` says whether a card holds a reply (text or attachments): the default open slot
    /// moves to a newcomer only while nobody has chosen one and the slot holds nothing, so that arrivals never take
    /// over a field somebody is using.
    @discardableResult
    mutating func reconcile(projection: RequestPageProjection, editing: String? = nil, filled: (String) -> Bool) -> NoteVisitDelta {
        let before = notes.last?.id
        let wasMixed = question != nil
        let rows = projection.rowByMemberID
        // When hydration splits cards already on screen, the editor keeps the frame.
        // Without an editor, the visit continues on the question side of the split.
        let surviving = members.compactMap { rows[$0.id] }
        let openerRow = admittedIDs.contains(id) ? rows[id] : nil
        let row = editing.flatMap { rows[$0] } ?? surviving.first { $0.question != nil } ?? openerRow ?? surviving.first
            ?? projection.rows.first { $0.members.contains { admittedIDs.contains($0.id) } }
        let live = row?.members ?? []
        // A still-live card now on another page no longer owns terminal events here. Missing cards
        // retain ownership because their finish can follow the snapshot that removed them.
        admittedIDs.subtract(rows.compactMap { member, owner in owner.id == row?.id ? nil : member })
        if let questionID, !admittedIDs.contains(questionID) {
            self.questionID = nil
            reservedQuestion = nil
        }
        if questionID == nil { questionID = row?.question?.id }
        let delta = replaceMembers(with: live)
        if !wasMixed, !chosen, let before, expandedID == before, !filled(before) {
            if question != nil {
                if editing != before { expandedID = nil }
            } else if let newest = notes.last?.id, newest != before {
                expandedID = newest
            }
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
        if let question, isGroup { reservedQuestion = question }
        updateWebIDs()
        if let focusedReplyID, !nextIDs.contains(focusedReplyID) { self.focusedReplyID = nil }
        if let expandedID, !nextIDs.contains(expandedID) { self.expandedID = nil }
        let liveNoteIDs = Set(notes.map(\.id))
        seenNoteIDs.formIntersection(admittedIDs)
        unseenAboveNoteIDs.removeAll { !liveNoteIDs.contains($0) || seenNoteIDs.contains($0) }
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
