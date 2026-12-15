import os
import SwiftUI
import UIKit
import WebKit
import AHCore
import AHProtocol

private let logger = Logger(subsystem: "com.naituw.humaninloop.ios", category: "web-markdown")

/// Small main-actor pool of prewarmed `AnnotatingWebView` instances (at most one idle view) so
/// switching Markdown cards reuses an already-loaded `index.html` + JS runtime instead of paying
/// ~200–350 ms of WebContent bootstrap and script parsing on every screen transition.
@MainActor
final class WebViewPool {
    static let shared = WebViewPool()

    /// Keep one idle view warmed so grouped visits (which hold up to 4 active views) stay bounded.
    private static let maxIdle = 1
    private var idle: [PooledWebView] = []
    private var nextLeaseID: UInt64 = 0
    private var memoryObserver: NSObjectProtocol?

    private init() {
        memoryObserver = NotificationCenter.default.addObserver(
            forName: UIApplication.didReceiveMemoryWarningNotification, object: nil, queue: .main
        ) { [weak self] _ in
            Task { @MainActor in self?.purgeIdle() }
        }
    }

    /// Warms one idle WebView once the initial UI is usable so the first Markdown card renders fast.
    func prewarm() {
        guard idle.isEmpty, WebAssets.directory != nil else { return }
        let entry = makeEntry()
        idle.append(entry)
        entry.loadIndex()
    }

    /// Purges all idle pooled views (e.g. under memory pressure).
    func purgeIdle() {
        let views = idle
        idle.removeAll()
        for entry in views {
            entry.destroy()
        }
    }

    func checkout(for coordinator: WebPage.Coordinator) -> (entry: PooledWebView, leaseID: UInt64) {
        nextLeaseID &+= 1
        let leaseID = nextLeaseID
        let entry: PooledWebView
        if let index = idle.lastIndex(where: { !$0.terminated }) {
            entry = idle.remove(at: index)
        } else {
            purgeIdle()
            entry = makeEntry()
        }
        entry.bind(coordinator: coordinator, leaseID: leaseID)
        return (entry, leaseID)
    }

    func checkIn(_ entry: PooledWebView, leaseID: UInt64, reusable: Bool = true) {
        guard entry.leaseID == leaseID else { return }
        nextLeaseID &+= 1
        entry.unbind(nextLeaseID: nextLeaseID)
        entry.webView.removeFromSuperview()
        guard reusable, entry.isReady, !entry.terminated, idle.count < Self.maxIdle else {
            entry.destroy()
            return
        }
        entry.webView.scrollView.setContentOffset(.zero, animated: false)
        if entry.webView.scrollView.zoomScale != 1 {
            entry.webView.scrollView.zoomScale = 1
        }
        let resetLease = entry.leaseID
        entry.webView.evaluateJavaScript("window.AH && typeof window.AH.reset === 'function' ? window.AH.reset() : 0") { [weak self] result, error in
            Task { @MainActor in
                guard let self, entry.leaseID == resetLease else { return }
                let ok = error == nil && (result as? NSNumber)?.intValue == 1
                if ok, !entry.terminated, self.idle.count < Self.maxIdle {
                    self.idle.append(entry)
                } else {
                    entry.destroy()
                }
            }
        }
    }

    fileprivate func evictIdle(_ entry: PooledWebView) {
        if let idx = idle.firstIndex(where: { $0 === entry }) {
            idle.remove(at: idx)
            entry.destroy()
        }
    }

    private func makeEntry() -> PooledWebView {
        let controller = WKUserContentController()
        let scriptProxy = ScriptProxy()
        for name in WebPage.messages { controller.add(scriptProxy, name: name) }
        controller.addScriptMessageHandler(scriptProxy, contentWorld: .page, name: "drawDiagram")
        controller.addScriptMessageHandler(scriptProxy, contentWorld: .page, name: "documentThumbnail")
        controller.addUserScript(WebPage.diagnostics)
        controller.addUserScript(WKUserScript(
            source: AnnotatableHtmlWebView.annotatorScriptSource, injectionTime: .atDocumentStart, forMainFrameOnly: true
        ))
        let configuration = WKWebViewConfiguration()
        configuration.userContentController = controller
        // Nothing the page does is kept: no cookies, no cache on disk.
        configuration.websiteDataStore = .nonPersistent()
        let htmlScheme = HtmlSandboxSchemeHandler()
        configuration.setURLSchemeHandler(htmlScheme, forURLScheme: "ah-html")
        let view = AnnotatingWebView(frame: .zero, configuration: configuration)
        view.isOpaque = false
        view.backgroundColor = .clear
        let scroll = view.scrollView
        scroll.backgroundColor = .clear
        // The screen scrolls, not the page: its height is that of its text.
        scroll.isScrollEnabled = false
        scroll.bounces = false
        scroll.contentInsetAdjustmentBehavior = .never
        view.allowsLinkPreview = false
        #if DEBUG
        view.isInspectable = true
        #endif
        let navProxy = NavigationProxy()
        view.navigationDelegate = navProxy
        let entry = PooledWebView(webView: view, scriptProxy: scriptProxy, navProxy: navProxy, htmlScheme: htmlScheme)
        scriptProxy.entry = entry
        navProxy.entry = entry
        return entry
    }
}

