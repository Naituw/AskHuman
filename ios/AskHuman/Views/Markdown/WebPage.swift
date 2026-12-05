import os
import SwiftUI
import UIKit
import WebKit
import AHCore

private let logger = Logger(subsystem: "com.naituw.humaninloop.ios", category: "web-markdown")

/// The `WKWebView` behind `WebMarkdownView`: loads the bundled page (`Resources/WebMarkdown`), hands it
/// the text, and follows what it reports. The page has no other way to reach the app than the script
/// messages below, and no way out to the network or to other pages.
struct WebPage: UIViewRepresentable {
    let text: String
    let typeSize: DynamicTypeSize
    /// Seconds the page may take to say anything before it is given up.
    let timeout: Double
    @Binding var height: CGFloat
    @Binding var phase: WebPhase
    /// A link was tapped on the page.
    let onLink: (URL) -> Void
    /// The text was laid out for the first time.
    let onSettled: () -> Void
    @Environment(\.expandMarkdownBlock) var onExpand
    /// Set for the message of a request that takes notes (see `notes.js`); `nil` is a page that only shows its text.
    var notes: MessageNotes?
    /// The notes the page draws, and the passage a note is being written on (read by `WebMarkdownView`, so that a
    /// change of either draws the view again).
    var noteList: [NotesPage.Note] = []
    var pending: NotesPage.Anchor?

    /// What the page may tell the app (see `render.js` and `notes.js`); `log` only ever lands in the system log.
    fileprivate static let messages = [
        "ready", "height", "rendered", "copy", "expand", "failed", "log", "selection", "noteTap", "notes",
    ]

    /// Passes the page's script errors and policy violations on to the log, from before any of its own
    /// scripts run (a page that cannot start leaves no other trace).
    fileprivate static let diagnostics = WKUserScript(
        source: """
        (function () {
          function log(text) { try { window.webkit.messageHandlers.log.postMessage(String(text).slice(0, 500)); } catch (e) {} }
          window.addEventListener('error', function (e) { log('script error: ' + e.message + ' (' + (e.filename || '').split('/').pop() + ':' + e.lineno + ')'); });
          document.addEventListener('securitypolicyviolation', function (e) { log('blocked by the page policy: ' + e.violatedDirective + ' ' + (e.blockedURI || '').slice(0, 80)); });
        })();
        """,
        injectionTime: .atDocumentStart,
        forMainFrameOnly: true
    )

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeUIView(context: Context) -> WKWebView {
        let coordinator = context.coordinator
        let controller = WKUserContentController()
        let proxy = ScriptProxy(coordinator)
        for name in Self.messages { controller.add(proxy, name: name) }
        controller.addUserScript(Self.diagnostics)
        let configuration = WKWebViewConfiguration()
        configuration.userContentController = controller
        // Nothing the page does is kept: no cookies, no cache on disk.
        configuration.websiteDataStore = .nonPersistent()
        let view = AnnotatingWebView(frame: .zero, configuration: configuration)
        view.offer = { [weak coordinator] in coordinator?.menuOffer() }
        view.choose = { [weak coordinator] offer in coordinator?.choose(offer) }
        view.isOpaque = false
        view.backgroundColor = .clear
        let scroll = view.scrollView
        scroll.backgroundColor = .clear
        // The screen scrolls, not the page: its height is that of its text.
        scroll.isScrollEnabled = false
        scroll.bounces = false
        scroll.contentInsetAdjustmentBehavior = .never
        view.allowsLinkPreview = false
        view.navigationDelegate = coordinator
        #if DEBUG
        view.isInspectable = true
        #endif
        coordinator.attach(view, page: self)
        return view
    }

    func updateUIView(_ view: WKWebView, context: Context) {
        context.coordinator.update(self)
    }

    static func dismantleUIView(_ view: WKWebView, coordinator: Coordinator) {
        coordinator.close(view)
    }

    // MARK: coordinator

