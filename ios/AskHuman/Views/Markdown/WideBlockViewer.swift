import AHCore
import AHMarkdown
import AHProtocol
import SwiftUI
import WebKit

@MainActor @Observable
final class WideBlockPresenter {
    var item: WideBlockItem?
    var htmlComposer: AnswerComposer?
    var allowsHtmlAnnotations: Bool = false

    func present(_ item: WideBlockItem, htmlComposer: AnswerComposer? = nil, allowsHtmlAnnotations: Bool = false) {
        self.htmlComposer = htmlComposer
        self.allowsHtmlAnnotations = allowsHtmlAnnotations
        self.item = item
    }
}

/// Isolated previews can present locally. App screens always use the cover above the tab navigation.
struct WideBlockPresentation: ViewModifier {
    @Environment(WideBlockPresenter.self) private var shared: WideBlockPresenter?
    @State private var localItem: WideBlockItem?

    func body(content: Content) -> some View {
        if let shared {
            content.environment(\.expandMarkdownBlock) { item, composer, allowsHtml in
                shared.present(item, htmlComposer: composer, allowsHtmlAnnotations: allowsHtml)
            }
        } else {
            content.environment(\.expandMarkdownBlock) { item, _, _ in localItem = item }
                .fullScreenCover(item: $localItem) { WideBlockViewer(item: $0) }
        }
    }
}

private struct ExpandMarkdownBlockKey: EnvironmentKey {
    static let defaultValue: @MainActor @Sendable (WideBlockItem, AnswerComposer?, Bool) -> Void = { _, _, _ in }
}

extension EnvironmentValues {
    var expandMarkdownBlock: @MainActor @Sendable (WideBlockItem, AnswerComposer?, Bool) -> Void {
        get { self[ExpandMarkdownBlockKey.self] }
        set { self[ExpandMarkdownBlockKey.self] = newValue }
    }
}

struct WideBlockItem: Identifiable, Equatable, Sendable {
    enum TableContent: Equatable, Sendable {
        case native(MarkdownTable, markdown: String? = nil)
        case html(String, markdown: String, rows: Int)

        var markdown: String {
            switch self {
            case .native(let table, let original): return original ?? WideBlockHeuristic.markdownTable(from: table)
            case .html(_, let markdown, _): return markdown
            }
        }

        var hasRows: Bool {
            switch self {
            case .native(let table, _): return !table.rows.isEmpty
            case .html(_, _, let rows): return rows > 0
            }
        }
    }

    enum Content: Equatable, Sendable {
        case code(language: String?, text: String, initialWrap: Bool)
        case table(title: String, content: TableContent, initialCard: Bool)
        case mermaid(title: String, source: String, svg: String?, width: CGFloat?, height: CGFloat?)
        case html(title: String, source: String, initialSource: Bool, blockIndex: Int? = nil, initialTool: HtmlAnnotationTool = .browse)
    }

    let id = UUID()
    let content: Content
    // Keep the sandbox's text anchor intact until the expanded document can relocate it.
    private(set) var htmlSelection: Data?
    /// How the reader draws an `html` block: the expanded view of an automatic preview keeps the look the message gave it,
    /// and anything else is a page as it was written.
    private(set) var htmlLook: HtmlPageLook = .paper

    init(_ content: Content) { self.content = content }

