import AHMarkdown
import SwiftUI
import UIKit

/// The search of native text: a document drawn by SwiftUI (Markdown, a question, an answer). The text is searched as data
/// (`FindLeaf`s), and each leaf marks its hits when it is drawn (`FindLeafText`), so a hit does not depend on what is
/// on screen at the moment; scrolling to it does, since a text that is not drawn has no place.
@MainActor
@Observable
final class TextFind: FindParticipant {
    /// The marks of one leaf: where the words are in it (offsets in characters), and which of them is the current hit.
    struct Hits: Equatable {
        var ranges: [Range<Int>] = []
        var current: Int?
    }

    /// The marks of every leaf that has a hit. The leaves read their own; nothing else is drawn again.
    private(set) var hits: [FindPath: Hits] = [:]

    @ObservationIgnored private var leaves: [FindLeaf] = []
    /// Every hit in reading order: the leaf it is in and its place there.
    @ObservationIgnored private var flat: [(path: FindPath, index: Int)] = []
    @ObservationIgnored private var current: Int?
    @ObservationIgnored private var query = ""
    @ObservationIgnored private var caseSensitive = false
    /// The search this takes part in.
    @ObservationIgnored private weak var session: FindSession?
    /// The search the owner of this asked to take part in: the same as `session`, but for a text that has not been drawn yet.
    @ObservationIgnored private weak var wanted: FindSession?
    @ObservationIgnored private var probes: [FindPath: [WeakProbe]] = [:]
    /// Whether this takes part only once a leaf of it is in a window. A text of one leaf that is a view of its own (a
    /// `FindableText`) does: SwiftUI can make a second copy of a view that it never puts on screen (the label of a button, at
    /// the accessibility text sizes) and still tell the copy that it appeared, and the copy would find the words again. A
    /// document does not: its leaves are data, and the ones that are not drawn yet are searched all the same.
    @ObservationIgnored private let requiresDrawing: Bool
    /// For a document whose leaves are drawn lazily (a list of lines): brings a leaf into view, drawing it if it has to,
    /// with the point of the leaf (as fractions of its size) to put near the middle of the screen.
    @ObservationIgnored var scroller: ((FindPath, UnitPoint) -> Void)?

    private struct WeakProbe {
        weak var view: UIView?
    }

    init(requiresDrawing: Bool = false) {
        self.requiresDrawing = requiresDrawing
    }

    // MARK: what is searched

    /// The text to search, when it changes (a search that is on is made again over it).
    func setLeaves(_ new: [FindLeaf]) {
        guard new != leaves else { return }
        leaves = new
        if session != nil, !query.isEmpty { recompute() }
    }

    /// Takes part in the search of `newSession` (`nil`: in none).
    func join(_ newSession: FindSession?) {
        wanted = newSession
        reconcile()
    }

    func leave() {
        wanted = nil
        reconcile()
    }

    /// Puts this in the search it is to take part in, and out of the one it is to leave.
    private func reconcile() {
        let target = requiresDrawing && !isDrawn ? nil : wanted
        guard session !== target else { return }
        if let old = session {
            session = nil
            old.unregister(self)
            reset()
        }
        session = target
        target?.register(self)
    }

    private var isDrawn: Bool {
        probes.values.contains { views in views.contains { $0.view?.window != nil } }
    }

    /// A leaf has been put in a window: a text that waited for that can join its search.
    fileprivate func leafDidEnterWindow() {
        guard requiresDrawing, session == nil, wanted != nil else { return }
        reconcile()
    }

    private func reset() {
        query = ""
        flat = []
        current = nil
        if !hits.isEmpty { hits = [:] }
    }

    // MARK: FindParticipant

    var findPosition: CGFloat? {
        for leaf in leaves {
            if let view = probe(for: leaf.path) { return view.convert(CGPoint.zero, to: nil).y }
        }
        return nil
    }

    func find(_ query: String, caseSensitive: Bool) {
        self.query = query
        self.caseSensitive = caseSensitive
        recompute()
    }

    func select(_ index: Int?, reveal: Bool) {
        guard !query.isEmpty else { return }
        let target = index.flatMap { $0 >= 0 && $0 < flat.count ? $0 : nil }
        mark(current: target)
        session?.report(self, count: flat.count, current: current)
        if reveal, let target { bringIntoView(target) }
    }

    func clearFind() {
        reset()
    }

    // MARK: hits

    private func recompute() {
        var fresh: [FindPath: Hits] = [:]
        var list: [(path: FindPath, index: Int)] = []
        if !query.isEmpty {
            for leaf in leaves {
                let ranges = FindMatcher.ranges(
                    of: query, in: leaf.text, caseSensitive: caseSensitive, collapsesWhitespace: leaf.collapsesWhitespace
                )
                guard !ranges.isEmpty else { continue }
                fresh[leaf.path] = Hits(ranges: ranges)
                for index in ranges.indices { list.append((leaf.path, index)) }
                if list.count >= FindMatcher.limit { break }
            }
        }
        flat = list
        // A hit that is still there after the text changed stays the current one.
        if let kept = current, kept < list.count {
            let place = list[kept]
            fresh[place.path]?.current = place.index
        } else {
            current = nil
        }
        hits = fresh
        session?.report(self, count: list.count, current: current)
    }

    /// Makes hit `target` (`nil`: none) the current one, in the marks.
    private func mark(current target: Int?) {
        if let old = current, old < flat.count, hits[flat[old].path]?.current == flat[old].index {
            hits[flat[old].path]?.current = nil
        }
        current = target
        if let target { hits[flat[target].path]?.current = flat[target].index }
    }