    @MainActor
    final class Coordinator: NSObject, WKNavigationDelegate {
        private weak var webView: WKWebView?
        private var page: WebPage?
        private var ready = false
        private var drawn: (text: String, typeSize: DynamicTypeSize)?
        /// How often the page was loaded again after its web content process ended.
        private var reloads = 0
        private var watchdog: Task<Void, Never>?
        /// What the page was last told about notes: the list, and the passage being written on. A page that is
        /// loaded again knows neither.
        private var sentNotes: [NotesPage.Note] = []
        private var sentPending: NotesPage.Anchor?

        /// Text a copy button may hand over, in UTF-16 units (a code block is far smaller than this).
        private static let copyLimit = 1_000_000

        func attach(_ view: WKWebView, page: WebPage) {
            webView = view
            self.page = page
            page.notes?.host.page = self
            load()
        }

        func update(_ page: WebPage) {
            self.page = page
            page.notes?.host.page = self
            renderIfNeeded()
            pushNotes()
        }

        func close(_ view: WKWebView) {
            watchdog?.cancel()
            view.stopLoading()
            view.navigationDelegate = nil
            view.configuration.userContentController.removeAllScriptMessageHandlers()
        }

        private func load() {
            guard let webView else { return }
            ready = false
            drawn = nil
            sentNotes = []
            sentPending = nil
            guard let directory = WebAssets.directory else {
                fail("the page is not part of the app")
                return
            }
            logger.notice("loading the page (load \(self.reloads + 1))")
            webView.loadFileURL(directory.appendingPathComponent("index.html"), allowingReadAccessTo: directory)
            // A page that says nothing is not waited for: the native renderer takes over.
            watchdog?.cancel()
            let timeout = page?.timeout ?? 5
            watchdog = Task { [weak self] in
                try? await Task.sleep(for: .seconds(timeout))
                guard !Task.isCancelled else { return }
                self?.fail("the page did not draw within \(timeout) seconds")
            }
        }

        private func renderIfNeeded() {
            guard ready, let page, let webView else { return }
            if let drawn, drawn.text == page.text, drawn.typeSize == page.typeSize { return }
            drawn = (page.text, page.typeSize)
            logger.notice("drawing \(page.text.count) characters")
            let script = "AH.render(\(WebStrings.literal(page.text)), {strings: \(WebStrings.words), blockLimit: \(Self.copyLimit)})"
            // (Not the async variant: it traps when the script's result is `undefined`, as `render`'s is.)
            webView.evaluateJavaScript(script) { [weak self] _, error in
                if let error { self?.fail("the page could not be told the text: \(error.localizedDescription)") }
            }
        }

        // MARK: notes (see `notes.js`)

        /// Tells the page the notes it is to draw and the passage a note is being written on, when they are not
        /// what it was told last. (Called with every update of the view, which happens far more often than they change.)
        private func pushNotes() {
            guard ready, let page, let webView else { return }
            if sentNotes != page.noteList {
                sentNotes = page.noteList
                webView.evaluateJavaScript(NotesPage.setNotes(page.noteList), completionHandler: nil)
            }
            if sentPending != page.pending {
                sentPending = page.pending
                webView.evaluateJavaScript(NotesPage.setPending(page.pending), completionHandler: nil)
            }
        }

        /// What the selection menu offers for the passage the page last said was selected.
        func menuOffer() -> NotesPage.Offer? {
            guard let notes = page?.notes else { return nil }
            return notes.composer.annotationOffer(for: notes.host.selection)
        }

        /// The person chose the menu's entry.
        func choose(_ offer: NotesPage.Offer) {
            page?.notes?.host.begin(offer)
        }

        func clearSelection() {
            webView?.evaluateJavaScript(NotesPage.clearSelection, completionHandler: nil)
        }

