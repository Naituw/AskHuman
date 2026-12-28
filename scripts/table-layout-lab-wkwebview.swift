// Headless macOS WKWebView runner for scripts/table-layout-lab.mjs.
// Evaluates real WebKit column layout metrics across platforms & viewports and
// optionally captures a full-page PNG screenshot without stealing desktop focus.

import AppKit
import Foundation
import WebKit

private struct RunnerOptions {
    var htmlPath = ""
    // An empty list lets each report select its own supported views.
    var platforms: [String] = []
    var viewports: [Int] = [358, 560, 613, 720, 930]
    var pageZoom: CGFloat = 1
    var screenshotPath: String?
    var screenshotPlatform = "desktop"
    var screenshotViewport = 613
}

private enum RunnerError: LocalizedError {
    case usage(String)
    case evalFailed(String)

    var errorDescription: String? {
        switch self {
        case .usage(let msg): return msg
        case .evalFailed(let msg): return msg
        }
    }
}

private func parseArgs(_ args: [String]) throws -> RunnerOptions {
    var opts = RunnerOptions()
    var i = 1
    while i < args.count {
        let arg = args[i]
        switch arg {
        case "--html":
            i += 1
            guard i < args.count else { throw RunnerError.usage("Missing value for --html") }
            opts.htmlPath = args[i]
        case "--platforms":
            i += 1
            guard i < args.count else { throw RunnerError.usage("Missing value for --platforms") }
            opts.platforms = args[i].split(separator: ",").map(String.init)
        case "--viewports":
            i += 1
            guard i < args.count else { throw RunnerError.usage("Missing value for --viewports") }
            opts.viewports = args[i].split(separator: ",").compactMap { Int($0) }
        case "--page-zoom":
            i += 1
            guard i < args.count, let zoom = Double(args[i]), zoom.isFinite, zoom > 0 else {
                throw RunnerError.usage("Expected a positive number for --page-zoom")
            }
            opts.pageZoom = CGFloat(zoom)
        case "--screenshot":
            i += 1
            guard i < args.count else { throw RunnerError.usage("Missing value for --screenshot") }
            opts.screenshotPath = args[i]
        case "--screenshot-platform":
            i += 1
            guard i < args.count else { throw RunnerError.usage("Missing value for --screenshot-platform") }
            opts.screenshotPlatform = args[i]
        case "--screenshot-viewport":
            i += 1
            guard i < args.count else { throw RunnerError.usage("Missing value for --screenshot-viewport") }
            opts.screenshotViewport = Int(args[i]) ?? 613
        default:
            throw RunnerError.usage("Unknown argument: \(arg)")
        }
        i += 1
    }
    guard !opts.htmlPath.isEmpty else {
        throw RunnerError.usage("Missing required --html <path>")
    }
    return opts
}

@MainActor
private final class LoaderDelegate: NSObject, WKNavigationDelegate {
    private var continuation: CheckedContinuation<Void, Error>?

    func load(fileURL: URL, in webView: WKWebView) async throws {
        try await withCheckedThrowingContinuation { cont in
            self.continuation = cont
            webView.navigationDelegate = self
            webView.loadFileURL(fileURL, allowingReadAccessTo: fileURL.deletingLastPathComponent())
        }
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        continuation?.resume()
        continuation = nil
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
        continuation?.resume(throwing: error)
        continuation = nil
    }

    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
        continuation?.resume(throwing: error)
        continuation = nil
    }
}

@MainActor
private func evalJson(_ js: String, in webView: WKWebView) async throws -> String {
    let value = try await webView.evaluateJavaScript(js)
    guard let text = value as? String else {
        throw RunnerError.evalFailed("Expected JSON string from WKWebView, got: \(String(describing: value))")
    }
    return text
}