@MainActor
final class PooledWebView {
    let webView: AnnotatingWebView
    let scriptProxy: ScriptProxy
    let navProxy: NavigationProxy
    let htmlScheme: HtmlSandboxSchemeHandler
    var leaseID: UInt64 = 0
    var isReady = false
    var isLoading = false
    var terminated = false

    init(webView: AnnotatingWebView, scriptProxy: ScriptProxy, navProxy: NavigationProxy, htmlScheme: HtmlSandboxSchemeHandler) {
        self.webView = webView
        self.scriptProxy = scriptProxy
        self.navProxy = navProxy
        self.htmlScheme = htmlScheme
    }

    func bind(coordinator: WebPage.Coordinator, leaseID: UInt64) {
        self.leaseID = leaseID
        scriptProxy.target = coordinator
        scriptProxy.leaseID = leaseID
        navProxy.target = coordinator
        navProxy.leaseID = leaseID
        webView.offer = { [weak coordinator, weak self] in
            guard let self, self.leaseID == leaseID else { return nil }
            return coordinator?.menuOffer(for: leaseID)
        }
        webView.choose = { [weak coordinator, weak self] offer in
            guard let self, self.leaseID == leaseID else { return }
            coordinator?.choose(offer, for: leaseID)
        }
    }

    func unbind(nextLeaseID: UInt64) {
        self.leaseID = nextLeaseID
        scriptProxy.target = nil
        scriptProxy.leaseID = nextLeaseID
        navProxy.target = nil
        navProxy.leaseID = nextLeaseID
        webView.offer = nil
        webView.choose = nil
        htmlScheme.clear()
    }

    func loadIndex() {
        guard let directory = WebAssets.directory else { return }
        isReady = false
        isLoading = true
        terminated = false
        webView.loadFileURL(directory.appendingPathComponent("index.html"), allowingReadAccessTo: directory)
    }

    func destroy() {
        terminated = true
        isReady = false
        isLoading = false
        scriptProxy.target = nil
        navProxy.target = nil
        webView.offer = nil
        webView.choose = nil
        htmlScheme.clear()
        webView.stopLoading()
        webView.navigationDelegate = nil
        webView.configuration.userContentController.removeAllScriptMessageHandlers()
    }
}

