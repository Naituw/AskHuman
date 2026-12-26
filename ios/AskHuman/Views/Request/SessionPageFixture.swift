#if DEBUG
import UIKit
import WebKit
import AHMock
import AHStore
import AHCore

/// Mock events and observations travel out of band so that a test never has to dismiss a keyboard, menu or sheet.
@MainActor
final class SessionPageFixture {
    private let store: AppStore
    private let backend: MockBackend
    private let scenario: MockBackend.Scenario
    private let dir: URL
    private let composition = ArrivalCompositionProbe()
    private var upload: CheckedContinuation<Void, Never>?
    private weak var originalAdd: InlineTextView?
    private var armed = false
    private weak var sampledScroll: UIScrollView?
    private var heldBodyPrefix: String?
    private var releaseHeight: (() -> Void)?
    private var probes: [String: CommitProbe] = [:]

    static func start(store: AppStore, backend: MockBackend, scenario: MockBackend.Scenario, drafts: DraftStore) -> SessionPageFixture? {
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

    private func waitForUploadRelease() async {
        await withCheckedContinuation { upload = $0 }
    }

    private func runCommand() async {
        let command = try! String(contentsOf: dir.appendingPathComponent("command"), encoding: .utf8)
        let parts = command.components(separatedBy: "|")
        var result: [String: Any] = [:]
        switch parts[1] {
        case "project": await backend.prepareSessionProject()
        case "projectQ": await backend.admitProjectQuestion(parts[2], holdList: parts.last == "hold")
        case "splitProject": await backend.admitSplitProjectQuestions()
        case "listReady": await backend.releaseProjectList()
        case "route": await backend.setSessionNoteRoute(parts[2])
        case "link": await backend.setLink(parts[2] == "on" ? .online : .macOffline, for: MockData.homeMacId)
        case "ackBatch":
            await backend.simulateBatchAcknowledgement(containing: parts[2])
        case "ack":
            if let envelope = await backend.submissions.last(where: { $0.requestId == parts[2] }) {
                await backend.simulateFinished(requestId: parts[2], outcome: envelope.action == "cancel" ? .cancelled : .answered)
            } else {
                await backend.simulateBatchAcknowledgement(containing: parts[2])
            }
        case "refuse": await backend.failSubmission(id: CachedRequest.key(MockData.homeMacId, parts[2]), reason: parts[3])
        case "draft":
            let item = store.state.inbox.first { $0.requestId == parts[2] }!
            store.composer(for: item)!.setText(parts[4], question: Int(parts[3])!)
        case "upload":
            let item = store.state.inbox.first { $0.requestId == parts[2] }!
            _ = try! store.composer(for: item)!.addAttachment(name: "note.txt", mime: "text/plain", data: Data([1]), isImage: false, question: 0)
            await backend.holdSessionUpload { await self.waitForUploadRelease() }
        case "releaseUpload":
            upload!.resume()
            upload = nil
            await backend.holdSessionUpload(nil)
        case "writer":
            let visit = store.noteVisit!
            let writer = store.projectPicker(for: visit.id)
            result["questionSite"] = visit.question.flatMap { store.todoPicker(for: $0)?.isVisible } == true
            result["visible"] = visit.question.flatMap { store.todoPicker(for: $0)?.isVisible }
            result["writeable"] = writer?.canWrite
            result["draft"] = writer?.addText
            let frozen = store.captureRequestPage(visit, intent: .cancel)
            result["addCount"] = store.discardSummary(for: frozen).counts[.addTodoDraft] ?? 0
        case "trace":
            let submissions = await backend.submissions
            result["batches"] = await backend.noteAckBatches.map(\.requestIds)
            result["ids"] = submissions.map(\.requestId)
            result["actions"] = submissions.map(\.action)
            result["ready"] = store.state.requestConnection(macId: MockData.homeMacId) == .ready
            result["texts"] = submissions.map { $0.answers.map { $0.text ?? "" } }
            result["choices"] = submissions.map { $0.answers.map(\.sel) }
            result["wake"] = submissions.map(\.wake)
            result["retries"] = await backend.sessionRetries
            result["busy"] = store.notePageBusy
            result["uploadHeld"] = upload != nil
            result["tick"] = store.sentTick
            result["receipt"] = store.receipt?.from
            result["outcome"] = store.receipt?.outcome.rawValue
            result["messages"] = Dictionary(uniqueKeysWithValues: store.state.inbox.compactMap { item -> (String, String)? in
                switch item.state {
                case .failed(let id, _), .sending(let id, _): return (item.requestId, id)
                default: return nil
                }
            })
        case "cancelDetails":
            let visit = store.noteVisit!, q = visit.question!
            let form = store.composer(for: q)!, reply = store.composer(for: visit.notes.last!)!
            form.toggle(question: 0, option: 0)
            form.setText("Question draft", question: 0)
            form.setTodoIds(["review-todo"])
            form.directive = .init(kind: .away, note: "After the review")
            _ = try! form.addAttachment(name: "log.txt", mime: "text/plain", data: Data([1]), isImage: false, question: 0)
            _ = try! reply.addAttachment(name: "image.png", mime: "image/png", data: Data([1]), isImage: true, question: 0)
            _ = reply.addAnnotation(start: 0, end: 4, quote: "Will", note: "Saved note annotation")
            store.todoPicker(for: q)!.addText = "Review the log"
            for item in visit.members { store.composer(for: item)!.flush() }
        case "cancelDrafts":
            let visit = store.noteVisit!
            result["projectDrafts"] = store.projectDrafts(for: visit).map { [$0.owner, $0.picker.addText] }
            for item in visit.members {
                let form = store.composer(for: item)!
                var draft: [String: Any] = ["texts": form.answers.map(\.text), "choices": form.answers.map(\.selected),
                                            "annotations": form.annotations.map(\.note), "todos": form.todoIds,
                                            "attachments": form.answers.flatMap(\.attachments).map(\.name)]
                draft["savedAt"] = store.drafts.draft(key: item.id)?.updatedAt.timeIntervalSince1970
                draft["directive"] = form.directive.map { [$0.kind.rawValue, $0.note] }
                result[item.requestId] = draft
            }
        case "armAdd":
            let view = ArrivalLayout.descendants(of: window).compactMap { $0 as? InlineTextView }.first {
                $0.accessibilityIdentifier == "todo-add-field" && $0.isFirstResponder
            }!
            precondition(originalAdd == nil)
            originalAdd = view
            result["mark"] = composition.arm(in: window, identifier: "todo-add-field", selection: NSRange(location: 1, length: 3))
        case "measureAdd":
            let fields = ArrivalLayout.descendants(of: window).compactMap { $0 as? InlineTextView }.filter {
                $0.accessibilityIdentifier == "todo-add-field"
            }
            result["count"] = fields.count
            result["writes"] = await backend.todoOps.filter { $0.op == "add" }.compactMap(\.text)
            let root = window.rootViewController!.view!
            let keyboard = root.convert(root.keyboardLayoutGuide.layoutFrame, to: window)
            result["keyboardTop"] = keyboard.minY
            var anchor: UIView = fields.first ?? ArrivalLayout.descendants(of: window).compactMap { $0 as? RequestReadingAnchorView }.first { $0.name == "request-top" }!
            while !(anchor is UIScrollView) || anchor is UITextView { anchor = anchor.superview! }
            let scroll = anchor as! UIScrollView
            result["offset"] = scroll.contentOffset.y
            result["visibleBottom"] = scroll.convert(scroll.bounds.inset(by: scroll.adjustedContentInset), to: window).maxY
            if let field = fields.first {
                let frame = field.convert(field.bounds, to: window)
                result["field"] = [frame.minX, frame.minY, frame.width, frame.height]
                result["identity"] = String(describing: ObjectIdentifier(field))
                result["original"] = originalAdd === field
                result["first"] = field.isFirstResponder
                result["mark"] = composition.sample
                result["text"] = field.text
                if let selected = field.selectedTextRange {
                    let caret = field.convert(field.caretRect(for: selected.end), to: window)
                    result["caretTop"] = caret.minY
                    result["caretBottom"] = caret.maxY
                    result["selection"] = [field.offset(from: field.beginningOfDocument, to: selected.start),
                                           field.offset(from: field.beginningOfDocument, to: selected.end)]
                }
            }
        case "passage": await backend.admitPassageQuestion()
        case "heldNote":
            heldBodyPrefix = "Held passage " + parts[2]
            await backend.admitHeldPassageNote(Int(parts[2])!)
        case "cursors":
            result["values"] = await backend.sessionHistoryCalls.map { $0.beforeId ?? "-" }
        case "pageScroll":
            let top = ArrivalLayout.descendants(of: window).compactMap { $0 as? RequestReadingAnchorView }.first { $0.name == "request-top" }
            var parent = top?.superview
            while let current = parent, !(current is UIScrollView) { parent = current.superview }
            if let scroll = parent as? UIScrollView {
                if parts.last == "remember" { sampledScroll = scroll }
                result["original"] = sampledScroll === scroll
                result["top"] = scroll.contentOffset.y + scroll.adjustedContentInset.top
            }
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
        case "board": await backend.prepareRequestBoard()
        case "boundary": await backend.setSessionBoundary(summaryOnly: parts[2] == "summary", legacy: parts[2] == "legacy")
        case "boundaryNote": await backend.admitBoundaryNote(Int(parts[2])!, legacy: parts.last == "legacy")
        case "rows":
            let rows = store.requestPages(store.state.inbox).rows
            result["members"] = Dictionary(uniqueKeysWithValues: rows.map { ($0.anchor.requestId, $0.members.map(\.requestId)) })
            result["unread"] = store.state.inbox.filter(\.unread).map(\.requestId)
        case "secondQuestion": await backend.admitSecondSessionQuestion()
        case "notification": store.openNotification(macId: MockData.homeMacId, rid: parts[2], kind: "ask")
        case "neighbors":
            let visit = store.noteVisit!
            result["visit"] = visit.id
            result["members"] = visit.members.map(\.requestId)
            result["left"] = store.adjacentRequest(to: visit.id, direction: -1)
            result["right"] = store.adjacentRequest(to: visit.id, direction: 1)
        case "question": await backend.admitSessionQuestion(withPlainBodies: scenario == .sessionPageWebLimit)
        case "note": await backend.admitSessionNote(Int(parts[2])!)
        case "finish": await backend.simulateFinishedElsewhere(requestId: parts[2])
        case "replyInput":
            let editor = ArrivalLayout.descendants(of: window).compactMap { $0 as? InlineTextView }.first(where: \.isFirstResponder)
            result["text"] = editor?.text
            result["hasAccessory"] = editor.map { $0.inputAccessoryView != nil }
        case "arm":
            if !armed, store.noteVisit!.members.map(\.requestId).joined(separator: ",") == parts[2] {
                armed = true
                result["mark"] = composition.arm(in: window, identifier: "answer-text-0", selection: NSRange(location: 1, length: 3))
            }
        case "probe":
            // `probe|start|<request>[|<marker>]` follows a card until `probe|stop|<request>` returns where each commit put it.
            if parts[2] == "start" {
                let id = CachedRequest.key(MockData.homeMacId, parts[3])
                let marker = ArrivalLayout.descendants(of: window).compactMap { $0 as? RequestReadingAnchorView }.first {
                    $0.anchor.owner == id && (parts.count < 5 || $0.name == parts[4])
                }!
                probes[parts[3]] = CommitProbe(marker: marker, window: window)
            } else {
                result["tops"] = probes.removeValue(forKey: parts[3])!.stop()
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

/// Where one card stands on screen after each Core Animation commit, so a test can see every frame that was put up.
@MainActor
private final class CommitProbe {
    private var observer: CFRunLoopObserver?
    private var tops: [CGFloat] = []

    init(marker: RequestReadingAnchorView, window: UIWindow) {
        // Order after the commit observer, which runs at 2,000,000.
        let observer = CFRunLoopObserverCreateWithHandler(nil, CFRunLoopActivity.beforeWaiting.rawValue, true, 2_001_000) { [weak self, weak marker, weak window] _, _ in
            MainActor.assumeIsolated {
                guard let self, let marker, let window, marker.window != nil else { return }
                let shown = marker.layer.presentation() ?? marker.layer
                self.tops.append(shown.convert(shown.bounds, to: window.layer).minY)
            }
        }
        CFRunLoopAddObserver(CFRunLoopGetMain(), observer, .commonModes)
        self.observer = observer
    }

    func stop() -> [CGFloat] {
        CFRunLoopRemoveObserver(CFRunLoopGetMain(), observer, .commonModes)
        return tops
    }
}
#endif
