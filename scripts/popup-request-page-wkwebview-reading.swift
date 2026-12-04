// Run from the repository root: node scripts/development/popup-request-page-wkwebview-reading.mjs
// With Vite already running: xcrun swiftc -parse-as-library scripts/popup-request-page-wkwebview-reading.swift -o /tmp/askhuman-reading
// Then run /tmp/askhuman-reading http://127.0.0.1:5173/ in a logged-in macOS desktop session.
import AppKit
import WebKit

private struct CheckError: LocalizedError {
    let message: String
    var errorDescription: String? { message }
}

private struct Scenario {
    let start: String
    let action: String
    var short = false
    var withdraw = false

    var name: String { action == "arrive" ? (short ? "short question" : "long question") : action }
    var noteCount: Int { start.split(separator: ",").count - 1 }

    func url(base: URL) -> URL {
        let url = base.appendingPathComponent("prototype/popup-note-group-live.html")
        var query = [
            URLQueryItem(name: "verify", value: ""),
            URLQueryItem(name: "mixed", value: ""),
            URLQueryItem(name: "start", value: start),
            URLQueryItem(name: "paragraphs", value: "60"),
        ]
        if action == "arrive" { query.append(URLQueryItem(name: "hold", value: "q1")) }
        if short { query.append(URLQueryItem(name: "questionCount", value: "1")) }
        var components = URLComponents(url: url, resolvingAgainstBaseURL: false)!
        components.queryItems = query
        return components.url!
    }
}

private struct Measurement: Codable {
    let stage: String
    let shift: Double
}

private struct ResultRow: Encodable {
    let scenario: String
    let start: String
    let measurements: [Measurement]
}

private struct Report: Encodable {
    let thresholdCssPx = 1.0
    let scenarios: [ResultRow]
    let passed: Bool

    init(scenarios: [ResultRow]) {
        self.scenarios = scenarios
        let limit = thresholdCssPx
        passed = scenarios.allSatisfy { row in row.measurements.allSatisfy { abs($0.shift) <= limit } }
    }
}

@MainActor
private final class Navigation: NSObject, WKNavigationDelegate {
    private var pending: CheckedContinuation<Void, Error>?

    func load(_ url: URL, in webView: WKWebView) async throws {
        try await withCheckedThrowingContinuation { continuation in
            pending = continuation
            webView.load(URLRequest(url: url))
        }
    }

    private func complete(_ result: Result<Void, Error>) {
        let continuation = pending
        pending = nil
        continuation?.resume(with: result)
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) { complete(.success(())) }
    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) { complete(.failure(error)) }
    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
        complete(.failure(error))
    }
}

@main
private enum ReadingCheck {
    @MainActor static func main() {
        let app = NSApplication.shared
        guard app.setActivationPolicy(.accessory) else { fail("Could not set the accessory activation policy") }
        Task { @MainActor in
            do {
                guard CommandLine.arguments.count == 2, let base = URL(string: CommandLine.arguments[1]) else {
                    throw CheckError(message: "Usage: askhuman-reading <Vite base URL>")
                }
                let report = try await run(base: base)
                print(String(decoding: try JSONEncoder().encode(report), as: UTF8.self))
                exit(report.passed ? 0 : 1)
            } catch {
                fail(error.localizedDescription)
            }
        }
        app.run()
    }

    private static func fail(_ message: String) -> Never {
        FileHandle.standardError.write(Data("WKWebView reading check: \(message)\n".utf8))
        exit(1)
    }

    @MainActor private static func run(base: URL) async throws -> Report {
        guard let screen = NSScreen.main else { throw CheckError(message: "A desktop session with a display is required") }
        let area = screen.visibleFrame
        let width = 900, height = 720
        let window = NSPanel(
            contentRect: NSRect(x: area.maxX - CGFloat(width) - 12, y: area.minY + 12, width: CGFloat(width), height: CGFloat(height)),
            styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false
        )
        window.isReleasedWhenClosed = false
        window.hidesOnDeactivate = false
        window.ignoresMouseEvents = true
        let configuration = WKWebViewConfiguration()
        configuration.websiteDataStore = .nonPersistent()
        let webView = WKWebView(frame: window.contentView!.bounds, configuration: configuration)
        window.contentView = webView
        // Keep the full-size view attached to an on-screen window. A hidden or detached WebView can miss the clamp.
        // Ordering without activation or a key window leaves the existing app's keyboard focus in place.
        window.orderFrontRegardless()
        func close() {
            webView.stopLoading()
            window.close()
        }
        defer { close() }

        let navigation = Navigation()
        webView.navigationDelegate = navigation
        let scenarios = ["1,2,3,90", "1,2,90", "2,90"].flatMap { start in
            [
                Scenario(start: start, action: "arrive"),
                Scenario(start: start, action: "arrive", short: true, withdraw: start == "1,2,3,90"),
            ]
        } + [
            Scenario(start: "1,2,3,90", action: "remove oldest note"),
            Scenario(start: "1,2,3,90", action: "append note"),
        ]
        var rows: [ResultRow] = []
        for scenario in scenarios {
            let stage = "\(scenario.start), \(scenario.name)"
            let watchdog = Task { @MainActor in
                do { try await Task.sleep(nanoseconds: 25_000_000_000) } catch { return }
                close()
                fail("Timed out during \(stage)")
            }
            defer { watchdog.cancel() }
            do {
                try await navigation.load(scenario.url(base: base), in: webView)
                let result = try await webView.callAsyncJavaScript(
                    measure, arguments: [
                        "action": scenario.action, "noteCount": scenario.noteCount, "short": scenario.short,
                        "withdraw": scenario.withdraw, "width": width, "height": height,
                    ],
                    in: nil, contentWorld: .page
                )
                guard let json = result as? String else {
                    throw CheckError(message: "Expected a JSON string from the reading probe")
                }
                let measurements = try JSONDecoder().decode([Measurement].self, from: Data(json.utf8))
                rows.append(ResultRow(scenario: scenario.name, start: scenario.start, measurements: measurements))
            } catch {
                throw CheckError(message: "\(stage): \(error)")
            }
        }
        guard window.isVisible, !window.isKeyWindow, !NSApplication.shared.isActive else {
            throw CheckError(message: "Expected a visible, non-key window in an inactive app "
                + "(visible: \(window.isVisible), key: \(window.isKeyWindow), active: \(NSApplication.shared.isActive))")
        }
        return Report(scenarios: rows)
    }