        /// Brings the passage of a note into view, and makes it flash once it is there.
        ///
        /// The page does not scroll (its height is that of its text); the screen does, so the page says where the
        /// passage is in it and the scroll view around the web view is moved to put that spot a little below the top of
        /// what can be seen. (A `ScrollViewProxy` needs a view to scroll to, and the passage is not one.)
        func reveal(_ id: Int) async {
            guard ready, let webView, let top = await position(of: id) else { return }
            if let scroll = Self.scrollView(above: webView) {
                let passage = webView.convert(CGPoint(x: 0, y: top), to: scroll).y
                let target = Self.offset(showing: passage, in: scroll)
                if abs(scroll.contentOffset.y - target) > 1 {
                    let animated = !UIAccessibility.isReduceMotionEnabled
                    scroll.setContentOffset(CGPoint(x: scroll.contentOffset.x, y: target), animated: animated)
                    // The flash is for the eye once the passage is where it is looked for, not on its way there.
                    if animated { try? await Task.sleep(for: .milliseconds(450)) }
                }
            }
            _ = try? await webView.evaluateJavaScript(NotesPage.flash(id))
        }

        /// Where a note's passage starts, in points below the top of the page; `nil` when the page has no such passage.
        private func position(of id: Int) async -> CGFloat? {
            guard let webView else { return nil }
            return await withCheckedContinuation { continuation in
                webView.evaluateJavaScript(NotesPage.locate(id)) { result, _ in
                    // The page answers with a number whatever happens: -1 is "not there".
                    guard let value = (result as? NSNumber)?.doubleValue, value.isFinite, value >= 0 else {
                        continuation.resume(returning: nil)
                        return
                    }
                    continuation.resume(returning: CGFloat(value))
                }
            }
        }

        /// The scroll view the screen is in (not the web view's own, which is inside it and does not scroll).
        private static func scrollView(above view: UIView) -> UIScrollView? {
            var ancestor = view.superview
            while let parent = ancestor {
                if let scroll = parent as? UIScrollView { return scroll }
                ancestor = parent.superview
            }
            return nil
        }

        /// The scroll offset that puts the point `y` (in the content of `scroll`) about a third of the way down the part of
        /// it that can be seen: under the navigation bar and above the bottom bar. Kept within what the content allows.
        private static func offset(showing y: CGFloat, in scroll: UIScrollView) -> CGFloat {
            let inset = scroll.adjustedContentInset
            let visible = scroll.bounds.height - inset.top - inset.bottom
            let lowest = -inset.top
            let highest = max(lowest, scroll.contentSize.height - scroll.bounds.height + inset.bottom)
            return min(highest, max(lowest, y - inset.top - visible * 0.3))
        }

        /// Gives the page up: the native renderer draws the text from now on. (Not done inside a view
        /// update, which is where this may be called from.)
        private func fail(_ reason: String) {
            watchdog?.cancel()
            logger.notice("using the native renderer: \(reason, privacy: .public)")
            Task { [weak self] in self?.page?.phase = .failed }
        }

        fileprivate func handle(_ name: String, body: Any) {
            switch name {
            case "ready":
                logger.notice("the page is ready")
                ready = true
                renderIfNeeded()
                pushNotes()
            case "height":
                report(body, settled: false)
            case "rendered":
                report(body, settled: true)
            case "copy":
                copy(body)
            case "expand":
                if let page, let item = WideBlockItem(message: body, limit: Self.copyLimit, pageText: page.text) {
                    page.onExpand(item)
                }
            case "failed":
                fail("the page said so: \(body)")
            case "log":
                logger.notice("page: \(String(describing: body), privacy: .public)")
            case "selection":
                page?.notes?.host.selection = NotesPage.selection(from: body)
            case "noteTap":
                // A tap on a note's highlight changes that note.
                if let notes = page?.notes, let id = NotesPage.noteID(from: body), notes.composer.annotation(id: id) != nil {
                    notes.host.beginEdit(id)
                }
            case "notes":
                page?.notes?.composer.applyAnnotationPositions(NotesPage.positions(from: body))
            default:
                break
            }
        }

