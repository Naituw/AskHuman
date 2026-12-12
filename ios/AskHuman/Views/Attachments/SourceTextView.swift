import AHProtocol
import SwiftUI
import UIKit
import WebKit

/// The complete text of a file as plain, selectable, monospaced text.
///
/// SwiftUI `Text` lays out its whole string up front, which stalls on the multi-megabyte sources the
/// app shows in full; a web view lays out lazily and scrolls natively. If the web content process is
/// killed (a very large file on a device short of memory), the file is handed to the system viewer
/// rather than left blank.
struct SourceText: View {
    let text: String
    let url: URL
    @State private var failed = false

    var body: some View {
        if failed {
            QuickLookPreview(url: url).ignoresSafeArea(edges: .bottom)
        } else {
            SourceTextWebView(text: text) { failed = true }
        }
    }
}

private struct SourceTextWebView: UIViewRepresentable {
    let text: String
    let onTerminate: () -> Void
    @Environment(\.sourceLines) private var lines
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    /// The search of the screen: the text is searched by the page's find (see `Find/`), which scrolls the text itself.
    @Environment(\.findSession) private var findSession

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeUIView(context: Context) -> WKWebView {
        let configuration = WKWebViewConfiguration()
        configuration.websiteDataStore = .nonPersistent()
        // The page is inert text, and its policy (`page`) lets no script of its own run. Turning scripts on is for the
        // app's own find, which the policy does not bind and which lives in a world of its own.
        configuration.defaultWebpagePreferences.allowsContentJavaScript = true
        let finder = WebDocumentFind(installingIn: configuration.userContentController)
        let view = WKWebView(frame: .zero, configuration: configuration)
        view.isOpaque = false
        view.backgroundColor = .clear
        view.scrollView.backgroundColor = .clear
        view.allowsLinkPreview = false
        view.navigationDelegate = context.coordinator
        view.accessibilityIdentifier = "asset-source-text"
        #if DEBUG
        view.isInspectable = true
        #endif
        finder.attach(view)
        context.coordinator.finder = finder
        return view
    }

    func updateUIView(_ view: WKWebView, context: Context) {
        let coordinator = context.coordinator
        coordinator.onTerminate = onTerminate
        coordinator.finder?.join(findSession)
        // The size follows Dynamic Type; reading the environment value above reruns this when it changes.
        _ = dynamicTypeSize
        let size = UIFont.preferredFont(forTextStyle: .footnote).pointSize
        // Compared by value: the very string that was loaded compares equal at no cost.
        guard coordinator.loadedText != text || coordinator.loadedSize != size || coordinator.loadedLines != lines else { return }
        coordinator.loadedText = text
        coordinator.loadedSize = size
        coordinator.loadedLines = lines
        view.loadHTMLString(Self.page(text, fontSize: size, lines: lines), baseURL: nil)
    }

    static func dismantleUIView(_ view: WKWebView, coordinator: Coordinator) {
        coordinator.finder?.detach(from: view.configuration.userContentController)
        coordinator.finder = nil
    }

    static func page(_ text: String, fontSize: CGFloat, lines: LineRange?) -> String {
        """
        <!doctype html><html><head><meta charset="utf-8">
        <meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'">
        <meta name="viewport" content="width=device-width, initial-scale=1">
        <meta name="color-scheme" content="light dark">
        <style>
        html{-webkit-text-size-adjust:none;background:transparent}
        body{margin:0;padding:16px;background:transparent;color:CanvasText}
        pre{margin:0;font:\(fontSize)px/1.45 ui-monospace,Menlo,monospace;white-space:pre;tab-size:4;-webkit-user-select:text;user-select:text}
        mark{scroll-margin-inline-start:16px;color:inherit;background:rgba(255,190,40,.32)}
        </style></head><body><pre>\(PreviewText.escapedForPre(text, highlighting: lines))</pre></body></html>
        """
    }

    @MainActor
    final class Coordinator: NSObject, WKNavigationDelegate {
        var onTerminate: () -> Void = {}
        var loadedText: String?
        var loadedSize: CGFloat?
        var loadedLines: LineRange?
        var finder: WebDocumentFind?

        func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
            onTerminate()
        }

        func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
            if loadedLines != nil {
                webView.evaluateJavaScript("document.querySelector('mark')?.scrollIntoView({block:'center',inline:'start'})", completionHandler: nil)
            }
            finder?.documentDidLoad()
        }
    }
}