    // MARK: scrolling

    func attach(_ view: UIView, to path: FindPath) {
        probes[path, default: []].removeAll { $0.view == nil || $0.view === view }
        probes[path, default: []].append(WeakProbe(view: view))
    }

    func detach(_ view: UIView, from path: FindPath) {
        probes[path]?.removeAll { $0.view == nil || $0.view === view }
        if probes[path]?.isEmpty == true { probes[path] = nil }
    }

    /// The view that stands for a leaf on screen: one that is in a window and has a size (a leaf can be drawn twice, for a
    /// layout that is tried and one that is shown).
    private func probe(for path: FindPath) -> UIView? {
        probes[path]?.compactMap(\.view).last { $0.window != nil && $0.bounds.height > 0 }
    }

    private func bringIntoView(_ target: Int) {
        let place = flat[target]
        guard let leaf = leaves.first(where: { $0.path == place.path }),
              let range = hits[place.path]?.ranges[place.index] else { return }
        let length = max(1, leaf.text.count)
        if let scroller {
            // The row's point that is at the hit's share of the line goes to the same share of the screen's width, which
            // keeps a hit far along a long line on screen.
            scroller(place.path, UnitPoint(x: CGFloat(range.lowerBound) / CGFloat(length), y: 0.4))
            return
        }
        guard let view = probe(for: place.path) else { return }
        let bounds = view.bounds
        var rect = bounds
        // A leaf taller than a few lines: the hit is looked for where it is in proportion to the text, so a hit far down a
        // long code block brings that part of the block into view, not its top.
        if bounds.height > 120 {
            let line: CGFloat = 24
            let y = bounds.height * CGFloat(range.lowerBound) / CGFloat(length)
            rect = CGRect(x: bounds.minX, y: min(bounds.maxY - line, max(bounds.minY, y - line)), width: bounds.width, height: line * 2)
        }
        FindScrolling.reveal(rect, in: view)
    }
}

extension EnvironmentValues {
    /// The native text search of the document being drawn, for its leaves to mark their hits and report where they are.
    @Entry var textFind: TextFind?
}

// MARK: drawing

extension AttributedString {
    /// The text with the hits of a search marked: all of them, and the current one in a stronger colour.
    func marked(_ hits: TextFind.Hits?) -> AttributedString {
        guard let hits, !hits.ranges.isEmpty else { return self }
        var spans: [(range: Range<AttributedString.Index>, current: Bool)] = []
        var cursor = characters.startIndex
        var offset = 0
        for (index, range) in hits.ranges.enumerated() {
            guard range.lowerBound >= offset,
                  let start = characters.index(cursor, offsetBy: range.lowerBound - offset, limitedBy: characters.endIndex),
                  let end = characters.index(start, offsetBy: range.count, limitedBy: characters.endIndex) else { break }
            spans.append((start ..< end, hits.current == index))
            cursor = end
            offset = range.upperBound
        }
        var out = self
        for span in spans {
            out[span.range].backgroundColor = span.current ? FindColors.current : FindColors.all
        }
        return out
    }
}

enum FindColors {
    static let all = Color(.systemYellow).opacity(0.5)
    static let current = Color(.systemOrange).opacity(0.85)
}

/// The text of one leaf of a document, with its hits marked, and a place the search can scroll to.
struct FindLeafText: View {
    let text: AttributedString
    let path: FindPath
    @Environment(\.textFind) private var find

    var body: some View {
        if let find {
            Text(text.marked(find.hits[path]))
                .background(FindProbe(find: find, path: path))
        } else {
            Text(text)
        }
    }
}

/// A plain text (not Markdown) that takes part in the search of its screen as a document of one leaf.
struct FindableText: View {
    let text: String
    /// Drawn inline but excluded from the searchable text.
    var suffix: Text?
    @Environment(\.findSession) private var session
    @State private var find = TextFind(requiresDrawing: true)

    private var content: Text {
        let title = session == nil ? Text(verbatim: text) : Text(AttributedString(text).marked(find.hits[[]]))
        if let suffix { return Text("\(title) \(suffix)") }
        return title
    }

    var body: some View {
        content
            .background {
                if session != nil { FindProbe(find: find, path: []) }
            }
            .onAppear { sync() }
            .onChange(of: text) { sync() }
            .onChange(of: session.map(ObjectIdentifier.init)) { sync() }
            .onDisappear { find.leave() }
    }

    private func sync() {
        find.setLeaves(text.isEmpty ? [] : [FindLeaf(path: [], text: text)])
        find.join(session)
    }
}

/// An invisible view behind a leaf: where the leaf is on screen, for the search to go to.
struct FindProbe: UIViewRepresentable {
    let find: TextFind
    let path: FindPath

    final class ProbeView: UIView {
        weak var find: TextFind?
        var path: FindPath = []

        override func didMoveToWindow() {
            super.didMoveToWindow()
            if window != nil { find?.leafDidEnterWindow() }
        }
    }

    func makeUIView(context: Context) -> ProbeView {
        let view = ProbeView()
        view.isUserInteractionEnabled = false
        view.isAccessibilityElement = false
        view.find = find
        view.path = path
        find.attach(view, to: path)
        return view
    }

    func updateUIView(_ view: ProbeView, context: Context) {
        guard view.path != path || view.find !== find else { return }
        view.find?.detach(view, from: view.path)
        view.find = find
        view.path = path
        find.attach(view, to: path)
    }

    static func dismantleUIView(_ view: ProbeView, coordinator: ()) {
        view.find?.detach(view, from: view.path)
    }
}