    /// Only these strings cross into the reader. Bound their combined size, including the second representation.
    init?(message: Any, limit: Int, pageText: String) {
        guard let fields = message as? [String: Any], let title = fields["title"] as? String else { return nil }
        let text = fields["text"] as? String
        let language = fields["language"] as? String
        let html = fields["html"] as? String
        let svg = fields["svg"] as? String
        guard [text, title, language, html, svg].compactMap({ $0 }).reduce(0, { $0 + $1.utf16.count }) <= limit else { return nil }
        switch fields["kind"] as? String {
        case "code":
            guard let text else { return nil }
            self.init(.code(language: language, text: text, initialWrap: fields["wrapped"] as? Bool ?? false))
        case "table":
            guard let markdown = text ?? Self.originalTable(lines: fields["lines"], in: pageText) else { return nil }
            let table: TableContent
            if let html, let rows = fields["rows"] as? Int {
                table = .html(html, markdown: markdown, rows: fields["gridOnly"] as? Bool == true ? 0 : rows)
            } else if let parsed = Self.firstTable(in: MarkdownParser.parse(markdown)) {
                table = .native(parsed, markdown: markdown)
            } else {
                self.init(.code(language: title, text: markdown, initialWrap: false))
                return
            }
            self.init(.table(title: title, content: table, initialCard: table.hasRows && fields["cardView"] as? Bool == true))
        case "mermaid":
            guard let text else { return nil }
            self.init(.mermaid(title: title, source: text, svg: svg,
                               width: fields["width"] as? CGFloat, height: fields["height"] as? CGFloat))
        case "html":
            guard let text else { return nil }
            let blockIndex = (fields["blockIndex"] as? NSNumber)?.intValue
            let rawTool = fields["initialTool"] as? String
            let initialTool = rawTool.flatMap(HtmlAnnotationTool.init(rawValue:)) ?? .browse
            self.init(.html(title: title, source: text, initialSource: fields["source"] as? Bool ?? false, blockIndex: blockIndex, initialTool: initialTool))
            htmlLook = HtmlPageLook.asked(by: fields)
            if let pick = fields["selection"] as? [String: Any] {
                htmlSelection = try? JSONSerialization.data(withJSONObject: pick)
            }
        default:
            return nil
        }
    }

    /// markdown-it maps a block to half-open line numbers after normalizing CRLF and CR to LF.
    private static func originalTable(lines field: Any?, in text: String) -> String? {
        guard let range = field as? [Int], range.count == 2 else { return nil }
        let lines = text.split(omittingEmptySubsequences: false) { $0 == "\n" || $0 == "\r" || $0 == "\r\n" }
        guard range[0] >= 0, range[0] < range[1], range[1] <= lines.count else { return nil }
        return lines[range[0]..<range[1]].joined(separator: "\n")
    }

    private static func firstTable(in blocks: [MarkdownBlock]) -> MarkdownTable? {
        for block in blocks {
            switch block {
            case .table(let table): return table
            case .quote(let blocks):
                if let table = firstTable(in: blocks) { return table }
            case .list(_, _, let items):
                for item in items {
                    if let table = firstTable(in: item.blocks) { return table }
                }
            default: break
            }
        }
        return nil
    }

    var title: String {
        switch content {
        case .code(let language, _, _): return language.flatMap { $0.isEmpty ? nil : $0 } ?? String(localized: "Code")
        case .table(let title, _, _), .mermaid(let title, _, _, _, _), .html(let title, _, _, _, _): return title
        }
    }

    var text: String {
        switch content {
        case .code(_, let text, _), .mermaid(_, let text, _, _, _), .html(_, let text, _, _, _): return text
        case .table(_, let table, _): return table.markdown
        }
    }
}

struct WideBlockViewer: View {
    let item: WideBlockItem
    var htmlComposer: AnswerComposer? = nil
    var allowsHtmlAnnotations: Bool = false
    @Environment(\.dismiss) private var dismiss
    @Environment(\.horizontalSizeClass) private var sizeClass
    @Environment(\.verticalSizeClass) private var verticalSizeClass
    private var compactPhone: Bool {
        UIDevice.current.userInterfaceIdiom == .phone && !(sizeClass == .regular && verticalSizeClass == .regular)
    }

    @State private var wrap: Bool
    @State private var card: Bool
    @State private var source: Bool
    @State private var htmlSelection: Data?
    @State private var fitRequest = 0
    @State private var markupSize = CGSize(width: 1, height: 1)

    init(item: WideBlockItem, htmlComposer: AnswerComposer? = nil, allowsHtmlAnnotations: Bool = false) {
        self.item = item
        _htmlSelection = State(initialValue: item.htmlSelection)
        self.htmlComposer = htmlComposer
        self.allowsHtmlAnnotations = allowsHtmlAnnotations
        if case .code(_, _, let wrap) = item.content { _wrap = State(initialValue: wrap) }
        else { _wrap = State(initialValue: false) }
        if case .table(_, _, let card) = item.content { _card = State(initialValue: card) }
        else { _card = State(initialValue: false) }
        if case .mermaid(_, _, nil, _, _) = item.content { _source = State(initialValue: true) }
        else if case .html(_, _, let initialSource, _, _) = item.content { _source = State(initialValue: initialSource) }
        else { _source = State(initialValue: false) }
    }

