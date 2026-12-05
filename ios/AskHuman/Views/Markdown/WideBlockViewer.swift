import AHMarkdown
import SwiftUI
import WebKit

@MainActor @Observable
final class WideBlockPresenter {
    var item: WideBlockItem?
}

/// Isolated previews can present locally. App screens always use the cover above the tab navigation.
struct WideBlockPresentation: ViewModifier {
    @Environment(WideBlockPresenter.self) private var shared: WideBlockPresenter?
    @State private var localItem: WideBlockItem?

    func body(content: Content) -> some View {
        if let shared {
            content.environment(\.expandMarkdownBlock) { shared.item = $0 }
        } else {
            content.environment(\.expandMarkdownBlock) { localItem = $0 }
                .fullScreenCover(item: $localItem) { WideBlockViewer(item: $0) }
        }
    }
}

private struct ExpandMarkdownBlockKey: EnvironmentKey {
    static let defaultValue: @MainActor @Sendable (WideBlockItem) -> Void = { _ in }
}

extension EnvironmentValues {
    var expandMarkdownBlock: @MainActor @Sendable (WideBlockItem) -> Void {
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
    }

    let id = UUID()
    let content: Content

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
                table = .html(html, markdown: markdown, rows: rows)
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
        case .table(let title, _, _), .mermaid(let title, _, _, _, _): return title
        }
    }

    var text: String {
        switch content {
        case .code(_, let text, _), .mermaid(_, let text, _, _, _): return text
        case .table(_, let table, _): return table.markdown
        }
    }
}

struct WideBlockViewer: View {
    let item: WideBlockItem
    @Environment(\.dismiss) private var dismiss
    @Environment(\.horizontalSizeClass) private var sizeClass
    @Environment(\.verticalSizeClass) private var verticalSizeClass
    private var compactPhone: Bool {
        UIDevice.current.userInterfaceIdiom == .phone && !(sizeClass == .regular && verticalSizeClass == .regular)
    }

    @State private var wrap: Bool
    @State private var card: Bool
    @State private var source: Bool
    @State private var fitRequest = 0
    @State private var markupSize = CGSize(width: 1, height: 1)

    init(item: WideBlockItem) {
        self.item = item
        if case .code(_, _, let wrap) = item.content { _wrap = State(initialValue: wrap) }
        else { _wrap = State(initialValue: false) }
        if case .table(_, _, let card) = item.content { _card = State(initialValue: card) }
        else { _card = State(initialValue: false) }
        if case .mermaid(_, _, nil, _, _) = item.content { _source = State(initialValue: true) }
        else { _source = State(initialValue: false) }
    }

