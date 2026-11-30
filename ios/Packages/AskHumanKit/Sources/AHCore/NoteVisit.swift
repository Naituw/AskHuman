/// The requests that joined or left a note page, each list oldest first.
public struct NoteVisitDelta: Equatable, Sendable {
    public let entered: [String]
    public let departed: [String]
}

/// An open note page keeps the identity it was opened with as cards arrive and leave.
public struct NoteVisit: Equatable, Sendable {
    public let id: String
    public let key: NoteGroupKey?
    public private(set) var members: [InboxItem]
    public private(set) var terminalIDs: Set<String> = []
    /// The newest readable card, kept when the final request ends.
    public private(set) var lastReadable: InboxItem
    /// The card whose reply slot is open. At most one is; a card that leaves takes the slot with it.
    public private(set) var expandedID: String?
    /// The person picked a slot (or was writing in one): the default one no longer follows the newest card.
    public private(set) var chosen = false
    public static let webLimit = 4
    public private(set) var webIDs: Set<String> = []

    public var anchor: InboxItem? { members.first }
    public var newest: InboxItem? { members.last }
    public var isGroup: Bool { members.count > 1 }
    public var isLast: Bool { members.count == 1 }
    public var isEmpty: Bool { members.isEmpty }

    /// A page opened on `opener`. Its group is whatever `inbox` holds of the opener's session right now, and the
    /// newest card has the open slot until the person picks another.
    public init(opener: InboxItem, inbox: [InboxItem] = [], grouped: Bool = true) {
        id = opener.id
        key = grouped ? NoteGroupKey(opener) : nil
        var gathered = [opener]
        if let key { gathered += inbox.filter { $0.id != opener.id && NoteGroupKey($0) == key } }
        members = gathered.sorted(by: notePrecedes)
        lastReadable = members[members.count - 1]
        expandedID = lastReadable.id
        updateWebIDs()
    }

    public func contains(_ id: String) -> Bool {
        id == self.id || terminalIDs.contains(id) || members.contains { $0.id == id }
    }

    /// The person chose a card's slot (pressed its row, or is writing in it).
    public mutating func open(_ id: String) {
        guard members.contains(where: { $0.id == id }) else { return }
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
    public mutating func reconcile(
        inbox: [InboxItem], removedForNow: Set<String>, filled: (String) -> Bool
    ) -> NoteVisitDelta {
        let live = inbox.filter { item in
            guard !terminalIDs.contains(item.id), !removedForNow.contains(item.id) else { return false }
            if let key { return NoteGroupKey(item) == key }
            return item.id == id
        }
        let before = newest?.id
        let delta = replaceMembers(with: live.sorted(by: notePrecedes))
        if !chosen, let before, let newest = newest?.id, newest != before, expandedID == before, !filled(before) {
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
        updateWebIDs()
        if let newest, newest.view != nil { lastReadable = newest }
        if let expandedID, !nextIDs.contains(expandedID) { self.expandedID = nil }
        return delta
    }

    /// Keep each live renderer in place. Only a vacancy can give a different card a web view.
    private mutating func updateWebIDs() {
        webIDs.formIntersection(members.map(\.id))
        for member in members.reversed() {
            if webIDs.count == Self.webLimit { break }
            webIDs.insert(member.id)
        }
    }
}