    private var isVerticalCardTable: Bool {
        if case .table = item.content { return card }
        return false
    }

    private var isRenderedHtml: Bool {
        if case .html = item.content { return !source }
        return false
    }

    private var hasModeControls: Bool {
        switch item.content {
        case .code, .mermaid, .html: return true
        case .table(_, let table, _): return table.hasRows
        }
    }

    private var isMermaidWithSVG: Bool {
        if case .mermaid(_, _, let svg, _, _) = item.content { return svg != nil }
        return false
    }

    var body: some View {
        NavigationStack {
            // Concrete container keeps .toolbar and .safeAreaInset identity stable when switching modes
            // (a transparent Group distributes them onto each if/else branch and recreates UISegmentedControl mid-animation).
            ZStack {
                if isVerticalCardTable {
                    cardTableBody
                } else if isRenderedHtml, case .html(let htmlTitle, let htmlSource, _, let blockIndex, let initialTool) = item.content {
                    if let blockIndex, let htmlComposer {
                        HtmlAnnotationWorkspaceView(
                            source: htmlSource,
                            target: .inlineHtml(blockIndex: blockIndex, label: htmlTitle),
                            composer: htmlComposer,
                            allowsAnnotations: allowsHtmlAnnotations,
                            initialTool: initialTool, initialSelection: htmlSelection,
                            look: item.htmlLook
                        )
                        .onAppear { htmlSelection = nil }
                    } else {
                        SandboxedHtmlWebView(source: htmlSource, look: item.htmlLook)
                            .ignoresSafeArea(.container, edges: .bottom)
                    }
                } else {
                    GeometryReader { geometry in
                        let width = max(1, geometry.size.width - 24)
                        ZoomableScrollView(viewport: geometry.size, resetKey: zoomResetKey, fitRequest: fitRequest) {
                            block(width: width)
                                .fixedSize()
                                .padding(12)
                                .textSelection(.enabled)
                                .environment(\.openURL, OpenURLAction { _ in .handled })
                        }
                    }
                }
            }
            .navigationTitle(item.title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { CloseToolbarButton { dismiss() } }
                if sizeClass == .regular, hasModeControls {
                    modeToolbarItem
                }
                ToolbarItemGroup(placement: .topBarTrailing) {
                    if isMermaidWithSVG {
                        Button { fitRequest += 1 } label: { Label("Fit to width", systemImage: "arrow.left.and.right") }
                            .disabled(source)
                    }
                    if compactPhone {
                        Button { WideBlockOrientation.rotate() } label: { Label("Rotate", systemImage: "rotate.right") }
                    }
                    Button { UIPasteboard.general.string = item.text } label: { Label("Copy", systemImage: "doc.on.doc") }
                }
            }
            // A separate row leaves room for both segments even on a phone's cover screen.
            .safeAreaInset(edge: .top, spacing: 0) {
                if sizeClass != .regular, hasModeControls {
                    compactModeBar
                }
            }
            .tint(.primary)
        }
        .onChange(of: compactPhone, initial: true) { WideBlockOrientation.setReaderOpen(true) }
        .onDisappear { WideBlockOrientation.setReaderOpen(false) }
        // An expanded block is a screen of its own: it does not join the search of the page it was opened from (the cover
        // inherits that page's environment).
        .environment(\.findSession, nil)
        .environment(\.textFind, nil)
        .coversFind()
    }

    private var zoomResetKey: String {
        switch item.content {
        case .code: return "code-\(wrap)"
        case .table: return "table-\(card)"
        case .mermaid: return "mermaid-\(source)"
        case .html: return "html-\(source)"
        }
    }