    private static let measure = #"""
    const paint = () => new Promise(resolve => requestAnimationFrame(() => {
      const channel = new MessageChannel();
      channel.port1.onmessage = () => {
        channel.port1.close();
        channel.port2.close();
        resolve();
      };
      channel.port2.postMessage(null);
    }));
    async function wait(label, ready) {
      const deadline = performance.now() + 8000;
      while (performance.now() < deadline) {
        await paint();
        if (ready()) return;
      }
      throw new Error("Timed out waiting for " + label);
    }
    const visit = () => document.querySelector(
      ".inbox-root[data-view=expanded][data-shifting=no] .inbox-request:not([data-answer-phase]):not([inert])");
    const content = () => visit()?.querySelector(".content");
    const notes = () => content()?.querySelectorAll(":scope > .note-message");
    const layoutComplete = () => __ng.calls.findLastIndex(call => call.command === "popup_inbox_finish") >
      __ng.calls.findLastIndex(call => call.command === "popup_inbox_layout");
    const settled = () => content() && layoutComplete() && !content().getAnimations({ subtree: true }).some(
      animation => animation.playState === "running" && Number.isFinite(animation.effect.getComputedTiming().endTime));

    if (innerWidth !== width || innerHeight !== height || document.visibilityState !== "visible") {
      throw new Error("Expected a visible " + width + " × " + height + " viewport");
    }
    await wait("initial notes", () => window.__ng && notes()?.length === noteCount && settled() &&
      notes()[noteCount - 1].querySelectorAll("p").length >= 60 && content().querySelector(".todo-section"));
    const scroller = content();
    scroller.scrollTop = scroller.scrollHeight;
    await paint();
    await paint();
    if (Math.abs(scroller.scrollHeight - scroller.clientHeight - scroller.scrollTop) > 1) {
      throw new Error("Initial reading position is not at the bottom");
    }
    const viewport = scroller.getBoundingClientRect();
    const range = document.createRange();
    const paragraphs = Array.from(notes()[noteCount - 1].querySelectorAll("p")).reverse();
    const line = paragraphs.map(p => p.firstChild).find(text => {
      range.setStart(text, text.length - 1);
      range.setEnd(text, text.length);
      const bounds = range.getBoundingClientRect();
      return bounds.top < viewport.bottom && bounds.bottom > viewport.top;
    });
    if (!line) throw new Error("No visible reading line at the bottom");
    const readingY = () => {
      if (content() !== scroller || !line.isConnected || range.startContainer !== line) {
        throw new Error("The original scroller or reading line was replaced");
      }
      return range.getBoundingClientRect().top;
    };

    const measurements = [];
    const before = readingY();
    const record = (stage, baseline = before) => measurements.push({ stage, shift: readingY() - baseline });
    if (action === "arrive") {
      __ng.addQuestion(1);
      await wait("held question", () => layoutComplete() && content()?.querySelector(".question-status[role=status]") &&
        __ng.calls.some(call => call.command === "popup_init" && call.args.requestId === "q1"));
      await paint();
      record("loading");
      __ng.releaseReady();
      const question = short ? '.question-pane[data-note-member="q1"]' : '.q-card[data-note-member="q1"][data-q-index="7"]';
      await wait("ready question", () => content()?.querySelector(question) && settled());
      await paint();
      record("ready");
      if (withdraw) {
        // Stay on the same line after arrival. Scrolling beneath the notes could make that line unreachable on removal.
        const ready = readingY();
        await __ng.end("q1", true);
        await wait("question withdrawal", () => !content()?.querySelector(question) && notes()?.length === noteCount && settled());
        await paint();
        record("withdrawn", ready);
      }
    } else {
      const remove = action === "remove oldest note";
      if (remove) await __ng.end("n1");
      else __ng.add(4);
      await wait(action, () => notes()?.length === noteCount + (remove ? -1 : 1) && settled());
      await paint();
      record("settled");
    }
    return JSON.stringify(measurements);
    """#
}
