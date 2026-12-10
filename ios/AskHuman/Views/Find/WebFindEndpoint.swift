import os
import UIKit
import WebKit

private let logger = Logger(subsystem: "com.naituw.humaninloop.ios", category: "find")

/// The app's side of `find.js`: the commands it sends to a web page, and what it makes of what the page says back
/// (the `find` script message). The page's find is the one the Mac popup runs (`htmlFindScript.js`), so a text is
/// matched the same way on both.
///
/// A message page has it among its own scripts. A document of its own (a source text, an HTML attachment) gets it as
/// user scripts in a world of its own (`WebFindEndpoint.install`), out of reach of the scripts of the document itself.
@MainActor
final class WebFindEndpoint {
    /// What the page found: how many hits, which one is current, and, once it brought one into view, where it is in
    /// the page (points from its top left).
    struct Result: Equatable {
        let seq: Int
        let total: Int
        let current: Int?
        let rect: CGRect?
    }

    /// A find shortcut typed on a keyboard while the page had it.
    struct Key: Equatable {
        enum Name: String { case find = "f", next = "g", escape = "Escape" }
        let name: Name
        let command: Bool
        let control: Bool
        let shift: Bool
        let option: Bool
    }

    /// The scripts that are loaded in the bundle's page folder: the shared runtime and the page's controller.
    static let scriptNames = ["htmlFindScript", "find"]
    static let handlerName = "find"
    /// The world a document's find lives in.
    static let world = WKContentWorld.world(name: "askhuman-find")

    weak var webView: WKWebView?
    let world: WKContentWorld
    var onResult: ((Result) -> Void)?
    var onKey: ((Key) -> Void)?
    /// The number of the last command sent. A page answers each with it, and what answers an older one is stale.
    private(set) var seq = 0

    init(world: WKContentWorld) {
        self.world = world
    }

    // MARK: commands

    func start(_ query: String, caseSensitive: Bool, completion: @escaping (Bool) -> Void = { _ in }) {
        seq += 1
        run("AHFind.start(\(WebStrings.literal(query)), \(caseSensitive ? "true" : "false"), \(seq))", completion: completion)
    }

    func select(_ index: Int?, navigate: Bool) {
        seq += 1
        run("AHFind.select(\(index ?? -1), \(navigate ? "true" : "false"), \(seq))")
    }

    func stop() {
        seq += 1
        run("AHFind.stop()")
    }

    /// The words selected in the page, tidied (or `nil`).
    func selection() async -> String? {
        guard let webView else { return nil }
        // The Objective-C call (`__evaluateJavaScript`, which WebKit marks as refined for Swift, with a handler of
        // `(value, error)`), not the async or `Result` forms: those are symbols of `libswiftWebKit.dylib` for a deployment
        // target below iOS 18.4, a library the systems from 18.4 on do not have, so the app that links it never starts there
        // (`scripts/lint-repo-invariants.mjs` keeps them out).
        let text: String? = await withCheckedContinuation { continuation in
            webView.__evaluateJavaScript("typeof AHFind === 'object' ? AHFind.selection() : ''", inFrame: nil, in: world) { value, _ in
                continuation.resume(returning: value as? String)
            }
        }
        guard let text, !text.isEmpty else { return nil }
        return text
    }

    private func run(_ script: String, completion: @escaping (Bool) -> Void = { _ in }) {
        guard let webView else {
            completion(false)
            return
        }
        let guarded = "typeof AHFind === 'object' ? (\(script), 1) : 0"
        webView.__evaluateJavaScript(guarded, inFrame: nil, in: world) { value, error in
            if let error {
                logger.notice("the page did not take the command: \(error.localizedDescription, privacy: .public)")
                completion(false)
            } else {
                completion((value as? NSNumber)?.intValue == 1)
            }
        }
    }

    // MARK: answers

    /// Takes one `find` script message.
    func receive(_ body: Any) {
        guard let dict = body as? [String: Any], let type = dict["type"] as? String else { return }
        switch type {
        case "result":
            guard let seq = (dict["seq"] as? NSNumber)?.intValue, seq == self.seq,
                  let total = (dict["total"] as? NSNumber)?.intValue, total >= 0 else { return }
            let current = (dict["current"] as? NSNumber)?.intValue
            onResult?(Result(
                seq: seq, total: total,
                current: current.flatMap { $0 >= 0 && $0 < total ? $0 : nil },
                rect: Self.rect(dict["rect"])
            ))
        case "key":
            guard let raw = dict["key"] as? String, let name = Key.Name(rawValue: raw) else { return }
            onKey?(Key(
                name: name,
                command: dict["metaKey"] as? Bool ?? false,
                control: dict["ctrlKey"] as? Bool ?? false,
                shift: dict["shiftKey"] as? Bool ?? false,
                option: dict["altKey"] as? Bool ?? false
            ))
        default:
            break
        }
    }

    private static func rect(_ value: Any?) -> CGRect? {
        guard let dict = value as? [String: Any],
              let top = (dict["top"] as? NSNumber)?.doubleValue, let left = (dict["left"] as? NSNumber)?.doubleValue,
              let width = (dict["width"] as? NSNumber)?.doubleValue, let height = (dict["height"] as? NSNumber)?.doubleValue,
              top.isFinite, left.isFinite, width.isFinite, height.isFinite else { return nil }
        return CGRect(x: left, y: top, width: max(0, width), height: max(0, height))
    }

    // MARK: documents of their own

    /// The text of the scripts, read once. Empty when the app lacks them (a search then finds nothing).
    private static let scriptSource: String = {
        let directory = Bundle.main.url(forResource: "WebMarkdown", withExtension: nil)
        let parts = scriptNames.compactMap { name -> String? in
            guard let url = directory?.appendingPathComponent("\(name).js"),
                  let text = try? String(contentsOf: url, encoding: .utf8), !text.isEmpty else {
                logger.error("\(name, privacy: .public).js is missing from the app bundle")
                return nil
            }
            return text
        }
        return parts.count == scriptNames.count ? parts.joined(separator: "\n") : ""
    }()

    /// Gives a document's web view the find: the scripts in the world of their own, and the channel they answer on.
    static func install(in controller: WKUserContentController, handler: any WKScriptMessageHandler) {
        guard !scriptSource.isEmpty else { return }
        controller.addUserScript(WKUserScript(source: scriptSource, injectionTime: .atDocumentEnd, forMainFrameOnly: true, in: world))
        controller.add(handler, contentWorld: world, name: handlerName)
    }

    static func uninstall(from controller: WKUserContentController) {
        controller.removeScriptMessageHandler(forName: handlerName, contentWorld: world)
    }
}

/// Passes the script messages of a document's find on without keeping the endpoint's owner alive.
@MainActor
final class WebFindMessageProxy: NSObject, WKScriptMessageHandler {
    private weak var endpoint: WebFindEndpoint?

    init(endpoint: WebFindEndpoint) {
        self.endpoint = endpoint
    }

    func userContentController(_ userContentController: WKUserContentController, didReceive message: WKScriptMessage) {
        endpoint?.receive(message.body)
    }
}
