import UIKit
import WebKit

/// A web page of the screen in its search: it asks the page's find (`find.js`) what to search and where to go, and
/// tells the session what the page answered.
@MainActor
class WebFindParticipant: FindParticipant {
    let endpoint: WebFindEndpoint
    private weak var session: FindSession?
    /// The search that is on, to be taken up again by a page that was not ready for it.
    private var query = ""
    private var caseSensitive = false
    private(set) var count = 0
    private(set) var current: Int?

    init(endpoint: WebFindEndpoint) {
        self.endpoint = endpoint
        endpoint.onResult = { [weak self] result in self?.handle(result) }
        endpoint.onKey = { [weak self] key in self?.handle(key) }
    }

    /// Whether the page's scripts are loaded, as its owner knows it.
    var readiness: () -> Bool = { true }

    /// Whether the page can take commands yet. A page that cannot says it has nothing, and is asked again when it can.
    var isReady: Bool { endpoint.webView != nil && readiness() }

    // MARK: the session

    /// Takes part in the search of `session` (`nil`: in none).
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
        if !query.isEmpty { endpoint.stop() }
        query = ""
        count = 0
        current = nil
    }

    /// The page can take commands now (or has a new content): the search that is on is made again.
    func pageIsReady() {
        guard session != nil, !query.isEmpty else { return }
        find(query, caseSensitive: caseSensitive)
    }

    // MARK: FindParticipant

    var findPosition: CGFloat? {
        guard let view = endpoint.webView, view.window != nil else { return nil }
        return view.convert(CGPoint.zero, to: nil).y
    }

    func find(_ query: String, caseSensitive: Bool) {
        self.query = query
        self.caseSensitive = caseSensitive
        guard isReady else {
            tell(count: 0, current: nil)
            return
        }
        endpoint.start(query, caseSensitive: caseSensitive) { [weak self] taken in
            // A page that cannot take the command (its scripts are not there yet) has nothing to show.
            if !taken { self?.tell(count: 0, current: nil) }
        }
    }

    func select(_ index: Int?, reveal: Bool) {
        guard isReady, !query.isEmpty else { return }
        endpoint.select(index, navigate: reveal)
    }

    func clearFind() {
        let wasSearching = !query.isEmpty
        query = ""
        count = 0
        current = nil
        if wasSearching, isReady { endpoint.stop() }
    }

    func selectedText() async -> String? {
        guard isReady else { return nil }
        return await endpoint.selection()
    }

    // MARK: answers

    private func tell(count: Int, current: Int?) {
        self.count = count
        self.current = current
        session?.report(self, count: count, current: current)
    }

    private func handle(_ result: WebFindEndpoint.Result) {
        guard !query.isEmpty else { return }
        tell(count: result.total, current: result.current)
        if let rect = result.rect { reveal(rect) }
    }

    /// Brings the hit at `rect` (in the page) into view. A page that scrolls itself did so already.
    func reveal(_ rect: CGRect) {}

    private func handle(_ key: WebFindEndpoint.Key) {
        guard let session else { return }
        switch key.name {
        case .find:
            session.present()
        case .next:
            if key.shift { session.previous() } else { session.next() }
        case .escape:
            session.dismiss()
        }
    }
}

/// A message page: it is as tall as its text and the screen scrolls, so a hit is brought into view by moving the
/// scroll view the page is in.
@MainActor
final class WebPageFind: WebFindParticipant {
    override func reveal(_ rect: CGRect) {
        guard let webView = endpoint.webView else { return }
        FindScrolling.reveal(rect, in: webView)
    }
}

/// A web view that is a document of its own and scrolls itself (a source text, an HTML attachment): its find moves the
/// document, so a hit needs nothing from the screen.
@MainActor
final class WebDocumentFind: WebFindParticipant {
    private let proxy: WebFindMessageProxy

    /// Installs the find into the configuration the document's web view is made with.
    init(installingIn controller: WKUserContentController) {
        let endpoint = WebFindEndpoint(world: WebFindEndpoint.world)
        proxy = WebFindMessageProxy(endpoint: endpoint)
        super.init(endpoint: endpoint)
        WebFindEndpoint.install(in: controller, handler: proxy)
    }

    /// The web view that was made with that configuration.
    func attach(_ view: WKWebView) {
        endpoint.webView = view
    }

    func detach(from controller: WKUserContentController) {
        leave()
        WebFindEndpoint.uninstall(from: controller)
        endpoint.webView = nil
    }

    /// The document was loaded again: the search that is on starts over in it.
    func documentDidLoad() {
        pageIsReady()
    }
}