    @ToolbarContentBuilder private var modeToolbarItem: some ToolbarContent {
        if #available(iOS 26.0, *) {
            ToolbarItem(placement: .topBarTrailing) {
                modeControls.fixedSize()
            }
            .sharedBackgroundVisibility(.hidden)
        } else {
            ToolbarItem(placement: .topBarTrailing) {
                modeControls.fixedSize()
            }
        }
    }

    @ViewBuilder private var compactModeBar: some View {
        let bar = modeControls
            .padding(.horizontal, 12)
            .padding(.vertical, 6)
            .frame(maxWidth: .infinity, alignment: .leading)
        if #available(iOS 26.0, *) {
            bar
        } else {
            bar.background(.bar)
        }
    }

    @ViewBuilder private var cardTableBody: some View {
        switch item.content {
        case .table(_, .html(let html, _, _), _):
            ScrollableCardMarkup(fragment: html)
                .ignoresSafeArea(.container, edges: .bottom)
        case .table(_, .native(let table, _), _):
            ScrollView(.vertical) {
                MarkdownTableCards(table: table)
                    .padding(12)
                    .textSelection(.enabled)
                    .environment(\.openURL, OpenURLAction { _ in .handled })
            }
        default:
            EmptyView()
        }
    }

    @ViewBuilder private var modeControls: some View {
        switch item.content {
        case .code:
            Toggle("Wrap", isOn: $wrap).toggleStyle(.button)
        case .table(_, let table, _):
            if table.hasRows {
                Picker("Table", selection: $card) {
                    Text("Table").tag(false)
                    Text("Card").tag(true)
                }.pickerStyle(.segmented)
            }
        case .mermaid(_, _, let svg, _, _):
            Picker("Diagram", selection: $source) {
                Text("Diagram").tag(false)
                Text(String(localized: "mermaid.source", defaultValue: "Source")).tag(true)
            }.pickerStyle(.segmented).disabled(svg == nil)
        case .html:
            Picker("HTML", selection: $source) {
                Text(String(localized: "Preview")).tag(false)
                Text(String(localized: "mermaid.source", defaultValue: "Source")).tag(true)
            }.pickerStyle(.segmented)
        }
    }

    @ViewBuilder private func block(width: CGFloat) -> some View {
        switch item.content {
        case .code(_, let text, _):
            SelectableCode(text: text, wrapWidth: wrap ? width : nil)
        case .table(_, .html(let html, _, _), _):
            ReaderMarkup(fragment: html, onSize: { markupSize = $0 })
                .frame(width: markupSize.width, height: markupSize.height)
        case .table(_, .native(let table, _), _):
            MarkdownTableGrid(table: table).fixedSize()
        case .mermaid(_, let text, let svg, let w, let h):
            if !source, let svg, let w, let h, w.isFinite, h.isFinite, w > 0, h > 0 {
                ReaderMarkup(fragment: svg, onSize: nil)
                    .frame(width: w, height: h)
            } else {
                SelectableCode(text: text, wrapWidth: nil)
            }
        case .html(_, let text, _, _, _):
            SelectableCode(text: text, wrapWidth: nil)
        }
    }
}

/// A text view supplies the native selection handles, including for a range inside a single line.
private struct SelectableCode: UIViewRepresentable {
    let text: String
    let wrapWidth: CGFloat?

    func makeUIView(context: Context) -> UITextView {
        let view = UITextView()
        view.isEditable = false
        view.isScrollEnabled = false
        view.backgroundColor = .clear
        view.textContainerInset = .zero
        view.textContainer.lineFragmentPadding = 0
        view.font = .monospacedSystemFont(ofSize: UIFont.preferredFont(forTextStyle: .body).pointSize, weight: .regular)
        view.text = text
        return view
    }

    func updateUIView(_ view: UITextView, context: Context) {
        if view.text != text { view.text = text }
    }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView: UITextView, context: Context) -> CGSize? {
        let width = wrapWidth ?? ceil(uiView.attributedText.size().width) + 1
        return CGSize(width: width, height: ceil(uiView.sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude)).height))
    }
}

/// A vertically scrolling, script-free card view of an expanded HTML table. WebKit owns the scroll axis directly so
/// touch scrolling and text selection never contend with an outer zooming scroll view.
private struct ScrollableCardMarkup: UIViewRepresentable {
    let fragment: String

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeUIView(context: Context) -> WKWebView {
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.defaultWebpagePreferences.allowsContentJavaScript = false
        let view = WKWebView(frame: .zero, configuration: config)
        view.isOpaque = false
        view.backgroundColor = .clear
        let scroll = view.scrollView
        scroll.backgroundColor = .clear
        scroll.isScrollEnabled = true
        scroll.alwaysBounceVertical = true
        scroll.alwaysBounceHorizontal = false
        scroll.showsHorizontalScrollIndicator = false
        view.allowsLinkPreview = false
        view.navigationDelegate = context.coordinator
        return view
    }