private extension EnvironmentValues {
    // A sticky cell must cover moving text even though the web view itself is transparent.
    var tableSurface: String {
        guard let overlay = cardOverlay?.resolve(in: self) else { return "" }
        let rgb = "rgb(\(overlay.red * 255) \(overlay.green * 255) \(overlay.blue * 255))"
        return "color-mix(in srgb, \(rgb) \(overlay.opacity * 100)%, var(--surface))"
    }
}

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
    @Environment(AppStore.self) var store: AppStore?
    /// The search of the screen the page is on, which it takes part in (see `Find/`).
    @Environment(\.findSession) var findSession
    @Environment(\.inlineFiles) var inlineFiles
    @Environment(\.colorScheme) var colorScheme
    var imageViewport: CGRect = .zero
    @Environment(\.tableSurface) var tableSurface
    /// Set for the message of a request that takes notes (see `notes.js`); `nil` is a page that only shows its text.
    var notes: MessageNotes?
    /// The notes the page draws, and the passage a note is being written on (read by `WebMarkdownView`, so that a
    /// change of either draws the view again).
    var noteList: [NotesPage.Note] = []
    var pending: NotesPage.Anchor?
    var allowsHtmlAnnotations: Bool = false
    var htmlAnnotationCounts: [String: Int] = [:]
    /// How the todos the text links to stand, by id (`TodoRefs.words`): the page draws each link as a chip of that look.
    var todoRefs: [String: String] = [:]

    /// What the page may tell the app (see `render.js` and `notes.js`); `log` only ever lands in the system log.
    fileprivate static let messages = [
        "ready", "height", "rendered", "copy", "expand", "openLink", "openInlineAsset", "registerHtml", "htmlSelection", "htmlBlocks", "failed", "log", "selection", "noteTap", "notes", "find",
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
        let (entry, leaseID) = WebViewPool.shared.checkout(for: coordinator)
        coordinator.attach(entry, leaseID: leaseID, page: self)
        return entry.webView
    }

    func updateUIView(_ view: WKWebView, context: Context) {
        context.coordinator.update(self)
    }

    static func dismantleUIView(_ view: WKWebView, coordinator: Coordinator) {
        coordinator.close()
    }

    // MARK: coordinator

    @MainActor
    final class Coordinator: NSObject {
        private var entry: PooledWebView?
        private var leaseID: UInt64 = 0
        private var renderRevision: UInt64 = 0
        private let diagrams = MermaidRenderer()
        private var page: WebPage?
        private var ready = false
        private var failed = false
        private var sentImageViewport: CGRect?
        private var drawn: (text: String, dark: Bool, typeSize: DynamicTypeSize, files: [InlineAssetRef]?, projectFileLinks: Bool, todoRefs: [String: String], tableSurface: String)?
        /// How often the page was loaded again after its web content process ended.
        private var reloads = 0
        private var watchdog: Task<Void, Never>?
        /// What the page was last told about notes: the list, and the passage being written on. A page that is
        /// loaded again knows neither.
        private var sentNotes: [NotesPage.Note] = []
        private var sentPending: NotesPage.Anchor?
        private var hasHtmlSelection = false
        private var sentAllowsHtmlAnnotations = false
        private var sentInlineCounts: [String: Int] = [:]
        private var sentHtmlAnnotationCounts: [String: Int] = [:]
        /// The buttons on the auto HTML previews of the page (`HtmlPreviewControls.swift`), made when the page first says
        /// where a preview is.
        private var htmlOverlay: HtmlPreviewOverlay?

        private var webView: WKWebView? { entry?.webView }
        /// The page's part in the search of its screen.
        let finder = WebPageFind(endpoint: WebFindEndpoint(world: .page))

        /// Text a copy button may hand over, in UTF-16 units (a code block is far smaller than this).
        private static let copyLimit = 1_000_000

        func attach(_ entry: PooledWebView, leaseID: UInt64, page: WebPage) {
            self.entry = entry
            self.leaseID = leaseID
            self.page = page
            page.notes?.host.page = self
            finder.endpoint.webView = entry.webView
            finder.readiness = { [weak self] in self?.ready == true && self?.failed == false }
            finder.join(page.findSession)
            if entry.isReady {
                ready = true
                startWatchdog()
                renderIfNeeded()
                pushNotes()
            } else if entry.isLoading {
                ready = false
                startWatchdog()
            } else {
                load()
            }
        }

        func update(_ page: WebPage) {
            self.page = page
            page.notes?.host.page = self
            finder.join(page.findSession)
            renderIfNeeded()
            pushNotes()
        }

        func close() {
            diagrams.reset()
            watchdog?.cancel()
            watchdog = nil
            hasHtmlSelection = false
            renderRevision &+= 1
            removeHtmlOverlay()
            if page?.notes?.host.page === self {
                page?.notes?.host.page = nil
            }
            // Before the page is handed back: its highlights must not outlive the search.
            finder.leave()
            finder.endpoint.webView = nil
            if let entry {
                let id = leaseID
                self.entry = nil
                self.leaseID = 0
                WebViewPool.shared.checkIn(entry, leaseID: id, reusable: !failed)
            }
        }

        private func startWatchdog() {
            watchdog?.cancel()
            let timeout = page?.timeout ?? 5
            let expectedLease = leaseID
            watchdog = Task { [weak self] in
                try? await Task.sleep(for: .seconds(timeout))
                guard !Task.isCancelled, let self, self.leaseID == expectedLease else { return }
                self.fail("the page did not draw within \(timeout) seconds")
            }
        }

        private func load() {
            guard let entry else { return }
            diagrams.reset()
            ready = false
            drawn = nil
            sentNotes = []
            sentPending = nil
            sentAllowsHtmlAnnotations = false
            sentHtmlAnnotationCounts = [:]
            // The page that said where its previews were is gone.
            htmlOverlay?.set(blocks: [])
            guard WebAssets.directory != nil else {
                fail("the page is not part of the app")
                return
            }
            logger.notice("loading the page (load \(self.reloads + 1))")
            entry.loadIndex()
            // A page that says nothing is not waited for: the native renderer takes over.
            startWatchdog()
        }

        private func renderIfNeeded() {
            guard ready, let page, let webView else { return }
            let projectFileLinks = page.inlineFiles?.projectFileLinks == true
            let dark = page.colorScheme == .dark
            if let drawn, drawn.dark == dark, drawn.projectFileLinks == projectFileLinks, drawn.text == page.text, drawn.typeSize == page.typeSize, drawn.files == page.inlineFiles?.refs,
               drawn.todoRefs == page.todoRefs, drawn.tableSurface == page.tableSurface {
                if projectFileLinks && page.imageViewport != sentImageViewport {
                    sentImageViewport = page.imageViewport
                    webView.evaluateJavaScript("AH.imageViewport(\(page.imageViewport.minY), \(page.imageViewport.maxY))")
                }
                return
            }
            sentImageViewport = page.imageViewport
            drawn = (page.text, dark, page.typeSize, page.inlineFiles?.refs, projectFileLinks, page.todoRefs, page.tableSurface)
            renderRevision &+= 1
            let rev = renderRevision
            let expectedLease = leaseID
            // Pass notes and pending anchor alongside the text so the first measurement belongs to this request.
            sentNotes = page.noteList
            sentPending = page.pending
            sentAllowsHtmlAnnotations = page.allowsHtmlAnnotations
            sentHtmlAnnotationCounts = page.htmlAnnotationCounts
            sentInlineCounts = page.inlineFiles?.counts ?? [:]
            let filesJSON = WebStrings.jsonLiteral(page.inlineFiles?.webMap ?? [:], fallback: "{}")
            let notesJSON = WebStrings.jsonLiteral(page.noteList, fallback: "[]")
            let pendingJSON = page.pending.map { WebStrings.jsonLiteral($0, fallback: "null") } ?? "null"
            let htmlCountsJSON = WebStrings.jsonLiteral(page.htmlAnnotationCounts, fallback: "{}")
            let todoRefsJSON = WebStrings.jsonLiteral(page.todoRefs, fallback: "{}")
            logger.notice("drawing \(page.text.count) characters")
            let script = "AH.render(\(WebStrings.literal(page.text)), {strings: \(WebStrings.words), dark: \(dark), viewport: [\(page.imageViewport.minY), \(page.imageViewport.maxY)], inlineMap: \(filesJSON), projectFileLinks: \(projectFileLinks), attachmentLinks: \(page.inlineFiles?.resolve != nil ? "true" : "false"), blockLimit: \(Self.copyLimit), lease: \(expectedLease), rev: \(rev), notes: \(notesJSON), pending: \(pendingJSON), allowsHtmlAnnotations: \(page.allowsHtmlAnnotations ? "true" : "false"), htmlAnnotationCounts: \(htmlCountsJSON), todoRefs: \(todoRefsJSON), tableSurface: \(WebStrings.literal(page.tableSurface))})"
            webView.evaluateJavaScript(script) { [weak self] _, error in
                guard let self, self.leaseID == expectedLease, self.renderRevision == rev else { return }
                if let error { self.fail("the page could not be told the text: \(error.localizedDescription)") }
            }
        }

        // MARK: notes (see `notes.js`)

        /// Tells the page the notes it is to draw and the passage a note is being written on, when they are not
        /// what it was told last. (Called with every update of the view, which happens far more often than they change.)
        private func pushNotes() {
            guard ready, let page, let webView else { return }
            let counts = page.inlineFiles?.counts ?? [:]
            if sentInlineCounts != counts {
                sentInlineCounts = counts
                let json = WebStrings.jsonLiteral(counts, fallback: "{}")
                webView.evaluateJavaScript("AH.setInlineBadges(\(json))", completionHandler: nil)
            }
            if sentNotes != page.noteList {
                sentNotes = page.noteList
                webView.evaluateJavaScript(NotesPage.setNotes(page.noteList), completionHandler: nil)
            }
            if sentPending != page.pending {
                sentPending = page.pending
                webView.evaluateJavaScript(NotesPage.setPending(page.pending), completionHandler: nil)
            }
            if sentAllowsHtmlAnnotations != page.allowsHtmlAnnotations || sentHtmlAnnotationCounts != page.htmlAnnotationCounts {
                sentAllowsHtmlAnnotations = page.allowsHtmlAnnotations
                sentHtmlAnnotationCounts = page.htmlAnnotationCounts
                let countsJSON = WebStrings.jsonLiteral(page.htmlAnnotationCounts, fallback: "{}")
                let allows = page.allowsHtmlAnnotations ? "true" : "false"
                webView.evaluateJavaScript("window.AH && window.AH.setHtmlAnnotationState && window.AH.setHtmlAnnotationState(\(allows), \(countsJSON))", completionHandler: nil)
            }
            htmlOverlay?.set(annotationsAllowed: page.allowsHtmlAnnotations, counts: page.htmlAnnotationCounts)
        }

        // MARK: the buttons on the HTML previews (see `HtmlPreviewControls.swift`)

        /// The page says where its auto HTML previews are: each one gets a button, at its top right corner.
        private func showHtmlPreviews(_ blocks: [HtmlPreviewBlock]) {
            guard let webView, let page else { return }
            guard !blocks.isEmpty || htmlOverlay != nil else { return }
            let overlay: HtmlPreviewOverlay
            if let existing = htmlOverlay {
                overlay = existing
            } else {
                overlay = HtmlPreviewOverlay(frame: webView.bounds)
                overlay.perform = { [weak self] action, index in self?.performHtmlPreview(action, index: index) }
                webView.addSubview(overlay)
                htmlOverlay = overlay
            }
            overlay.set(annotationsAllowed: page.allowsHtmlAnnotations, counts: page.htmlAnnotationCounts)
            overlay.set(blocks: blocks)
        }

        private func removeHtmlOverlay() {
            htmlOverlay?.removeFromSuperview()
            htmlOverlay = nil
        }

        /// A menu entry of a preview's button: the page does it, as it did for the buttons of the bar it used to have.
        private func performHtmlPreview(_ action: HtmlPreviewAction, index: Int) {
            guard ready, let webView else { return }
            webView.evaluateJavaScript("window.AH && window.AH.htmlAction && window.AH.htmlAction(\(index), \(WebStrings.literal(action.rawValue)))", completionHandler: nil)
        }

        /// What the selection menu offers for the passage the page last said was selected.
        func menuOffer(for lease: UInt64) -> AnnotatingWebView.Offer? {
            guard lease == leaseID, let notes = page?.notes else { return nil }
            if hasHtmlSelection && page?.allowsHtmlAnnotations == true { return .inlineHtml }
            return notes.offer(for: notes.host.selection).map(AnnotatingWebView.Offer.message)
        }

        /// The person chose the menu's entry.
        func choose(_ offer: AnnotatingWebView.Offer, for lease: UInt64) {
            guard lease == leaseID else { return }
            switch offer {
            case .inlineHtml:
                webView?.evaluateJavaScript("window.AH.captureHtmlSelection()", completionHandler: nil)
            case .message(let action):
                page?.notes?.host.begin(action)
            }
        }

        func clearSelection() {
            webView?.evaluateJavaScript(NotesPage.clearSelection, completionHandler: nil)
        }

        /// Brings the passage of a note into view, and makes it flash once it is there.
        func reveal(_ id: Int) async {
            let expectedLease = leaseID
            let expectedRev = renderRevision
            guard ready, let webView, let top = await position(of: id) else { return }
            guard leaseID == expectedLease, renderRevision == expectedRev else { return }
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
            guard leaseID == expectedLease, renderRevision == expectedRev, let currentWebView = self.webView else { return }
            _ = try? await currentWebView.evaluateJavaScript(NotesPage.flash(id))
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
            failed = true
            watchdog?.cancel()
            removeHtmlOverlay()
            logger.notice("using the native renderer: \(reason, privacy: .public)")
            let expectedLease = leaseID
            Task { [weak self] in
                guard let self, self.leaseID == expectedLease else { return }
                self.page?.phase = .failed
            }
        }

        fileprivate func documentThumbnail(_ body: Any, reply: @escaping MermaidRenderer.Reply) {
            guard let request = body as? [String: Any], let thumbnail = page?.inlineFiles?.thumbnail,
                  (request["lease"] as? NSNumber)?.uint64Value == leaseID,
                  (request["rev"] as? NSNumber)?.uint64Value == renderRevision,
                  let href = request["href"] as? String else { return reply(nil, "Inactive document") }
            Task { reply(await thumbnail(href), nil) }
        }

        fileprivate func drawDiagram(_ body: Any, reply: @escaping MermaidRenderer.Reply) {
            guard let request = body as? [String: Any], let page, let directory = WebAssets.directory,
                  (request["lease"] as? NSNumber)?.uint64Value == leaseID,
                  (request["rev"] as? NSNumber)?.uint64Value == renderRevision,
                  let source = request["source"] as? String, let dark = request["dark"] as? Bool,
                  let id = request["id"] as? Int else { return reply(nil, "Invalid diagram request") }
            diagrams.draw(source, id: id, dark: dark, directory: directory, timeout: page.timeout, reply: reply)
        }

        fileprivate func handle(_ name: String, body: Any, lease: UInt64) {
            guard lease == leaseID else { return }
            switch name {
            case "ready":
                logger.notice("the page is ready")
                ready = true
                renderIfNeeded()
                pushNotes()
                finder.pageIsReady()
            case "height":
                report(body, settled: false, lease: lease)
            case "rendered":
                diagrams.releaseIfIdle()
                report(body, settled: true, lease: lease)
            case "copy":
                copy(body)
            case "expand":
                if let page, let item = WideBlockItem(message: body, limit: Self.copyLimit, pageText: page.text) {
                    let composer = page.notes?.attachmentAssetId == nil ? page.notes?.composer : nil
                    let allowsHtml: Bool = {
                        guard let composer, let store = page.store,
                              let item = store.item(id: composer.key) else { return false }
                        return store.allowsHtmlAnnotations(item)
                    }()
                    page.onExpand(item, composer, allowsHtml)
                }
            case "openInlineAsset":
                guard let dict = body as? [String: Any],
                      (dict["lease"] as? NSNumber)?.uint64Value == leaseID,
                      (dict["rev"] as? NSNumber)?.uint64Value == renderRevision,
                      let href = dict["href"] as? String else { return }
                let anchor = (dict["rect"] as? [String: CGFloat]).flatMap { rect -> CGRect? in
                    guard let x = rect["x"], let y = rect["y"], let w = rect["width"], let h = rect["height"] else { return nil }
                    return CGRect(x: x, y: y, width: w, height: h)
                }
                page?.inlineFiles?.open(href, anchor: anchor)
            case "openLink":
                if let raw = body as? String,
                   let url = URL(string: raw.trimmingCharacters(in: .whitespacesAndNewlines)),
                   let scheme = url.scheme?.lowercased(),
                   ["http", "https", "mailto"].contains(scheme) {
                    handleLinkActivated(url, lease: lease)
                }
            case "htmlSelection":
                guard let dict = body as? [String: Any], (dict["lease"] as? NSNumber)?.uint64Value == leaseID,
                      (dict["rev"] as? NSNumber)?.uint64Value == renderRevision else { return }
                hasHtmlSelection = dict["selected"] as? Bool == true
            case "htmlBlocks":
                guard let dict = body as? [String: Any], (dict["lease"] as? NSNumber)?.uint64Value == leaseID,
                      (dict["rev"] as? NSNumber)?.uint64Value == renderRevision,
                      let raw = dict["blocks"] as? [Any] else { return }
                showHtmlPreviews(raw.compactMap(HtmlPreviewBlock.init))
            case "registerHtml":
                if let dict = body as? [String: Any],
                   let token = dict["token"] as? String,
                   let html = dict["html"] as? String,
                   let entry, entry.leaseID == lease,
                   entry.htmlScheme.store(token: token, html: html),
                   let jsonTokenData = try? JSONEncoder().encode(token),
                   let jsonToken = String(data: jsonTokenData, encoding: .utf8) {
                    entry.webView.evaluateJavaScript("window.AH && window.AH.mountHtml(\(jsonToken));")
                }
            case "failed":
                fail("the page said so: \(body)")
            case "log":
                logger.notice("page: \(String(describing: body), privacy: .public)")
            case "selection":
                let parsed = NotesPage.selection(from: body)
                page?.notes?.host.selection = parsed
                if parsed == nil {
                    page?.notes?.host.selectionHeading = nil
                } else if let notes = page?.notes, notes.attachmentAssetId != nil, let webView {
                    webView.evaluateJavaScript("window.AH && window.AH.nearestHeading ? window.AH.nearestHeading() : null") { [weak host = notes.host] result, _ in
                        Task { @MainActor in
                            host?.selectionHeading = (result as? String).flatMap { $0.isEmpty ? nil : $0 }
                        }
                    }
                }
            case "noteTap":
                // A tap on a note's highlight changes that note.
                if let notes = page?.notes, let id = NotesPage.noteID(from: body), notes.hasNote(id: id) {
                    notes.host.beginEdit(id)
                }
            case "notes":
                page?.notes?.applyPositions(NotesPage.positions(from: body))
            case "find":
                finder.endpoint.receive(body)
            default:
                break
            }
        }

        private func report(_ body: Any, settled: Bool, lease: UInt64) {
            guard lease == leaseID else { return }
            let value: Double
            if let dict = body as? [String: Any] {
                guard let msgLease = (dict["lease"] as? NSNumber)?.uint64Value,
                      let msgRev = (dict["rev"] as? NSNumber)?.uint64Value,
                      msgLease == leaseID, msgRev == renderRevision,
                      let h = (dict["height"] as? NSNumber)?.doubleValue, h.isFinite
                else { return }
                value = h
            } else if let num = body as? NSNumber, num.doubleValue.isFinite {
                value = num.doubleValue
            } else {
                return
            }
            watchdog?.cancel()
            guard let page else { return }
            let expectedRev = renderRevision
            #if DEBUG
            if let fixture = AppEnvironment.current?.sessionPageFixture,
               fixture.hold(page.text, settled: settled, deliver: { [weak self] in
                   guard let self, self.leaseID == lease, self.renderRevision == expectedRev, let currentPage = self.page else { return }
                   self.applyHeight(value, to: currentPage, settled: settled)
               }) { return }
            #endif
            applyHeight(value, to: page, settled: settled)
        }

        private func applyHeight(_ value: Double, to page: WebPage, settled: Bool) {
            let height = CGFloat(min(max(value, 0), Double(WebHeights.limit)))
            logger.notice("\(settled ? "laid out" : "height"): \(Int(height)) pt")
            if abs(page.height - height) > 0.5 { page.height = height }
            WebHeights.store(height, text: page.text, typeSize: page.typeSize)
            if page.phase == .loading { page.phase = .shown }
            if settled { page.onSettled() }
        }

        private func copy(_ body: Any) {
            guard let text = body as? String, text.utf16.count <= Self.copyLimit else { return }
            UIPasteboard.general.string = text
            UIImpactFeedbackGenerator(style: .light).impactOccurred()
        }

        fileprivate func handleLinkActivated(_ url: URL, lease: UInt64) {
            guard lease == leaseID else { return }
            page?.onLink(url)
        }

        fileprivate func handleProcessTerminated(lease: UInt64) {
            guard lease == leaseID else { return }
            guard reloads < 2 else {
                fail("the web content process kept ending")
                return
            }
            reloads += 1
            load()
        }

        fileprivate func handleNavigationFailed(_ error: Error, lease: UInt64) {
            guard lease == leaseID else { return }
            fail("the page did not load: \(error.localizedDescription)")
        }
    }
}

