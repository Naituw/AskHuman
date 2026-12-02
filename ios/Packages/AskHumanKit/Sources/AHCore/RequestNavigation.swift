import Foundation

/// A visit to the inbox detail pages. Finished IDs remain as position anchors, never destinations.
public struct RequestNavigation: Equatable, Sendable {
    public let filter: InboxFilter
    private var slots: [String]
    private var aliases: [String: String] = [:]
    public var ids: [String] { slots.filter { aliases[$0] == nil } }

    public init(filter: InboxFilter, ids: [String], current: String) {
        self.filter = filter
        var seen = Set<String>()
        slots = ids.filter { seen.insert($0).inserted }
        if !seen.contains(current) { slots.insert(current, at: 0) }
    }

    public mutating func append(_ incoming: [String]) {
        var seen = Set(slots)
        slots.append(contentsOf: incoming.filter { seen.insert($0).inserted })
    }

    /// The page occupies the position of its entry. Folded slots are retained for a later split.
    public mutating func registerPage(_ entry: String, members: [String]) {
        let page = aliases[entry] ?? entry
        append([page] + members)
        let folded = Set(members.map { aliases[$0] ?? $0 }).subtracting([page])
        for (member, previous) in aliases where folded.contains(previous) { aliases[member] = page }
        for member in folded { aliases[member] = page }
    }

    mutating func registerRows(_ rows: [NoteGroupRow]) {
        let rowIDs = Dictionary(uniqueKeysWithValues: rows.flatMap { row in row.members.map { ($0.id, row.id) } })
        let questionEntries = Set(rows.compactMap { row in row.question.map { aliases[$0.id] ?? $0.id } })
        // A live entry keeps its own row. If the entry retired, its notes keep that historical
        // position when the question splits off.
        var owners = rowIDs
        for row in rows {
            for note in row.notes {
                let entry = aliases[note.id] ?? note.id
                if owners[entry] == nil { owners[entry] = row.id }
            }
        }
        for (member, entry) in aliases where questionEntries.contains(entry) {
            if let row = rowIDs[member], let owner = owners[entry], row != owner {
                aliases[member] = nil
            }
        }
        for row in rows where row.isGroup { registerPage(row.id, members: row.members.map(\.id)) }
    }

    public func neighbor(of current: String, direction: Int, live: Set<String>) -> String? {
        let ids = self.ids
        guard let position = ids.firstIndex(of: aliases[current] ?? current), direction != 0 else { return nil }
        let step = direction < 0 ? -1 : 1
        var index = position + step
        while ids.indices.contains(index) {
            let entry = ids[index]
            if live.contains(entry) { return entry }
            // The entry ended but its page may still be openable through another live request.
            let survivors = aliases.lazy.filter { $0.value == entry && live.contains($0.key) }
            if let member = survivors.map(\.key).min() { return member }
            index += step
        }
        return nil
    }
}

/// A content anchor and its distance above the readable viewport, local to one request visit.
public struct RequestReadPosition: Equatable, Sendable {
    public var anchor: String
    public var distance: Double
    public var fallback: Double

    public init(anchor: String, distance: Double, fallback: Double) {
        self.anchor = anchor
        self.distance = distance
        self.fallback = fallback
    }
}