        private func report(_ body: Any, settled: Bool) {
            watchdog?.cancel()
            guard let page, let value = (body as? NSNumber)?.doubleValue, value.isFinite else { return }
            #if DEBUG
            if let fixture = AppEnvironment.current?.sessionPageFixture,
               fixture.hold(page.text, settled: settled, deliver: { self.applyHeight(value, to: page, settled: settled) }) { return }
            #endif
            applyHeight(value, to: page, settled: settled)
        }

        private func applyHeight(_ value: Double, to page: WebPage, settled: Bool) {
            let height = CGFloat(min(max(value, 0), Double(WebHeights.limit)))
            logger.notice("\(settled ? "laid out" : "height"): \(Int(height)) pt")
            if abs(page.height - height) > 0.5 { page.height = height }
            WebHeights.store(height, text: page.text)
            if page.phase == .loading { page.phase = .shown }
            if settled { page.onSettled() }
        }

        private func copy(_ body: Any) {
            guard let text = body as? String, text.utf16.count <= Self.copyLimit else { return }
            UIPasteboard.general.string = text
            UIImpactFeedbackGenerator(style: .light).impactOccurred()
        }

        // MARK: WKNavigationDelegate

        func webView(
            _ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction
        ) async -> WKNavigationActionPolicy {
            if navigationAction.navigationType == .linkActivated {
                if let url = navigationAction.request.url { page?.onLink(url) }
                return .cancel
            }
            // The only other thing the page may do is to be loaded (again, if its process was lost).
            guard let url = navigationAction.request.url, url.isFileURL, url.lastPathComponent == "index.html" else {
                return .cancel
            }
            return .allow
        }

        func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
            guard reloads < 2 else {
                fail("the web content process kept ending")
                return
            }
            reloads += 1
            load()
        }

        func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
            fail("the page did not load: \(error.localizedDescription)")
        }

        func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
            fail("the page did not load: \(error.localizedDescription)")
        }
    }
}

extension WebPage.Coordinator: AnnotationPage {}

/// Script messages keep their handler alive; this one lets go of the page's coordinator.
@MainActor
private final class ScriptProxy: NSObject, WKScriptMessageHandler {
    weak var target: WebPage.Coordinator?

    init(_ target: WebPage.Coordinator) { self.target = target }

    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        target?.handle(message.name, body: message.body)
    }
}

/// Where the page is in the app.
private enum WebAssets {
    /// The `WebMarkdown` folder of the app bundle (a folder reference, so that it keeps its shape).
    static var directory: URL? { Bundle.main.url(forResource: "WebMarkdown", withExtension: nil) }
}

/// What the app tells the page.
enum WebStrings {
    /// `value` as a JavaScript string literal.
    static func literal(_ value: String) -> String {
        guard let data = try? JSONEncoder().encode(value), let text = String(data: data, encoding: .utf8) else { return "\"\"" }
        return text
    }

    /// The words the page shows itself (the copy button's label, the diagram's buttons and notes), in
    /// the phone's language, as a JavaScript object literal.
    static var words: String {
        let words: [String: String] = [
            "copy": String(localized: "Copy"),
            "wrap": String(localized: "Wrap"),
            "card": String(localized: "Card"),
            "table": String(localized: "Table"),
            "expand": String(localized: "Expand"),
            "code": String(localized: "Code"),
            "tableSize": String(localized: "%lld × %lld"),
            "showSource": String(localized: "Show Mermaid source"),
            "showDiagram": String(localized: "Show diagram"),
            "drawing": String(localized: "Rendering diagram…"),
            "tooMany": String(localized: "Diagram limit reached; showing source"),
            "tooLarge": String(localized: "Diagram exceeds the safety limit; showing source"),
            "failed": String(localized: "Diagram could not be rendered; showing source"),
            "unavailable": String(localized: "Diagrams cannot be drawn here; showing source"),
        ]
        guard let data = try? JSONEncoder().encode(words), let text = String(data: data, encoding: .utf8) else { return "{}" }
        return text
    }
}