extension WebPage.Coordinator: AnnotationPage {}

/// Script messages keep their handler alive; this proxy routes messages to the active coordinator
/// only when its lease matches, and updates `PooledWebView.isReady` even while prewarming in the pool.
@MainActor
final class ScriptProxy: NSObject, WKScriptMessageHandler, WKScriptMessageHandlerWithReply {
    weak var entry: PooledWebView?
    weak var target: WebPage.Coordinator?
    var leaseID: UInt64 = 0

    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage,
                               replyHandler: @escaping MermaidRenderer.Reply) {
        guard message.frameInfo.isMainFrame, let target, entry?.leaseID == leaseID else {
            return replyHandler(nil, "Inactive page")
        }
        if message.name == "documentThumbnail" {
            target.documentThumbnail(message.body, reply: replyHandler)
        } else {
            target.drawDiagram(message.body, reply: replyHandler)
        }
    }

    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        if !message.frameInfo.isMainFrame, ["openInlineAsset", "htmlSelection", "htmlBlocks", "expand"].contains(message.name) { return }
        if message.name == "ready" {
            entry?.isReady = true
            entry?.isLoading = false
        }
        guard let target, let entry, entry.leaseID == leaseID else { return }
        target.handle(message.name, body: message.body, lease: leaseID)
    }
}

