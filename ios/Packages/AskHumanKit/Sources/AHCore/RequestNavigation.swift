import Foundation

/// A visit to the inbox detail pages. Finished IDs remain as position anchors, never destinations.
public struct RequestNavigation: Equatable, Sendable {
    public let filter: InboxFilter
    public private(set) var ids: [String]
    private var aliases: [String: String] = [:]

    public init(filter: InboxFilter, ids: [String], current: String) {
        self.filter = filter
        var seen = Set<String>()
        self.ids = ids.filter { seen.insert($0).inserted }
        if !seen.contains(current) { self.ids.insert(current, at: 0) }
    }

    public mutating func append(_ incoming: [String]) {
        var seen = Set(ids)
        let additions = incoming.filter { aliases[$0] == nil && seen.insert($0).inserted }
        ids.append(contentsOf: additions)
    }

    /// The page occupies the position of its entry. Members that had a row before their full request
    /// arrived give up that position. Their aliases last for this queue, even after they finish.
    public mutating func registerPage(_ entry: String, members: [String]) {
        let page = aliases[entry] ?? entry
        let folded = Set(members.map { aliases[$0] ?? $0 }).subtracting([page])
        for (member, previous) in aliases where folded.contains(previous) { aliases[member] = page }
        for member in folded { aliases[member] = page }
        ids.removeAll { folded.contains($0) }
        if !ids.contains(page) { ids.append(page) }
    }

    public func neighbor(of current: String, direction: Int, live: Set<String>) -> String? {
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