    func updateUIView(_ view: WKWebView, context: Context) {
        let coordinator = context.coordinator
        guard fragment != coordinator.fragment else { return }
        coordinator.fragment = fragment
        let document = """
        <!doctype html><meta charset="utf-8">
        <meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src data:; base-uri 'none'; form-action 'none'">
        <meta name="viewport" content="width=device-width, initial-scale=1, maximum-scale=1, user-scalable=no">
        <style>\(ReaderMarkup.stylesheet)
        body {padding:12px 12px 28px;box-sizing:border-box;-webkit-text-size-adjust:100%}
        main {display:flow-root;width:100%}
        a {pointer-events:none}
        </style><main class="is-card">\(fragment)</main>
        """
        coordinator.navigation = view.loadHTMLString(document, baseURL: nil)
    }

    @MainActor final class Coordinator: NSObject, WKNavigationDelegate {
        var fragment: String?
        var navigation: WKNavigation?

        func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction) async -> WKNavigationActionPolicy {
            action.navigationType == .other && action.targetFrame?.isMainFrame == true &&
                action.request.url?.absoluteString == "about:blank" ? .allow : .cancel
        }

        func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
            guard navigation === self.navigation else { return }
            let script = """
            (() => {
              const table = document.querySelector('main table');
              if (!table || !table.tHead || !table.tHead.rows.length || !table.tBodies.length) return;
              const headers = Array.from(table.tHead.rows[0].cells, th => {
                const copy = th.cloneNode(true);
                copy.querySelectorAll('br').forEach(br => br.replaceWith(' '));
                return copy.textContent.trim();
              });
              for (const row of table.tBodies[0].rows) {
                for (const cell of row.cells) cell.dataset.colLabel = headers[cell.cellIndex] || '';
              }
            })()
            """
            webView.evaluateJavaScript(script, completionHandler: nil)
        }
    }
}

/// The rich table or vector diagram lives in a script-free page. Its parent owns both scroll axes and zoom.
private struct ReaderMarkup: UIViewRepresentable {
    let fragment: String
    let onSize: ((CGSize) -> Void)?

    static let stylesheet: String = {
        guard let url = Bundle.main.url(forResource: "style", withExtension: "css", subdirectory: "WebMarkdown") else { return "" }
        return (try? String(contentsOf: url, encoding: .utf8)) ?? ""
    }()

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeUIView(context: Context) -> WKWebView {
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.defaultWebpagePreferences.allowsContentJavaScript = false
        let view = WKWebView(frame: .zero, configuration: config)
        view.isOpaque = false
        view.backgroundColor = .clear
        let scroll = view.scrollView
        scroll.backgroundColor = .clear
        scroll.isScrollEnabled = false
        scroll.bounces = false
        scroll.contentInsetAdjustmentBehavior = .never
        view.allowsLinkPreview = false
        view.navigationDelegate = context.coordinator
        return view
    }

    func updateUIView(_ view: WKWebView, context: Context) {
        let coordinator = context.coordinator
        coordinator.onSize = onSize
        guard fragment != coordinator.fragment else { return }
        coordinator.fragment = fragment
        let document = """
        <!doctype html><meta charset="utf-8">
        <meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src data:; base-uri 'none'; form-action 'none'">
        <meta name="viewport" content="width=device-width, initial-scale=1, maximum-scale=1, user-scalable=no">
        <style>\(Self.stylesheet)
        main {display:flow-root;width:max-content} main > svg {display:block;width:100vw!important;height:100vh!important;max-width:none!important}
        a {pointer-events:none} body {-webkit-text-size-adjust:100%}
        </style><main>\(fragment)</main>
        """
        coordinator.navigation = view.loadHTMLString(document, baseURL: nil)
    }

    @MainActor final class Coordinator: NSObject, WKNavigationDelegate {
        var fragment: String?
        var navigation: WKNavigation?
        var onSize: ((CGSize) -> Void)?

        func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction) async -> WKNavigationActionPolicy {
            action.navigationType == .other && action.targetFrame?.isMainFrame == true &&
                action.request.url?.absoluteString == "about:blank" ? .allow : .cancel
        }

