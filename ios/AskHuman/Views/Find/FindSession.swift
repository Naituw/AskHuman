import SwiftUI
import UIKit

/// One thing on a screen that can be searched: a message page, a text, a file. The screen's `FindSession` puts the
/// hits of all of them in one list, in reading order, and moves the current hit through it.
@MainActor
protocol FindParticipant: AnyObject {
    /// Where the participant starts on the screen (points from the top of the window), for putting the hits of
    /// several of them in reading order. `nil` while it is not laid out.
    var findPosition: CGFloat? { get }
    /// Searches again. The participant tells the session what it found with `FindSession.report`, also when it found
    /// nothing, and again whenever the hits change (its content was drawn again, a card finished).
    func find(_ query: String, caseSensitive: Bool)
    /// Makes hit `index` of the participant the current one (`nil`: none of them), bringing it into view when
    /// `reveal`. The participant answers with `FindSession.report`.
    func select(_ index: Int?, reveal: Bool)
    /// The search is over: the participant forgets its hits and draws none.
    func clearFind()
    /// The words selected in the participant, to start a search from them.
    func selectedText() async -> String?
}

extension FindParticipant {
    func selectedText() async -> String? { nil }
}

/// The search of one screen: the bar's state, and the hits of the participants that are on the screen.
///
/// The hits of the participants make one list, in reading order (the order of the participants on the screen, and
/// within a participant its own). The session keeps no hit itself: it knows how many each participant has and which of
/// theirs is current, and asks the participant to move.
@MainActor
@Observable
final class FindSession {
    /// Whether the bar is up.
    private(set) var isPresented = false
    private(set) var query = ""
    private(set) var caseSensitive = false
    /// Bumped to bring the keyboard to the bar again (the shortcut is typed while the bar is up).
    private(set) var focusRequest = 0
    /// How many hits there are in all.
    private(set) var total = 0
    /// Where the current hit is in the list (from 1), or `nil` while none is current.
    private(set) var position: Int?
    /// Whether another screen lies over this one (an attachment's viewer over its page): the keys are not this screen's
    /// then, and its field lets go of the keyboard. Kept by `FindScreens`.
    fileprivate(set) var isCovered = false

    private struct Entry {
        weak var participant: FindParticipant?
        let order: Int
        var count = 0
        /// Whether the participant has answered the search that is on.
        var answered = true
    }

    private struct Selection {
        let id: ObjectIdentifier
        var local: Int
    }

    @ObservationIgnored private var entries: [ObjectIdentifier: Entry] = [:]
    @ObservationIgnored private var registrations = 0
    @ObservationIgnored private var selected: Selection?
    /// Set from the moment the query changes until the first hit is made current.
    @ObservationIgnored private var wantsFirstHit = false
    @ObservationIgnored private var prefill: Task<Void, Never>?

    // MARK: the bar

    /// Brings the bar up (or the keyboard to it when it is up), starting from the words selected on the screen when the
    /// field is empty.
    func present() {
        focusRequest += 1
        guard !isPresented else { return }
        isPresented = true
        if query.isEmpty {
            startFromSelection()
        } else {
            restart()
        }
    }

    func dismiss() {
        guard isPresented else { return }
        isPresented = false
        prefill?.cancel()
        prefill = nil
        wantsFirstHit = false
        selected = nil
        position = nil
        total = 0
        for id in entries.keys {
            entries[id]?.count = 0
            entries[id]?.participant?.clearFind()
        }
    }

    func setQuery(_ text: String) {
        guard text != query else { return }
        query = text
        restart()
    }

    func setCaseSensitive(_ on: Bool) {
        guard on != caseSensitive else { return }
        caseSensitive = on
        restart()
    }

    private func startFromSelection() {
        prefill?.cancel()
        let candidates = ordered().map(\.participant)
        prefill = Task { [weak self] in
            for participant in candidates {
                guard let text = await participant.selectedText(), !text.isEmpty else { continue }
                guard !Task.isCancelled, let self, self.isPresented, self.query.isEmpty else { return }
                self.setQuery(text)
                return
            }
        }
    }

    // MARK: participants

    func register(_ participant: some FindParticipant) {
        let id = ObjectIdentifier(participant)
        guard entries[id] == nil else { return }
        registrations += 1
        entries[id] = Entry(participant: participant, order: registrations)
        // A participant that comes while a search is on (a page that finished loading) joins it.
        if isPresented, !query.isEmpty {
            entries[id]?.answered = false
            participant.find(query, caseSensitive: caseSensitive)
        }
    }

    func unregister(_ participant: some FindParticipant) {
        let id = ObjectIdentifier(participant)
        guard entries.removeValue(forKey: id) != nil else { return }
        if selected?.id == id {
            // The current hit went with the participant (the file was shown another way): the first of what is left, or of
            // what comes next, takes its place.
            selected = nil
            if isPresented, !query.isEmpty { wantsFirstHit = true }
        }
        recount()
        selectFirstHitIfItWaits()
    }