/// Stays installed as `WKNavigationDelegate` for the lifetime of a `PooledWebView` so local-only
/// navigation policy and WebContent termination cleanup remain active even while idle in the pool.
@MainActor
final class NavigationProxy: NSObject, WKNavigationDelegate {
    weak var entry: PooledWebView?
    weak var target: WebPage.Coordinator?
    var leaseID: UInt64 = 0

    func webView(
        _ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction
    ) async -> WKNavigationActionPolicy {
        if navigationAction.navigationType == .linkActivated {
            if let target, let entry, entry.leaseID == leaseID, let url = navigationAction.request.url {
                target.handleLinkActivated(url, lease: leaseID)
            }
            return .cancel
        }
        // Allow sandboxed HTML preview child iframes loaded via ah-html:, base64 data:, blob:, or about:srcdoc.
        if let frame = navigationAction.targetFrame, !frame.isMainFrame,
           let url = navigationAction.request.url,
           url.scheme == "ah-html"
               || url.absoluteString.hasPrefix("data:text/html;charset=UTF-8;base64,")
               || url.scheme == "blob"
               || url.absoluteString == "about:srcdoc" {
            return .allow
        }
        guard let url = navigationAction.request.url, url.isFileURL, url.lastPathComponent == "index.html" else {
            return .cancel
        }
        return .allow
    }

    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
        if let target, let entry, entry.leaseID == leaseID {
            entry.isReady = false
            entry.isLoading = false
            target.handleProcessTerminated(lease: leaseID)
        } else if let entry {
            WebViewPool.shared.evictIdle(entry)
        }
    }

    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
        if let target, let entry, entry.leaseID == leaseID {
            entry.isReady = false
            entry.isLoading = false
            target.handleNavigationFailed(error, lease: leaseID)
        } else if let entry {
            WebViewPool.shared.evictIdle(entry)
        }
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
        if let target, let entry, entry.leaseID == leaseID {
            entry.isReady = false
            entry.isLoading = false
            target.handleNavigationFailed(error, lease: leaseID)
        } else if let entry {
            WebViewPool.shared.evictIdle(entry)
        }
    }
}