        func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
            guard navigation === self.navigation, onSize != nil else { return }
            let measure = "(() => { const m = document.querySelector('main'); return [m.offsetWidth, m.offsetHeight]; })()"
            webView.evaluateJavaScript(measure) { [weak self] result, _ in
                guard let self, navigation === self.navigation, let size = result as? [CGFloat], size.count == 2 else { return }
                self.onSize?(CGSize(width: max(1, size[0]), height: max(1, size[1])))
            }
        }
    }
}

/// UIKit owns a single canvas with an intrinsic size at 100%. Updating the toolbar does not discard the zoom.
private struct ZoomableScrollView<Content: View>: UIViewControllerRepresentable {
    let viewport: CGSize
    let resetKey: String
    let fitRequest: Int
    let content: Content

    init(viewport: CGSize, resetKey: String, fitRequest: Int, @ViewBuilder content: () -> Content) {
        self.viewport = viewport
        self.resetKey = resetKey
        self.fitRequest = fitRequest
        self.content = content()
    }

    func makeUIViewController(context: Context) -> CanvasController<Content> {
        CanvasController(content: content)
    }

    func updateUIViewController(_ controller: CanvasController<Content>, context: Context) {
        controller.update(content, viewport: viewport, resetKey: resetKey, fitRequest: fitRequest)
    }
}

@MainActor private final class CanvasController<Content: View>: UIViewController, UIScrollViewDelegate {
    let scroll = UIScrollView()
    let host: UIHostingController<Content>
    private var viewport = CGSize.zero
    private var natural = CGSize.zero
    private var resetKey = ""
    private var fitRequest = 0

    init(content: Content) {
        host = UIHostingController(rootView: content)
        host.safeAreaRegions = []
        super.init(nibName: nil, bundle: nil)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError() }

    override func loadView() {
        view = scroll
        scroll.delegate = self
        scroll.minimumZoomScale = 0.5
        scroll.maximumZoomScale = 3
        scroll.contentInsetAdjustmentBehavior = .never
        addChild(host)
        scroll.addSubview(host.view)
        host.view.backgroundColor = .clear
        host.didMove(toParent: self)
        let tap = UITapGestureRecognizer(target: self, action: #selector(doubleTap(_:)))
        tap.numberOfTapsRequired = 2
        scroll.addGestureRecognizer(tap)
    }

    func update(_ content: Content, viewport: CGSize, resetKey: String, fitRequest: Int) {
        loadViewIfNeeded()
        host.rootView = content
        let size = host.sizeThatFits(in: CGSize(width: CGFloat.greatestFiniteMagnitude, height: CGFloat.greatestFiniteMagnitude))
        let widthChanged = abs(self.viewport.width - viewport.width) > 0.5
        let modeChanged = self.resetKey != resetKey
        self.viewport = viewport
        if widthChanged || modeChanged || natural != size {
            natural = size
            self.resetKey = resetKey
            scroll.setZoomScale(1, animated: false)
            host.view.frame = CGRect(origin: .zero, size: size)
            scroll.contentSize = size
            scroll.minimumZoomScale = min(0.5, fitScale)
            fitToWidth(animated: false)
        } else if fitRequest != self.fitRequest {
            fitToWidth(animated: true)
        }
        self.fitRequest = fitRequest
    }

    private var fitScale: CGFloat { min(1, max(0.1, viewport.width / max(1, natural.width))) }

    private func fitToWidth(animated: Bool) {
        scroll.setZoomScale(fitScale, animated: animated)
        scroll.setContentOffset(.zero, animated: animated)
    }

    func viewForZooming(in scrollView: UIScrollView) -> UIView? { host.view }

    @objc private func doubleTap(_ tap: UITapGestureRecognizer) {
        let target: CGFloat = abs(scroll.zoomScale - 1) < 0.01 ? fitScale : 1
        let point = tap.location(in: host.view)
        let size = CGSize(width: viewport.width / target, height: viewport.height / target)
        scroll.zoom(to: CGRect(x: point.x - size.width / 2, y: point.y - size.height / 2,
                               width: size.width, height: size.height), animated: true)
    }
}

/// Offline interactive HTML viewer backed by an ephemeral, opaque-origin `WKWebView`.
/// Prepends a strict offline CSP so inline JS/CSS/SVG prototypes run safely with zero network or
/// local file access, while user-activated `http(s):`/`mailto:` link taps open via SwiftUI `openURL`.
struct SandboxedHtmlWebView: UIViewRepresentable {
    let source: String
    var look: HtmlPageLook = .paper
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.openURL) private var openURL