    /// What a participant found: how many hits it has, and which of them is current (`nil`: none). Said again whenever
    /// that changes.
    func report(_ participant: some FindParticipant, count: Int, current: Int?) {
        let id = ObjectIdentifier(participant)
        guard isPresented, entries[id] != nil else { return }
        entries[id]?.count = max(0, count)
        entries[id]?.answered = true
        if let current, current >= 0, current < count {
            // Only one hit is current: the participant that had it before lets go of it.
            if let old = selected, old.id != id { entries[old.id]?.participant?.select(nil, reveal: false) }
            selected = Selection(id: id, local: current)
        } else if selected?.id == id {
            selected = nil
        }
        recount()
        selectFirstHitIfItWaits()
    }

    // MARK: moving

    func next() { step(by: 1) }
    func previous() { step(by: -1) }

    private func step(by delta: Int) {
        guard isPresented, total > 0 else { return }
        wantsFirstHit = false
        let target: Int
        if let from = globalIndex(of: selected) {
            target = ((from + delta) % total + total) % total
        } else {
            target = delta > 0 ? 0 : total - 1
        }
        select(global: target, reveal: true)
    }

    private func select(global: Int, reveal: Bool) {
        var start = 0
        for item in ordered() {
            let id = ObjectIdentifier(item.participant)
            let count = entries[id]?.count ?? 0
            if global < start + count {
                if let old = selected, old.id != id { entries[old.id]?.participant?.select(nil, reveal: false) }
                selected = Selection(id: id, local: global - start)
                position = global + 1
                item.participant.select(global - start, reveal: reveal)
                return
            }
            start += count
        }
    }

    /// The first hit of the list becomes the current one as soon as it is known: when every participant before the first
    /// that has a hit has answered (one that comes later cannot change which hit is first).
    private func selectFirstHitIfItWaits() {
        guard wantsFirstHit, total > 0 else { return }
        var start = 0
        for item in ordered() {
            guard let entry = entries[ObjectIdentifier(item.participant)] else { continue }
            if !entry.answered { return }
            if entry.count > 0 {
                wantsFirstHit = false
                // A participant that kept its own current hit through a redraw leaves it be.
                if selected == nil { select(global: start, reveal: true) }
                return
            }
            start += entry.count
        }
    }

    private func restart() {
        prefill?.cancel()
        selected = nil
        position = nil
        guard isPresented else { return }
        guard !query.isEmpty else {
            wantsFirstHit = false
            total = 0
            for id in entries.keys {
                entries[id]?.count = 0
                entries[id]?.participant?.clearFind()
            }
            return
        }
        wantsFirstHit = true
        for id in entries.keys { entries[id]?.answered = false }
        let search = query
        let exact = caseSensitive
        for entry in entries.values { entry.participant?.find(search, caseSensitive: exact) }
        recount()
    }

    // MARK: the list

    private func ordered() -> [(participant: any FindParticipant, order: Int)] {
        let live = entries.values.compactMap { entry in entry.participant.map { (participant: $0, order: entry.order) } }
        return live.sorted { lhs, rhs in
            let l = lhs.participant.findPosition ?? .greatestFiniteMagnitude
            let r = rhs.participant.findPosition ?? .greatestFiniteMagnitude
            if abs(l - r) > 0.5 { return l < r }
            return lhs.order < rhs.order
        }
    }

    private func globalIndex(of selection: Selection?) -> Int? {
        guard let selection else { return nil }
        var start = 0
        for item in ordered() {
            let id = ObjectIdentifier(item.participant)
            let count = entries[id]?.count ?? 0
            if id == selection.id { return selection.local < count ? start + selection.local : nil }
            start += count
        }
        return nil
    }

    private func recount() {
        total = entries.values.reduce(0) { $0 + $1.count }
        position = globalIndex(of: selected).map { $0 + 1 }
    }
}

extension EnvironmentValues {
    /// The search of the screen, when the screen has one.
    @Entry var findSession: FindSession?
}

/// The screens on show that have a search, the one that came last on top. The system hands a key to a screen even when
/// another lies over it (the shortcuts of a page keep answering under the viewer of its attachment), so each screen passes
/// the keys on to the one on top.
@MainActor
enum FindScreens {
    private struct Screen {
        let id: UUID
        /// `nil` for a screen that lies over the others without a search of its own: the keys go nowhere then.
        weak var session: FindSession?
        let searchable: Bool
    }

    private static var screens: [Screen] = []

    /// The search that takes the keys.
    static var top: FindSession? {
        guard let last = screens.last, last.searchable else { return nil }
        return last.session
    }

    static func appear(_ id: UUID, session: FindSession?) {
        screens.removeAll { $0.id == id }
        screens.append(Screen(id: id, session: session, searchable: session != nil))
        refresh()
    }

    static func disappear(_ id: UUID) {
        screens.removeAll { $0.id == id }
        refresh()
    }

    private static func refresh() {
        screens.removeAll { $0.searchable && $0.session == nil }
        for (index, screen) in screens.enumerated() { screen.session?.isCovered = index != screens.count - 1 }
    }
}
