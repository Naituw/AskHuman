import AHProtocol
import SwiftUI
import UIKit
import WebKit

/// The bundled source page draws only the visible chunks of a file. If WebContent runs out of
/// memory, hand the original file to the system viewer.
struct SourceText: View {
    let text: String
    let url: URL
    var fileName: String? = nil
    var language: String? = nil
    @State private var failed = false

    private static let sourceURL: URL? = {
        guard let directory = Bundle.main.url(forResource: "WebMarkdown", withExtension: nil) else { return nil }
        let url = directory.appendingPathComponent("source.html")
        return FileManager.default.fileExists(atPath: url.path) ? url : nil
    }()

    var body: some View {
        if !failed, let sourceURL = Self.sourceURL {
            SourceTextWebView(sourceURL: sourceURL, text: text, fileName: fileName ?? url.lastPathComponent, language: language) {
                failed = true
            }
            // WebKit can expose the rows directly in the accessibility tree. Keep a named container for the file.
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier(SourceTextWebView.identifier)
        } else {
            QuickLookPreview(url: url).ignoresSafeArea(edges: .bottom)
        }
    }
}

private struct SourceTextWebView: UIViewRepresentable {
    static let identifier = "asset-source-text"
    let sourceURL: URL
    let text: String
    let fileName: String
    let language: String?
    let onTerminate: () -> Void
    @Environment(\.sourceLines) private var lines
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @Environment(\.findSession) private var findSession

    func makeCoordinator() -> Coordinator { Coordinator(sourceURL: sourceURL, onTerminate: onTerminate) }

    func makeUIView(context: Context) -> WKWebView {
        let configuration = WKWebViewConfiguration()
        configuration.websiteDataStore = .nonPersistent()
        configuration.defaultWebpagePreferences.allowsContentJavaScript = true
        // The page's own Find searches the full file, including rows outside the mounted DOM.
        let coordinator = context.coordinator
        let finder = coordinator.finder
        finder.readiness = { [weak coordinator] in coordinator?.isRendered ?? false }
        let controller = configuration.userContentController
        controller.add(WebFindMessageProxy(endpoint: finder.endpoint), contentWorld: .page, name: WebFindEndpoint.handlerName)
        controller.add(SourceMessageProxy(coordinator), contentWorld: .page, name: "source")

        let view = WKWebView(frame: .zero, configuration: configuration)
        view.isOpaque = false
        view.backgroundColor = .clear
        view.scrollView.backgroundColor = .clear
        view.scrollView.bounces = false
        view.allowsLinkPreview = false
        view.navigationDelegate = coordinator
        view.accessibilityIdentifier = Self.identifier
        #if DEBUG
        view.isInspectable = true
        #endif
        finder.endpoint.webView = view
        let directory = sourceURL.deletingLastPathComponent()
        view.loadFileURL(sourceURL, allowingReadAccessTo: directory)
        return view
    }

    func updateUIView(_ view: WKWebView, context: Context) {
        let coordinator = context.coordinator
        coordinator.onTerminate = onTerminate
        coordinator.finder.join(findSession)
        // Reading the environment subscribes the view to Dynamic Type changes.
        _ = dynamicTypeSize
        let size = UIFont.preferredFont(forTextStyle: .footnote).pointSize
        coordinator.update(Document(text: text, filename: fileName, language: language, lines: lines), fontSize: size)
    }

    static func dismantleUIView(_ view: WKWebView, coordinator: Coordinator) {
        coordinator.finder.leave()
        coordinator.finder.endpoint.webView = nil
        let controller = view.configuration.userContentController
        controller.removeScriptMessageHandler(forName: WebFindEndpoint.handlerName, contentWorld: .page)
        controller.removeScriptMessageHandler(forName: "source", contentWorld: .page)
        view.navigationDelegate = nil
    }

    struct Document: Equatable {
        let text: String
        let filename: String
        let language: String?
        let lines: LineRange?

        @MainActor
        func renderScript(fontSize: CGFloat) -> String {
            struct Options: Encodable {
                let filename: String
                let language: String?
                let lines: [String: Int]?
                let fontSize: CGFloat
            }
            let options = Options(
                filename: filename, language: language,
                lines: lines.map { ["start": $0.start, "end": $0.end] }, fontSize: fontSize
            )
            return "AHSource.render(\(WebStrings.literal(text)), \(WebStrings.jsonLiteral(options, fallback: "{}")))"
        }
    }

    @MainActor
    final class SourceMessageProxy: NSObject, WKScriptMessageHandler {
        private weak var coordinator: Coordinator?

        init(_ coordinator: Coordinator) {
            self.coordinator = coordinator
        }

        func userContentController(_ userContentController: WKUserContentController, didReceive message: WKScriptMessage) {
            guard let body = message.body as? [String: Any], body["type"] as? String == "ready" else { return }
            coordinator?.pageDidLoad()
        }
    }

    @MainActor
    final class Coordinator: NSObject, WKNavigationDelegate {
        let finder = WebFindParticipant(endpoint: WebFindEndpoint(world: .page))
        var onTerminate: () -> Void
        private var initialURL: URL?
        private var pageReady = false
        private(set) var isRendered = false
        private var document: Document?
        private var fontSize: CGFloat = 0

        init(sourceURL: URL, onTerminate: @escaping () -> Void) {
            initialURL = sourceURL
            self.onTerminate = onTerminate
        }

        func update(_ document: Document, fontSize: CGFloat) {
            let changed = self.document != document
            let resized = self.fontSize != fontSize
            self.document = document
            self.fontSize = fontSize
            if changed {
                render()
            } else if resized, isRendered {
                resize()
            }
        }

        func pageDidLoad() {
            guard !pageReady else { return }
            pageReady = true
            render()
        }

        private func render() {
            guard pageReady, let document, let view = finder.endpoint.webView else { return }
            isRendered = false
            let size = fontSize
            view.__evaluateJavaScript(document.renderScript(fontSize: size), inFrame: nil, in: .page) { [weak self] value, error in
                guard let self, self.document == document else { return }
                guard error == nil, (value as? NSNumber)?.intValue == 1 else {
                    self.onTerminate()
                    return
                }
                self.isRendered = true
                if self.fontSize != size { self.resize() }
                self.finder.pageIsReady()
            }
        }

        // Reflow the mounted rows in place so the reader keeps their position and current Find hit.
        private func resize() {
            finder.endpoint.webView?.__evaluateJavaScript("AHSource.setFontSize(\(fontSize))", inFrame: nil, in: .page) { _, _ in }
        }

        func webView(
            _ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
            decisionHandler: @escaping @MainActor @Sendable (WKNavigationActionPolicy) -> Void
        ) {
            guard let initialURL, action.targetFrame?.isMainFrame == true,
                  action.request.url?.standardizedFileURL == initialURL.standardizedFileURL else {
                decisionHandler(.cancel)
                return
            }
            self.initialURL = nil
            decisionHandler(.allow)
        }

        func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
            pageDidLoad()
        }

        func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
            onTerminate()
        }

        func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
            onTerminate()
        }

        func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
            onTerminate()
        }
    }
}
