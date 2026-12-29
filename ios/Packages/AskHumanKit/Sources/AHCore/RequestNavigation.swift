import Foundation

/// A visit to the inbox detail pages. Finished IDs remain as position anchors, never destinations.
public struct RequestNavigation: Equatable, Sendable {
    public let filter: InboxFilter
    private var slots: [String]
    private var aliases: [String: String] = [:]
    public var ids: [String] { slots.filter { aliases[$0] == nil } }

    /// The entry a request's page occupies in the queue, whichever of its members opened it.
    public func slot(of id: String) -> String { aliases[id] ?? id }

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

    mutating func registerRows(_ rows: [RequestPageRow], visit: NoteVisit?) {
        var rowIDs = Dictionary(uniqueKeysWithValues: rows.flatMap { row in row.members.map { ($0.id, row.id) } })
        // A retired opener keeps its current page's slot. A live opener reassigned to a sibling keeps its own row.
        if let visit, visit.admittedIDs.contains(visit.id), let anchor = visit.anchor {
            rowIDs[visit.id] = rowIDs[anchor.id]
        }
        // A live entry keeps its row. A retired entry can still be the historical slot of its surviving notes.
        var owners = rowIDs
        for row in rows {
            for note in row.notes {
                let entry = aliases[note.id] ?? note.id
                if owners[entry] == nil { owners[entry] = row.id }
            }
        }
        for (member, entry) in aliases {
            if let row = rowIDs[member], let owner = owners[entry], row != owner {
                aliases[member] = nil
            }
        }
        for row in rows where row.isGroup { registerPage(row.id, members: row.members.map(\.id)) }
        if let visit, visit.admittedIDs.contains(visit.id), visit.members.contains(where: { $0.id != visit.id }) {
            registerPage(visit.id, members: visit.members.map(\.id))
        }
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
    public var owner: String?
    public var anchor: String
    public var distance: Double
    public var fallback: Double

    public init(owner: String? = nil, anchor: String, distance: Double, fallback: Double) {
        self.owner = owner
        self.anchor = anchor
        self.distance = distance
        self.fallback = fallback
    }
}

/// One settled layout, in scroll-content coordinates. A card's marker spans its body even when its top is offscreen.
public struct RequestReadLayout {
    public struct Marker {
        public let owner: String?
        public let name: String
        public let top: Double
        public let bottom: Double

        public init(owner: String?, name: String, top: Double, bottom: Double) {
            self.owner = owner
            self.name = name
            self.top = top
            self.bottom = bottom
        }

        public var isCard: Bool { owner == name }
    }

    fileprivate let members: [String]
    private let markers: [Marker]
    private let requestTop: Double
    private let top: Double
    private let bottom: Double

    public init(members: [String], markers: [Marker], requestTop: Double, top: Double, bottom: Double) {
        self.members = members
        self.requestTop = requestTop
        self.markers = markers
        self.top = top
        self.bottom = bottom
    }

    private func position(at marker: Marker) -> RequestReadPosition {
        .init(owner: marker.owner, anchor: marker.name, distance: top - marker.top, fallback: top)
    }

    public var position: RequestReadPosition {
        if let marker = markers.filter({ $0.top <= top + 1 }).max(by: { $0.top < $1.top }) {
            return position(at: marker)
        }
        // History above the request is discarded on an arrow round trip.
        return .init(anchor: "request-top", distance: 0, fallback: 0)
    }

    fileprivate func marker(for position: RequestReadPosition) -> Marker? {
        markers.first { $0.owner == position.owner && $0.name == position.anchor }
    }

    /// A geometry change within the request can move the passage without changing membership (e.g. a web body).
    /// Measuring relative to request-top leaves movement of the history above the whole request to its own scroller.
    public func correction(to next: Self) -> RequestReadTarget? {
        let passage = position
        guard let owner = passage.owner else { return nil }
        if let index = next.members.firstIndex(of: owner) {
            let oldPrefix = members.prefix { $0 != owner }
            if oldPrefix != next.members[..<index] {
                return .marker(passage)
            }
            func localTop(_ layout: Self) -> Double? {
                layout.marker(for: passage).map { $0.top - layout.requestTop }
            }
            return localTop(self) != localTop(next) ? .marker(passage) : nil
        }
        // Keep the closest formerly visible survivor at its own signed distance. Display order breaks ties.
        let visible = members.compactMap { id in
            markers.first { $0.isCard && $0.owner == id && $0.bottom > top && $0.top < bottom && next.members.contains(id) }
        }
        if let nearest = visible.min(by: { abs($0.top - top) < abs($1.top - top) }) {
            return .marker(position(at: nearest))
        }
        return .absolute(top)
    }

    /// Minimum vertical overlap (in points) for a note card to register as genuinely visible,
    /// avoiding false positives when only a bottom sliver peeks under the navigation bar.
    public static let noteVisibilityThreshold: Double = 72
    /// Fraction of card height required for compact note cards shorter than `noteVisibilityThreshold`.
    public static let noteVisibilityFraction: Double = 0.55

    private func isNoteCardVisible(_ marker: Marker) -> Bool {
        let viewportHeight = bottom - top
        guard viewportHeight >= 16 else { return false }
        let height = marker.bottom - marker.top
        guard height > 0 else { return false }
        let overlap = min(marker.bottom, bottom) - max(marker.top, top)
        let required = min(height * Self.noteVisibilityFraction, min(Self.noteVisibilityThreshold, viewportHeight * 0.5))
        return overlap >= required
    }

    private var cardMarkersByOwner: [String: Marker] {
        Dictionary(
            markers.compactMap { marker -> (String, Marker)? in
                guard marker.isCard, let owner = marker.owner else { return nil }
                return (owner, marker)
            },
            uniquingKeysWith: { _, last in last }
        )
    }

    /// Note IDs (from `noteIDs`, in display order) with meaningful visibility in the current viewport.
    public func visibleNoteIDs(among noteIDs: [String]) -> [String] {
        guard bottom - top >= 16 else { return [] }
        let cards = cardMarkersByOwner
        return noteIDs.filter { id in
            guard let marker = cards[id] else { return false }
            return isNoteCardVisible(marker)
        }
    }

    /// Unseen note IDs (in display order) sitting off-screen above the current visible viewport.
    public func unseenNoteIDsAbove(among noteIDs: [String], seen: Set<String>) -> [String] {
        guard bottom - top >= 16 else { return [] }
        let cards = cardMarkersByOwner
        return noteIDs.filter { id in
            guard !seen.contains(id), let marker = cards[id] else { return false }
            return !isNoteCardVisible(marker) && marker.top < top
        }
    }
}

public enum RequestReadTarget: Equatable {
    case marker(RequestReadPosition)
    case absolute(Double)

    public func top(in layout: RequestReadLayout, maximum: Double) -> Double? {
        let top: Double
        switch self {
        case let .marker(position):
            if let marker = layout.marker(for: position) {
                top = marker.top + position.distance
            } else if let owner = position.owner, layout.members.contains(owner) {
                // Its card is present, but SwiftUI has yet to place this sub-question.
                return nil
            } else {
                top = position.fallback
            }
        case let .absolute(previous):
            top = previous
        }
        return min(maximum, max(0, top))
    }
}
