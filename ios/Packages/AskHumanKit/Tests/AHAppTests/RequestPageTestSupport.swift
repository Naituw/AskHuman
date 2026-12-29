import XCTest
import AHProtocol
import AHStore
@testable import AHCore
@testable import AHMock

@MainActor
class RequestPageTestCase: XCTestCase {
    var store: AppStore!
    var backend: MockBackend!
    let mac = MockData.homeMacId

    func note(_ n: Int) -> InboxItem {
        var item = groupNote("n\(n)", at: Int64(n), macId: mac)
        item.view?.ask?.replyMode = NoteReplyMode.interject.rawValue
        return item
    }

    func open(_ items: [InboxItem], hold: Bool = true) async {
        backend = MockBackend(scenario: .notesPage, latency: 0)
        if hold { await backend.holdNoteAcknowledgements() }
        await backend.setPageCapabilities()
        await backend.replaceInboxForTest(items)
        store = AppStore(backend: backend, drafts: MemoryDraftStore(), defaults: UserDefaults(suiteName: UUID().uuidString)!)
        store.advanceTiming.hold = .seconds(60)
        await store.start()
        await eventually { self.store.state.inbox == items }
        store.openFromList(items[0].id)
    }

    func questionCard(_ questions: [QuestionView] = [question("Question", "A", "B")],
                      strict: Bool = false, queue: Bool = false) -> InboxItem {
        var q = pageQuestion("q", at: 10, macId: mac)
        var ask = ask(questions, selectOnly: strict)
        if !strict && !queue { ask.quickReplies = ["Proceed", "Next"] }
        ask.annotatable = true
        ask.whatsNext = queue
        q.view!.ask = ask
        return q
    }

    func form(_ item: InboxItem) -> AnswerComposer { store.composer(for: item)! }
    func capture(_ intent: RequestPageIntent = .answer) -> RequestPageBatch {
        store.captureRequestPage(store.noteVisit!, intent: intent)
    }

    func send(_ intent: RequestPageIntent = .answer) -> Task<NotePageSendResult, Never> {
        let batch = capture(intent)
        return Task { await store.sendPage(batch) }
    }

    func holdUploads() async -> AsyncStream<Void>.Continuation {
        let (release, gate) = AsyncStream<Void>.makeStream()
        await backend.holdPageUpload { for await _ in release {} }
        return gate
    }

    func check(_ task: Task<NotePageSendResult, Never>, _ expected: NotePageSendResult,
               file: StaticString = #filePath, line: UInt = #line) async {
        let done = expectation(description: "Batch returns \(expected)")
        Task {
            let actual = await task.value
            XCTAssertEqual(actual, expected, file: file, line: line)
            done.fulfill()
        }
        await fulfillment(of: [done], timeout: 2)
    }

    func snapshot(_ items: [InboxItem]) async {
        await backend.replaceInboxForTest(items)
        await eventually { self.store.state.inbox == items }
    }

    func sending(_ item: InboxItem, file: StaticString = #filePath, line: UInt = #line) async {
        await eventually("waiting for " + item.id, file: file, line: line) {
            if case .sending = self.store.item(id: item.id)?.state { return true }
            return false
        }
    }

    func accepted(_ item: InboxItem) async {
        await backend.simulateFinished(requestId: item.requestId, macId: item.macId, outcome: .answered)
    }

    // A full first chunk leaves the next note undispatched until its acknowledgement.
    var firstChunk: [InboxItem] { ((2 - Wire.maxNoteAckBatch)...1).map(note) }

    func acceptChunk(_ notes: [InboxItem]) async throws {
        let message = try XCTUnwrap(store.item(id: notes[0].id)?.state.submissionId)
        await backend.finishBatch(notes.map(\.id), message: message)
    }

    func assertNoteBatches(_ ids: [[String]], file: StaticString = #filePath, line: UInt = #line) async {
        let actual = await backend.noteAckBatches.map(\.requestIds)
        XCTAssertEqual(actual, ids, file: file, line: line)
    }

    func assertNothingSent(file: StaticString = #filePath, line: UInt = #line) async {
        await assertSent([], file: file, line: line)
        await assertNoteBatches([], file: file, line: line)
    }

    func assertSent(_ ids: [String], file: StaticString = #filePath, line: UInt = #line) async {
        let actual = await backend.submissions.map(\.requestId)
        XCTAssertEqual(actual, ids, file: file, line: line)
    }
}

/// Submission and cancellation scenarios start after the reader has reviewed the initial page.
@MainActor
class ReadRequestPageTestCase: RequestPageTestCase {
    override func open(_ items: [InboxItem], hold: Bool = true) async {
        await super.open(items, hold: hold)
        store.markVisitNotesSeen(store.noteVisit!.notes.map(\.id))
    }
}

extension MockBackend {
    func setPageCapabilities(supported: Bool = true) {
        state.macs[0].caps.away = supported
        state.macs[0].caps.answerTodos = supported
        state.macs[0].caps.attachmentAnnotations = supported
        state.macs[0].caps.htmlAnnotations = supported
        publish()
    }

    func finishEvent(_ item: InboxItem, _ outcome: HistoryOutcome, by: String? = nil, receivedOnly: Bool = false) -> String {
        eventOut.yield(.requestFinished(macId: item.macId, requestId: item.requestId, outcome: outcome, by: by, receivedOnly: receivedOnly))
        return eventBarrier(item.macId)
    }

    func eventBarrier(_ mac: String) -> String {
        let barrier = UUID().uuidString
        eventOut.yield(.interjectConsumed(macId: mac, agentKey: barrier))
        return AgentItem.key(mac, barrier)
    }

    func beforePageSendingSnapshot(_ observe: @escaping @Sendable (InboxItem) async -> Void) {
        beforeSendingSnapshot = observe
    }

    func holdPageUpload(_ hold: @escaping @Sendable () async -> Void) { beforeUploadReturns = hold }

    func removeWithoutPublishing(_ item: InboxItem) { state.inbox.removeAll { $0.id == item.id } }

    func pageTodo(for item: InboxItem) -> String {
        let id = TodoProjectId.of(key: item.summary.project.key)
        let task = TodoItem(id: "todo-1", text: "Review")
        todoLists[item.macId + "|" + id] = ProjectTodos(id: id, name: item.summary.project.name, pending: [task])
        return task.id
    }
}