/// Serves inline sandboxed HTML preview documents over `ah-html://sandbox/<token>` with a
/// dedicated offline HTTP `Content-Security-Policy` header so inline scripts run inside
/// `<iframe sandbox="allow-scripts">` without weakening the parent Markdown page's `script-src 'self'`.
@MainActor
final class HtmlSandboxSchemeHandler: NSObject, WKURLSchemeHandler {
    private static let maxEntries = 32
    private static let maxDocBytes = 512 * 1024
    private static let offlineCSP =
        "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; " +
        "img-src data:; font-src data:; connect-src 'none'; media-src 'none'; " +
        "object-src 'none'; frame-src 'none'; base-uri 'none'; form-action 'none'"

    private var documents: [String: Data] = [:]
    private var order: [String] = []

    func store(token: String, html: String) -> Bool {
        guard !token.isEmpty, token.count <= 64,
              token.unicodeScalars.allSatisfy({
                  ($0 >= "a" && $0 <= "z") || ($0 >= "A" && $0 <= "Z") || ($0 >= "0" && $0 <= "9") || $0 == "-" || $0 == "_"
              })
        else { return false }
        let data = Data(html.utf8)
        guard data.count <= Self.maxDocBytes else { return false }
        if documents[token] == nil {
            while documents.count >= Self.maxEntries, let oldest = order.first {
                order.removeFirst()
                documents.removeValue(forKey: oldest)
            }
            order.append(token)
        }
        documents[token] = data
        return true
    }