    private static let offlineCSP =
        "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; " +
        "img-src data:; font-src data:; connect-src 'none'; media-src 'none'; " +
        "object-src 'none'; frame-src 'none'; base-uri 'none'; form-action 'none'"

    func makeCoordinator() -> Coordinator { Coordinator(openURL: openURL) }

    func makeUIView(context: Context) -> WKWebView {
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.defaultWebpagePreferences.allowsContentJavaScript = true
        // The page is drawn the way it was written, like a browser tab, so the web view stays opaque and the browser
        // paints the page's canvas: white for a page that declares no colour scheme, the dark one in dark mode for a
        // page that declares `color-scheme: light dark`. A clear web view would show the app's own background through
        // whatever the page leaves unpainted, and any backing of ours would cover the dark canvas.
        let view = WKWebView(frame: .zero, configuration: config)
        view.navigationDelegate = context.coordinator
        return view
    }

    func updateUIView(_ view: WKWebView, context: Context) {
        context.coordinator.openURL = openURL
        // A themed page keeps the scheme it was published in; a page on paper follows the app's.
        let dark = look.fixedDark ?? (colorScheme == .dark)
        let key = "\(dark ? "d" : "l"):\(look.cacheKey):\(source.hashValue):\(source.utf8.count)"
        guard context.coordinator.loadedKey != key else { return }
        context.coordinator.loadedKey = key
        view.loadHTMLString(Self.wrap(source, dark: dark, look: look), baseURL: nil)
    }

    static func wrap(_ source: String, dark: Bool, look: HtmlPageLook = .paper) -> String {
        let theme = dark ? "dark" : "light"
        let vars = dark
            ? "--ah-bg:#1e1e20;--ah-surface:#28282c;--ah-text:rgba(255,255,255,0.92);--ah-muted:rgba(255,255,255,0.58);--ah-border:rgba(255,255,255,0.12);--ah-accent:#0a84ff;"
            : "--ah-bg:#ffffff;--ah-surface:#f5f5f7;--ah-text:rgba(29,29,31,0.92);--ah-muted:rgba(29,29,31,0.58);--ah-border:rgba(0,0,0,0.10);--ah-accent:#007aff;"
        let css = look.css(vars: vars, padding: "16px")
        let inject = """
        <meta charset="utf-8">
        <meta http-equiv="Content-Security-Policy" content="\(offlineCSP)">
        <meta name="referrer" content="no-referrer">
        <meta name="viewport" content="width=device-width, initial-scale=1">
        \(look.schemeMeta)<style data-ah-sandbox-theme>\(css)</style>
        <script data-ah-sandbox-theme>if(document.documentElement)document.documentElement.setAttribute("data-theme","\(theme)");</script>
        """
        if let range = source.range(of: #"<head\b[^>]*>"#, options: [.regularExpression, .caseInsensitive]) {
            return String(source[..<range.upperBound]) + "\n" + inject + "\n" + String(source[range.upperBound...])
        }
        if let range = source.range(of: #"<html\b[^>]*>"#, options: [.regularExpression, .caseInsensitive]) {
            return String(source[..<range.upperBound]) + "\n<head>\n" + inject + "\n</head>\n" + String(source[range.upperBound...])
        }
        return "<!doctype html>\n<html data-theme=\"\(theme)\">\n<head>\n\(inject)\n</head>\n<body>\n\(source)\n</body>\n</html>"
    }

    @MainActor
    final class Coordinator: NSObject, WKNavigationDelegate {
        var openURL: OpenURLAction
        var loadedKey: String?

        init(openURL: OpenURLAction) { self.openURL = openURL }

        func webView(
            _ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction
        ) async -> WKNavigationActionPolicy {
            if navigationAction.navigationType == .linkActivated,
               let url = navigationAction.request.url {
                if url.absoluteString.hasPrefix("about:blank#") {
                    return .allow
                }
                if let scheme = url.scheme?.lowercased(),
                   ["http", "https", "mailto"].contains(scheme) {
                    openURL(url)
                }
                return .cancel
            }
            if navigationAction.navigationType == .other,
               navigationAction.targetFrame?.isMainFrame == true,
               let url = navigationAction.request.url,
               url.absoluteString == "about:blank" {
                return .allow
            }
            return .cancel
        }
    }
}
