#if DEBUG
import UIKit
import WebKit
import AHMock
import AHStore
@testable import AHCore

/// Mock events and observations travel out of band so that a test never has to dismiss a keyboard, menu or sheet.
@MainActor
final class SessionPageFixture {
    private let store: AppStore
    private let backend: MockBackend
    private let scenario: MockBackend.Scenario
    private let dir: URL
    private let composition = ArrivalCompositionProbe()
    private var armed = false
    private var heldBodyPrefix: String?
    private var releaseHeight: (() -> Void)?

    static func start(store: AppStore, backend: MockBackend, scenario: MockBackend.Scenario, drafts: DraftStore) -> SessionPageFixture? {
        store.mixedRequestPages = true
        if scenario == .sessionPageWebLimit {
            let saved = DraftAnnotation(id: 1, start: 0, end: 5, quote: "Cedar", note: "Saved on the question")
            drafts.save(Draft(answers: [DraftAnswer()], annotations: [saved]), key: CachedRequest.key(MockData.homeMacId, "req-session-question"))
        }
        if scenario == .sessionPageQuestionFirst {
            let saved = DraftAnnotation(id: 1, start: 0, end: 7, quote: "Juniper", note: "Saved on the note")
            drafts.save(Draft(answers: [DraftAnswer()], annotations: [saved]), key: CachedRequest.key(MockData.homeMacId, "req-note-group-1"))
        }
        guard let token = UserDefaults.standard.string(forKey: "AHSessionPageFixture") else { return nil }
        return SessionPageFixture(store: store, backend: backend, scenario: scenario, token: token)
    }

    private init(store: AppStore, backend: MockBackend, scenario: MockBackend.Scenario, token: String) {
        self.store = store
        self.backend = backend
        self.scenario = scenario
        heldBodyPrefix = scenario == .sessionPageReading ? "## A long report" : nil
        dir = URL(fileURLWithPath: "/tmp/ah-session-page-" + token)
        CFNotificationCenterAddObserver(CFNotificationCenterGetDarwinNotifyCenter(), Unmanaged.passUnretained(self).toOpaque(), { _, observer, _, _, _ in
            let fixture = Unmanaged<SessionPageFixture>.fromOpaque(observer!).takeUnretainedValue()
            Task { @MainActor in await fixture.runCommand() }
        }, ("com.naituw.askhuman.session-page." + token) as CFString, nil, .deliverImmediately)
    }

    /// Hold this body at its actual placeholder. Release the renderer's own settled height.
    func hold(_ text: String, settled: Bool, deliver: @escaping () -> Void) -> Bool {
        guard let heldBodyPrefix, text.hasPrefix(heldBodyPrefix) else { return false }
        if settled { releaseHeight = deliver }
        return true
    }

    private var window: UIWindow {
        UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.flatMap(\.windows).first(where: \.isKeyWindow)!
    }

    private func runCommand() async {
        let command = try! String(contentsOf: dir.appendingPathComponent("command"), encoding: .utf8)
        let parts = command.components(separatedBy: "|")
        var result: [String: Any] = [:]
        switch parts[1] {
        case "passage": await backend.admitPassageQuestion()
        case "heldNote":
            heldBodyPrefix = "Held passage " + parts[2]
            await backend.admitHeldPassageNote(Int(parts[2])!)
        case "cursors":
            result["values"] = await backend.sessionHistoryCalls.map { $0.beforeId ?? "-" }
        case "geometry":
            let visit = store.noteVisit!
            let marker = ArrivalLayout.descendants(of: window).compactMap { $0 as? RequestReadingAnchorView }.first {
                $0.anchor.owner == visit.question!.id && $0.name == "question-" + parts[2]
            }!
            var parent = marker.superview
            while !(parent is UIScrollView) { parent = parent!.superview }
            let scroll = parent as! UIScrollView
            let top = scroll.contentOffset.y + scroll.adjustedContentInset.top
            result["top"] = top
            result["maximum"] = scroll.contentSize.height - scroll.bounds.height + scroll.adjustedContentInset.top + scroll.adjustedContentInset.bottom
            result["distance"] = top - marker.convert(marker.bounds, to: scroll).minY
            result["height"] = marker.bounds.height
            if let exchange = ArrivalLayout.descendants(of: scroll).compactMap({ $0 as? SessionThreadAnchorView }).first(where: { $0.name == "thread-newest" }) {
                result["exchangeY"] = exchange.convert(exchange.bounds, to: scroll).minY - top
            }
            result["savedTop"] = store.requestReadPosition(for: visit.id)?.fallback
        case "question": await backend.admitSessionQuestion(withPlainBodies: scenario == .sessionPageWebLimit)
        case "note": await backend.admitSessionNote(Int(parts[2])!)
        case "finish": await backend.simulateFinishedElsewhere(requestId: parts[2])
        case "arm":
            if !armed, store.noteVisit!.members.map(\.requestId).joined(separator: ",") == parts[2] {
                armed = true
                result["mark"] = composition.arm(in: window, identifier: "answer-text-0", selection: NSRange(location: 1, length: 3))
            }
        case "release":
            heldBodyPrefix = nil
            releaseHeight!()
            releaseHeight = nil
        case "sample":
            let visit = store.noteVisit!
            result["members"] = visit.members.map(\.requestId)
            result["mark"] = composition.sample
            result["expanded"] = visit.notes.first(where: { $0.id == visit.expandedID })?.requestId
            result["held"] = releaseHeight != nil
            result["reduceMotion"] = UIAccessibility.isReduceMotionEnabled
            if let question = visit.question { result["seen"] = store.composer(for: question)!.seen.sorted() }
            result["drafts"] = Dictionary(uniqueKeysWithValues: visit.members.map { ($0.requestId, store.composer(for: $0)!.answers[0].text) })
        case "web":
            let views = ArrivalLayout.descendants(of: window).compactMap { $0 as? WKWebView }
            result["count"] = views.count
            var bodies: [String: [String]] = [:]
            for web in views {
                let js = """
                    (() => {
                      const content = document.querySelector('#content');
                      if (!content) return ['', '', '0'];
                      if (window.fixtureReveals === undefined) {
                        window.fixtureReveals = 0;
                        new MutationObserver(changes => {
                          if (changes.some(c => c.target.classList.contains('an-flash'))) window.fixtureReveals++;
                        }).observe(content, {subtree:true, attributes:true, attributeFilter:['class']});
                      }
                      return [content.innerText.trim(), String(getSelection()), String(window.fixtureReveals)];
                    })()
                    """
                if let row = try? await web.evaluateJavaScript(js) as? [String] {
                    bodies[row[0]] = [String(describing: ObjectIdentifier(web)), row[1], row[2]]
                }
            }
            result["bodies"] = bodies
        default: preconditionFailure("Unknown session-page fixture command")
        }
        let data = try! JSONSerialization.data(withJSONObject: result, options: [.sortedKeys])
        try! data.write(to: dir.appendingPathComponent(parts[0]), options: .atomic)
    }
}
#endif