    var body: some View {
        NavigationStack {
            GeometryReader { geometry in
                let width = max(1, geometry.size.width - 24)
                ZoomableScrollView(viewport: geometry.size, fitRequest: fitRequest) {
                    block(width: width)
                        .fixedSize()
                        .padding(12)
                        .textSelection(.enabled)
                        .environment(\.openURL, OpenURLAction { _ in .handled })
                }
            }
            .navigationTitle(item.title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { CloseToolbarButton { dismiss() } }
                ToolbarItemGroup(placement: .topBarTrailing) {
                    if sizeClass == .regular { modeControls.fixedSize() }
                    if compactPhone {
                        Button { WideBlockOrientation.rotate() } label: { Label("Rotate", systemImage: "rotate.right") }
                    }
                    Button { UIPasteboard.general.string = item.text } label: { Label("Copy", systemImage: "doc.on.doc") }
                }
            }
            // A separate row leaves room for both segments even on a phone's cover screen.
            .safeAreaInset(edge: .top, spacing: 0) {
                if sizeClass != .regular {
                    modeControls.padding(.horizontal, 12).padding(.vertical, 4)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(.bar)
                }
            }
            .tint(.primary)
        }
        .onChange(of: compactPhone, initial: true) { WideBlockOrientation.setReaderOpen(true) }
        .onDisappear { WideBlockOrientation.setReaderOpen(false) }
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
            HStack {
                Picker("Diagram", selection: $source) {
                    Text("Diagram").tag(false)
                    Text(String(localized: "mermaid.source", defaultValue: "Source")).tag(true)
                }.pickerStyle(.segmented).disabled(svg == nil)
                Button { fitRequest += 1 } label: { Label("Fit to width", systemImage: "arrow.left.and.right") }
                    .labelStyle(.iconOnly)
            }
        }
    }

    @ViewBuilder private func block(width: CGFloat) -> some View {
        switch item.content {
        case .code(_, let text, _):
            SelectableCode(text: text, wrapWidth: wrap ? width : nil)
        case .table(_, .html(let html, _, _), _):
            let cardWidth = card ? width : nil
            ReaderMarkup(fragment: html, cardWidth: cardWidth, onSize: { markupSize = $0 })
                .frame(width: cardWidth ?? markupSize.width, height: markupSize.height)
        case .table(_, .native(let table, _), _):
            if card {
                MarkdownTableCards(table: table).frame(width: width)
            } else {
                MarkdownTableGrid(table: table).fixedSize()
            }
        case .mermaid(_, let text, let svg, let w, let h):
            if !source, let svg, let w, let h, w.isFinite, h.isFinite, w > 0, h > 0 {
                ReaderMarkup(fragment: svg, cardWidth: nil, onSize: nil)
                    .frame(width: w, height: h)
            } else {
                SelectableCode(text: text, wrapWidth: nil)
            }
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

/// The rich table or vector diagram lives in a script-free page. Its parent owns both scroll axes and zoom.
private struct ReaderMarkup: UIViewRepresentable {
    let fragment: String
    let cardWidth: CGFloat?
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
        view.scrollView.backgroundColor = .clear
        view.scrollView.isScrollEnabled = false
        view.allowsLinkPreview = false
        view.navigationDelegate = context.coordinator
        return view
    }

    func updateUIView(_ view: WKWebView, context: Context) {
        let coordinator = context.coordinator
        coordinator.onSize = onSize
        guard fragment != coordinator.fragment || cardWidth != coordinator.cardWidth else { return }
        coordinator.fragment = fragment
        coordinator.cardWidth = cardWidth
        let width = cardWidth.map { "\($0)px" } ?? "max-content"
        let document = """
        <!doctype html><meta charset="utf-8">
        <meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src data:; base-uri 'none'; form-action 'none'">
        <meta name="viewport" content="width=device-width, initial-scale=1, maximum-scale=1, user-scalable=no">
        <style>\(Self.stylesheet)
        main {display:flow-root;width:\(width)} main > svg {display:block;width:100vw!important;height:100vh!important;max-width:none!important}
        a {pointer-events:none} body {-webkit-text-size-adjust:100%}
        </style><main class="\(cardWidth == nil ? "" : "is-card")">\(fragment)</main>
        """
        coordinator.navigation = view.loadHTMLString(document, baseURL: nil)
    }

    @MainActor final class Coordinator: NSObject, WKNavigationDelegate {
        var fragment: String?
        var cardWidth: CGFloat?
        var navigation: WKNavigation?
        var onSize: ((CGSize) -> Void)?

        func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction) async -> WKNavigationActionPolicy {
            action.navigationType == .other && action.targetFrame?.isMainFrame == true &&
                action.request.url?.absoluteString == "about:blank" ? .allow : .cancel
        }

        func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
            guard navigation === self.navigation, onSize != nil else { return }
            // Labels are materialized only in the reader's card layout, outside the bridge payload.
            let measure = """
            (() => {
              const main = document.querySelector('main');
              if (main.classList.contains('is-card')) {
                const table = main.querySelector('table');
                const headers = Array.from(table.tHead.rows[0].cells, th => th.textContent);
                for (const row of table.tBodies[0].rows) {
                  for (const cell of row.cells) cell.dataset.colLabel = headers[cell.cellIndex];
                }
              }
              return [main.offsetWidth, main.offsetHeight];
            })()
            """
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
    let fitRequest: Int
    let content: Content

    init(viewport: CGSize, fitRequest: Int, @ViewBuilder content: () -> Content) {
        self.viewport = viewport
        self.fitRequest = fitRequest
        self.content = content()
    }

    func makeUIViewController(context: Context) -> CanvasController<Content> {
        CanvasController(content: content)
    }

    func updateUIViewController(_ controller: CanvasController<Content>, context: Context) {
        controller.update(content, viewport: viewport, fitRequest: fitRequest)
    }
}

@MainActor private final class CanvasController<Content: View>: UIViewController, UIScrollViewDelegate {
    let scroll = UIScrollView()
    let host: UIHostingController<Content>
    private var viewport = CGSize.zero
    private var natural = CGSize.zero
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

    func update(_ content: Content, viewport: CGSize, fitRequest: Int) {
        loadViewIfNeeded()
        host.rootView = content
        let size = host.sizeThatFits(in: viewport)
        if self.viewport != viewport || natural != size {
            self.viewport = viewport
            natural = size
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