    func clear() {
        documents.removeAll()
        order.removeAll()
    }

    func webView(_ webView: WKWebView, start urlSchemeTask: any WKURLSchemeTask) {
        guard let url = urlSchemeTask.request.url else {
            urlSchemeTask.didFailWithError(URLError(.badURL))
            return
        }
        let token = url.path.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        if url.host == "sandbox", let data = documents[token],
           let response = HTTPURLResponse(
               url: url,
               statusCode: 200,
               httpVersion: "HTTP/1.1",
               headerFields: [
                   "Content-Type": "text/html; charset=utf-8",
                   "Content-Length": "\(data.count)",
                   "Content-Security-Policy": Self.offlineCSP,
                   "Referrer-Policy": "no-referrer",
                   "Cache-Control": "no-store",
               ]
           ) {
            urlSchemeTask.didReceive(response)
            urlSchemeTask.didReceive(data)
            urlSchemeTask.didFinish()
            return
        }
        if let notFound = HTTPURLResponse(
            url: url,
            statusCode: 404,
            httpVersion: "HTTP/1.1",
            headerFields: [
                "Content-Type": "text/plain; charset=utf-8",
                "Cache-Control": "no-store",
            ]
        ) {
            urlSchemeTask.didReceive(notFound)
            urlSchemeTask.didReceive(Data())
            urlSchemeTask.didFinish()
        } else {
            urlSchemeTask.didFailWithError(URLError(.fileDoesNotExist))
        }
    }

