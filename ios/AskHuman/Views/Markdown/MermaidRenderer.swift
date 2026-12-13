import os
import WebKit

/// The document serializes its diagrams. A separate, short-lived web view draws them
/// so a WebContent crash during SVG generation cannot take the document with it.
@MainActor
final class MermaidRenderer: NSObject, WKNavigationDelegate {
    typealias Reply = @MainActor @Sendable (Any?, String?) -> Void

    private var view: WKWebView?
    private var reply: Reply?
    private var arguments: [String: Any] = [:]
    private var deadline: Task<Void, Never>?

    func draw(_ source: String, id: Int, dark: Bool, directory: URL, timeout: Double, reply: @escaping Reply) {
        self.reply = reply
        arguments = ["source": source, "id": id, "dark": dark]
        deadline = Task { [weak self] in
            do { try await Task.sleep(for: .seconds(timeout)) } catch { return }
            self?.reset()
        }
        if let view {
            render(in: view)
            return
        }

        let configuration = WKWebViewConfiguration()
        // A distinct data store keeps this job out of the document's WebContent process.
        configuration.websiteDataStore = .nonPersistent()
        // Measure in a stable phone viewport, even before SwiftUI sizes the document.
        let worker = WKWebView(frame: CGRect(x: 0, y: 0, width: 350, height: 740), configuration: configuration)
        view = worker
        worker.navigationDelegate = self
        worker.loadFileURL(directory.appendingPathComponent("diagram.html"), allowingReadAccessTo: directory)
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        render(in: webView)
    }

    private func render(in worker: WKWebView) {
        worker.__callAsyncJavaScript("return drawDiagram(source, id, dark)", arguments: arguments,
                                     inFrame: nil, in: .page) { [weak self, weak worker] result, _ in
            guard let self, let worker, worker === self.view else { return }
            guard let svg = result as? String else { return self.reset() }
            self.finish(svg)
        }
    }

    private func finish(_ svg: String?) {
        deadline?.cancel()
        deadline = nil
        arguments = [:]
        let respond = reply
        reply = nil
        respond?(svg, svg == nil ? "Diagram unavailable" : nil)
    }

    func releaseIfIdle() {
        if reply == nil { reset() }
    }

    func reset() {
        view?.navigationDelegate = nil
        view?.stopLoading()
        view = nil
        finish(nil)
    }

    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
        Logger(subsystem: "com.naituw.humaninloop.ios", category: "web-markdown")
            .notice("diagram process ended; keeping the document and showing source")
        reset()
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) { reset() }

    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) { reset() }

    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction) async -> WKNavigationActionPolicy {
        guard let url = action.request.url, url.isFileURL, url.lastPathComponent == "diagram.html" else { return .cancel }
        return .allow
    }
}