@MainActor
private func captureScreenshot(
    webView: WKWebView,
    window: NSWindow,
    platform: String,
    viewport: Int,
    outputPath: String
) async throws {
    let captureWidth: CGFloat = min(2200, max(1440, CGFloat(viewport * 3 + 160)))
    let preFrame = NSRect(x: 0, y: 0, width: captureWidth, height: 1200)
    window.setContentSize(preFrame.size)
    webView.frame = preFrame

    let configJs = """
    JSON.stringify(window.__TABLE_LAB__.configure({
      platform: \(String(reflecting: platform)),
      viewport: \(viewport),
      theme: "dark",
      layout: "side-by-side",
      filter: "all"
    }))
    """
    let raw = try await evalJson(configJs, in: webView)
    var contentHeight: CGFloat = 1400
    if let data = raw.data(using: .utf8),
       let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
       let h = obj["height"] as? Double {
        contentHeight = CGFloat(min(max(h + 24, 600), 12000))
    }

    let frame = NSRect(x: 0, y: 0, width: captureWidth, height: contentHeight)
    window.setContentSize(frame.size)
    webView.frame = frame

    // Flush synchronous WebKit layout in offscreen window (rAF is throttled offscreen).
    _ = try await webView.evaluateJavaScript("document.documentElement.offsetHeight")
    try await Task.sleep(for: .milliseconds(80))

    let snapConfig = WKSnapshotConfiguration()
    snapConfig.rect = NSRect(x: 0, y: 0, width: captureWidth, height: contentHeight)
    snapConfig.snapshotWidth = NSNumber(value: Int(captureWidth))

    let image: NSImage = try await withCheckedThrowingContinuation { cont in
        webView.takeSnapshot(with: snapConfig) { img, err in
            if let err {
                cont.resume(throwing: err)
            } else if let img {
                cont.resume(returning: img)
            } else {
                cont.resume(throwing: RunnerError.evalFailed("WKWebView returned nil snapshot image"))
            }
        }
    }

    guard let tiff = image.tiffRepresentation,
          let rep = NSBitmapImageRep(data: tiff),
          let png = rep.representation(using: .png, properties: [:]) else {
        throw RunnerError.evalFailed("Failed to encode snapshot PNG")
    }
    let outUrl = URL(fileURLWithPath: outputPath)
    try FileManager.default.createDirectory(at: outUrl.deletingLastPathComponent(), withIntermediateDirectories: true)
    try png.write(to: outUrl)
}

@main
struct TableLayoutLabRunner {
    @MainActor
    static func main() async {
        let app = NSApplication.shared
        app.setActivationPolicy(.prohibited)

        do {
            let opts = try parseArgs(CommandLine.arguments)
            let htmlUrl = URL(fileURLWithPath: opts.htmlPath)

            let window = NSWindow(
                contentRect: NSRect(x: -10000, y: -10000, width: 1440, height: 1200),
                styleMask: [.borderless],
                backing: .buffered,
                defer: false
            )
            let config = WKWebViewConfiguration()
            config.websiteDataStore = .nonPersistent()
            let webView = WKWebView(frame: NSRect(x: 0, y: 0, width: 1440, height: 1200), configuration: config)
            window.contentView = webView
            webView.pageZoom = opts.pageZoom

            let delegate = LoaderDelegate()
            try await delegate.load(fileURL: htmlUrl, in: webView)
            _ = try await webView.callAsyncJavaScript("await window.__LAB_READY__", arguments: [:], in: nil, contentWorld: .page)

            let platformsJson = try String(
                data: JSONSerialization.data(withJSONObject: opts.platforms),
                encoding: .utf8
            ) ?? "[]"
            let viewportsJson = try String(
                data: JSONSerialization.data(withJSONObject: opts.viewports),
                encoding: .utf8
            ) ?? "[358,560,613,720,930]"

            let evalJs = "JSON.stringify(window.__TABLE_LAB__.evaluateAll(\(platformsJson), \(viewportsJson)))"
            let reportJson = try await evalJson(evalJs, in: webView)

            if let screenshotPath = opts.screenshotPath {
                try await captureScreenshot(
                    webView: webView,
                    window: window,
                    platform: opts.screenshotPlatform,
                    viewport: opts.screenshotViewport,
                    outputPath: screenshotPath
                )
            }

            FileHandle.standardOutput.write(Data((reportJson + "\n").utf8))
            exit(0)
        } catch {
            let msg = "table-layout-lab-wkwebview error: \(error.localizedDescription)\n"
            FileHandle.standardError.write(Data(msg.utf8))
            exit(1)
        }
    }
}