    func webView(_ webView: WKWebView, stop urlSchemeTask: any WKURLSchemeTask) {}
}

/// Where the page is in the app.
private enum WebAssets {
    /// The `WebMarkdown` folder of the app bundle (a folder reference, so that it keeps its shape).
    static var directory: URL? { Bundle.main.url(forResource: "WebMarkdown", withExtension: nil) }
}

/// What the app tells the page.
@MainActor
enum WebStrings {
    private static var cachedLocalization: String?
    private static var cachedWords: String?

    /// `value` as a JavaScript string literal.
    static func literal(_ value: String) -> String {
        guard let data = try? JSONEncoder().encode(value), let text = String(data: data, encoding: .utf8) else { return "\"\"" }
        return text
    }

    static func jsonLiteral<T: Encodable>(_ value: T, fallback: String) -> String {
        guard let data = try? JSONEncoder().encode(value), let text = String(data: data, encoding: .utf8) else { return fallback }
        return text
    }

    /// The words the page shows itself (the copy button's label, the diagram's buttons and notes), in
    /// the phone's language, cached by the effective app localization.
    static var words: String {
        let localization = Bundle.main.preferredLocalizations.first ?? Locale.current.identifier
        if cachedLocalization == localization, let cachedWords {
            return cachedWords
        }
        let words: [String: String] = [
            "copy": String(localized: "Copy"),
            "imageUnavailable": String(localized: "Image could not be displayed"),
            "wrap": String(localized: "Wrap"),
            "card": String(localized: "Card"),
            "table": String(localized: "Table"),
            "expand": String(localized: "Expand"),
            "code": String(localized: "Code"),
            "tableSize": String(localized: "%lld × %lld"),
            "showSource": String(localized: "Show Mermaid source"),
            "showDiagram": String(localized: "Show diagram"),
            "drawing": String(localized: "Rendering diagram…"),
            "retry": String(localized: "Try again"),
            "tooMany": String(localized: "Diagram limit reached; showing source"),
            "tooLarge": String(localized: "Diagram exceeds the safety limit; showing source"),
            "failed": String(localized: "Diagram could not be rendered; showing source"),
            "unavailable": String(localized: "Diagrams cannot be drawn here; showing source"),
            "htmlPreview": String(localized: "HTML preview"),
            "annotateHtml": String(localized: "html.annotate.useLabel", defaultValue: "Annotate"),
            "previewHtml": String(localized: "Preview HTML"),
            "showHtmlSource": String(localized: "Show HTML source"),
            "showHtmlPreview": String(localized: "Show HTML preview"),
            "htmlTooLarge": String(localized: "HTML preview exceeds the 256 KB safety limit; showing source"),
            "htmlTooMany": String(localized: "Auto-preview limit reached; use the ⋯ menu to show the preview"),
            "todoPending": String(localized: "To do"),
            "todoClaimed": String(localized: "In progress"),
            "todoWaiting": String(localized: "Waiting for your reply"),
            "todoDone": String(localized: "Done"),
            "todoGone": String(localized: "Not on this Mac"),
        ]
        guard let data = try? JSONEncoder().encode(words), let text = String(data: data, encoding: .utf8) else { return "{}" }
        cachedLocalization = localization
        cachedWords = text
        return text
    }
}
