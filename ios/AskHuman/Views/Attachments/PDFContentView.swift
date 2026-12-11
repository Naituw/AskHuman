import PDFKit
import SwiftUI
import UIKit

/// A PDF file, read in the app's own viewer so that its text can be searched (the system viewer has no search of ours):
/// the pages scroll one after another, and the words of a search are marked on them.
struct PDFContent: View {
    let url: URL
    @Environment(\.findSession) private var findSession
    /// Whether PDFKit can show the file as it is. A file it cannot open, or one that asks for a password, is left to the system
    /// viewer, which can ask for it (the search has nothing to look in then).
    @State private var readable = true

    var body: some View {
        Group {
            if readable {
                PDFKitView(url: url, session: findSession)
                    // Under the home indicator, but not under the keyboard of the search bar, which would cover the hits.
                    .ignoresSafeArea(.container, edges: .bottom)
                    .accessibilityIdentifier("asset-pdf")
            } else {
                QuickLookPreview(url: url).ignoresSafeArea(edges: .bottom)
            }
        }
        .task(id: url) {
            readable = PDFDocument(url: url).map { !$0.isLocked } ?? false
        }
    }
}

private struct PDFKitView: UIViewRepresentable {
    let url: URL
    let session: FindSession?

    func makeCoordinator() -> PDFFind { PDFFind() }

    func makeUIView(context: Context) -> PDFView {
        let view = PDFView()
        view.autoScales = true
        view.displayMode = .singlePageContinuous
        view.displayDirection = .vertical
        view.backgroundColor = .clear
        view.document = PDFDocument(url: url)
        context.coordinator.attach(view)
        return view
    }

    func updateUIView(_ view: PDFView, context: Context) {
        if view.document?.documentURL != url {
            view.document = PDFDocument(url: url)
            context.coordinator.documentChanged()
        }
        context.coordinator.join(session)
    }

    static func dismantleUIView(_ view: PDFView, coordinator: PDFFind) {
        coordinator.leave()
    }
}

/// The search of a PDF: the text of its pages is searched by PDFKit, which marks the hits on the pages and scrolls to them.
@MainActor
final class PDFFind: NSObject, FindParticipant, PDFDocumentDelegate {
    private weak var view: PDFView?
    private weak var session: FindSession?
    private var query = ""
    private var caseSensitive = false
    private var matches: [PDFSelection] = []
    private var current: Int?
    /// Bumped for every search, so that the matches of one that was left behind are not taken for the new one's.
    private var generation = 0

    private static let allColor = UIColor.systemYellow.withAlphaComponent(0.5)
    private static let currentColor = UIColor.systemOrange.withAlphaComponent(0.85)

    func attach(_ view: PDFView) {
        self.view = view
    }

    func join(_ newSession: FindSession?) {
        guard session !== newSession else { return }
        leave()
        session = newSession
        newSession?.register(self)
    }

    func leave() {
        guard let session else { return }
        self.session = nil
        session.unregister(self)
        reset()
    }

    /// The file was replaced: what was found in the old one is gone.
    func documentChanged() {
        guard session != nil, !query.isEmpty else { return }
        find(query, caseSensitive: caseSensitive)
    }

    private func reset() {
        generation += 1
        view?.document?.cancelFindString()
        query = ""
        matches = []
        current = nil
        view?.highlightedSelections = nil
        view?.clearSelection()
    }

    // MARK: FindParticipant

    var findPosition: CGFloat? {
        guard let view, view.window != nil else { return nil }
        return view.convert(CGPoint.zero, to: nil).y
    }

    func find(_ query: String, caseSensitive: Bool) {
        self.query = query
        self.caseSensitive = caseSensitive
        generation += 1
        matches = []
        current = nil
        view?.highlightedSelections = nil
        view?.clearSelection()
        guard let document = view?.document else {
            session?.report(self, count: 0, current: nil)
            return
        }
        document.cancelFindString()
        document.delegate = self
        document.beginFindString(query, withOptions: caseSensitive ? [] : [.caseInsensitive])
    }

    func select(_ index: Int?, reveal: Bool) {
        guard let view, !query.isEmpty else { return }
        if let old = current, matches.indices.contains(old) { matches[old].color = Self.allColor }
        guard let index, matches.indices.contains(index) else {
            current = nil
            view.highlightedSelections = matches
            session?.report(self, count: matches.count, current: nil)
            return
        }
        current = index
        matches[index].color = Self.currentColor
        // The marks are set again so that the page draws the new colours.
        view.highlightedSelections = matches
        if reveal { view.go(to: matches[index]) }
        session?.report(self, count: matches.count, current: index)
    }

    func clearFind() {
        reset()
    }

    func selectedText() async -> String? {
        view?.currentSelection?.string
    }

    // MARK: PDFDocumentDelegate

    nonisolated func documentDidFindMatch(_ notification: Notification) {
        guard let selection = notification.userInfo?["PDFDocumentFoundSelection"] as? PDFSelection else { return }
        // PDFKit says so on the main thread, where the document was asked to search.
        nonisolated(unsafe) let found = selection
        MainActor.assumeIsolated { took(found) }
    }

    nonisolated func documentDidEndDocumentFind(_ notification: Notification) {
        MainActor.assumeIsolated { finished() }
    }

    private func took(_ selection: PDFSelection) {
        guard !query.isEmpty, matches.count < 50_000 else { return }
        // A copy: the document reuses the selection it hands out while it goes on.
        guard let copy = selection.copy() as? PDFSelection else { return }
        copy.color = Self.allColor
        matches.append(copy)
    }

    private func finished() {
        guard !query.isEmpty else { return }
        view?.highlightedSelections = matches
        session?.report(self, count: matches.count, current: current)
    }
}
