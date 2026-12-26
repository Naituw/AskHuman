import XCTest
import AHProtocol
@testable import AHCore
@testable import AHMock

@MainActor
final class NotePageSendTests: XCTestCase {
    private var store: AppStore!
    private var backend: MockBackend!

    private func note(_ number: Int, mode: NoteReplyMode = .interject) -> InboxItem {
        var item = groupNote(String(number), at: Int64(number), macId: MockData.homeMacId)
        item.view?.ask?.replyMode = mode.rawValue
        return item
    }

    private func open(_ notes: [InboxItem]) async {
        backend = MockBackend(scenario: .noteInterject, latency: 0)
        await backend.holdNoteAcknowledgements()
        store = AppStore(backend: backend, drafts: MemoryDraftStore(), defaults: UserDefaults(suiteName: UUID().uuidString)!)
        store.advanceTiming.hold = .seconds(60)
        await store.start()
        await backend.replaceInboxForTest(Array(notes.reversed()))
        await eventually { self.store.state.inbox == Array(notes.reversed()) }
        store.openFromList(notes[0].id)
    }

    private func sendPage(consent: Bool = false) -> Task<NotePageSendResult, Never> {
        let batch = store.captureRequestPage(store.noteVisit!)
        return Task { await store.sendPage(batch, wakeConsented: consent) }
    }

    private func assertResult(
        _ task: Task<NotePageSendResult, Never>, _ expected: NotePageSendResult,
        file: StaticString = #filePath, line: UInt = #line
    ) async {
        let completed = expectation(description: "batch resolves with \(expected)")
        Task {
            let result = await task.value
            XCTAssertEqual(result, expected, file: file, line: line)
            completed.fulfill()
        }
        await fulfillment(of: [completed], timeout: 3)
    }

    private func waitForSending(_ item: InboxItem) async {
        await eventually("waiting for submission of " + item.id) {
            if case .sending = self.store.item(id: item.id)?.state { return true }
            return false
        }
    }

    private func accept(_ item: InboxItem) async {
        await backend.simulateFinished(requestId: item.requestId, outcome: .answered)
    }

    private func assertSubmissions(_ ids: [String], file: StaticString = #filePath, line: UInt = #line) async {
        let actual = await backend.submissions.map(\.requestId)
        XCTAssertEqual(actual, ids, file: file, line: line)
    }

    func testClearingTheOpenSlotRemovesItsReplyFilesAndKeepsItsAnnotations() async throws {
        let a = note(1), b = note(2)
        await open([a, b])
        store.openNoteSlot(a.id)
        XCTAssertEqual(store.noteVisit?.expandedID, a.id)
        let form = try XCTUnwrap(store.composer(for: a))
        form.setText("Clear this", question: 0)
        let attachment = try form.addAttachment(name: "log.txt", mime: "text/plain", data: Data([1]), isImage: false, question: 0)
        let file = form.url(of: attachment)
        let annotation = try XCTUnwrap(form.addAnnotation(start: 0, end: 1, quote: "M", note: "Keep this"))
        store.clearNoteReply(a)
        XCTAssertTrue(form.answers[0].isEmpty)
        XCTAssertFalse(FileManager.default.fileExists(atPath: file.path))
        XCTAssertEqual(form.annotations, [annotation])
        XCTAssertEqual(store.notePagePlan.annotationCount, 1)
        XCTAssertEqual(store.notePagePlan.action, .interject)
        store.collapseNoteSlot()
        XCTAssertNil(store.noteVisit?.expandedID)
        store.inboxPath = []
        let saved = try XCTUnwrap(store.drafts.draft(key: a.id))
        XCTAssertTrue(saved.answers[0].isEmpty)
        XCTAssertEqual(saved.annotations, [annotation])
    }

    func testBatchWaitsForEachMemberAndOnlyTheLastAcceptanceAdvancesThePage() async throws {
        let a = note(1), b = note(2), c = note(3)
        await open([a, b, c])
        let form = try XCTUnwrap(store.composer(for: b))
        form.setText("One reply", question: 0)
        let send = sendPage()
        await waitForSending(a)
        XCTAssertTrue(store.notePageBusy)
        await assertSubmissions(["1"])
        await assertResult(sendPage(), .paused)
        await accept(a)

        await waitForSending(b)
        await assertSubmissions(["1", "2"])
        XCTAssertEqual(store.noteVisit?.members.map(\.id), [b.id, c.id])
        XCTAssertEqual(store.noteVisit?.id, a.id)
        XCTAssertEqual(store.sentTick, 1)
        XCTAssertTrue(store.finished.isEmpty)
        XCTAssertFalse(store.monitorsEndedNotice(a.id))
        XCTAssertNil(store.receipt)
        XCTAssertEqual(store.inboxPath, [a.id])
        await accept(b)

        await waitForSending(c)
        XCTAssertEqual(store.sentTick, 2)
        XCTAssertTrue(store.finished.isEmpty)
        XCTAssertNil(store.receipt)
        let submissions = await backend.submissions
        XCTAssertEqual(submissions.map(\.requestId), ["1", "2", "3"])
        XCTAssertEqual(submissions.map(\.answers), [
            [AnswerItem(q: 0, sel: [0])], [AnswerItem(q: 0, text: "One reply")], [AnswerItem(q: 0, sel: [0])]
        ])
        await accept(c)
        await assertResult(send, .finished)
        XCTAssertFalse(store.notePageBusy)
        XCTAssertEqual(store.sentTick, 3)
        XCTAssertEqual(store.receipt?.from, a.id)
        XCTAssertEqual(Set(store.finished.keys), [a.id])
        XCTAssertNil(store.endedNotice(for: a.id))
    }

    func testLastExternalFinishKeepsItsComposerAndEndsTheOpenersPage() async throws {
        let a = note(1), b = note(2)
        await open([a, b])
        let form = try XCTUnwrap(store.composer(for: b))
        form.setText("Keep visible", question: 0)
        await backend.simulateFinishedElsewhere(requestId: a.requestId)
        await eventually { self.store.noteVisit?.terminalIDs.contains(a.id) == true }
        XCTAssertTrue(store.finished.isEmpty)
        await backend.simulateFinishedElsewhere(requestId: b.requestId, by: "Mac")
        await eventually { self.store.state.inbox.isEmpty && self.store.endedNotice(for: a.id)?.by == "Mac" }
        XCTAssertEqual(Set(store.finished.keys), [a.id])
        XCTAssertEqual(store.sentTick, 0)
        XCTAssertNil(store.receipt)
        XCTAssertTrue(store.monitorsEndedNotice(a.id))
        XCTAssertEqual(store.noteVisit?.lastReadable.id, b.id)
        XCTAssertTrue(store.composer(for: b) === form)
        XCTAssertEqual(form.answers[0].text, "Keep visible")
        store.inboxPath = []
        XCTAssertFalse(store.hasDraft(for: b))
    }

    func testFailureKeepsTheFailedDraftAndPendingSuffixForASecondSend() async throws {
        let a = note(1), b = note(2), c = note(3)
        await open([a, b, c])
        let form = try XCTUnwrap(store.composer(for: b))
        form.setText("Keep my reply", question: 0)
        let first = sendPage()
        await waitForSending(a)
        await backend.setFailNextSubmission(true)
        await accept(a)
        await assertResult(first, .stopped(id: b.id, reason: "timeout"))
        await assertSubmissions(["1", "2"])
        await eventually {
            if case .failed(_, "timeout") = self.store.item(id: b.id)?.state { return true }
            return false
        }
        XCTAssertEqual(store.item(id: c.id)?.state, .pending)
        XCTAssertEqual(form.answers[0].text, "Keep my reply")
        XCTAssertFalse(store.notePageBusy)
        XCTAssertNil(store.receipt)
        let retry = sendPage()
        await waitForSending(b)
        await accept(b)
        await waitForSending(c)
        await accept(c)
        await assertResult(retry, .finished)
        await assertSubmissions(["1", "2", "2", "3"])
    }

    func testWakeConsentPrecedesEvenAnEmptyEarlierCardAndOnlyWakesTheReply() async throws {
        let a = note(1), b = note(2, mode: .wake)
        await open([a, b])
        try XCTUnwrap(store.composer(for: b)).setText("Wake up", question: 0)
        await assertResult(sendPage(), .needsWake)
        await assertSubmissions([])
        let confirmed = sendPage(consent: true)
        await waitForSending(a)
        await accept(a)
        await waitForSending(b)
        let submissions = await backend.submissions
        XCTAssertEqual(submissions.map(\.wake), [false, true])
        await accept(b)
        await assertResult(confirmed, .finished)
    }

    func testNeedsWakeFromTheMacStopsUntilTheNextConsentedSend() async throws {
        let a = note(1), b = note(2), c = note(3)
        await open([a, b, c])
        try XCTUnwrap(store.composer(for: b)).setText("Wake if needed", question: 0)
        await backend.failSubmission(id: b.id, reason: "needsWake")
        let first = sendPage()
        await waitForSending(a)
        await accept(a)
        await assertResult(first, .needsWake)
        await assertSubmissions(["1", "2"])
        await eventually { self.store.item(id: b.id)?.noteReplyRejection == .needsWake }
        XCTAssertEqual(store.item(id: c.id)?.state, .pending)
        let confirmed = sendPage(consent: true)
        await waitForSending(b)
        await accept(b)
        await waitForSending(c)
        await accept(c)
        await assertResult(confirmed, .finished)
        let submissions = await backend.submissions
        XCTAssertEqual(submissions.map(\.requestId), ["1", "2", "2", "3"])
        XCTAssertEqual(submissions.map(\.wake), [false, false, true, false])
    }

    func testBackgroundingPausesTheSuffixEvenIfTheAppReturnsBeforeTheAck() async {
        let a = note(1), b = note(2)
        await open([a, b])
        let first = sendPage()
        await waitForSending(a)
        await store.setForeground(false)
        await eventually { !self.store.state.foreground }
        await store.setForeground(true)
        await eventually { self.store.state.foreground }
        await accept(a)
        await assertResult(first, .paused)
        await assertSubmissions(["1"])
        XCTAssertEqual(store.item(id: b.id)?.state, .pending)
        let resume = sendPage()
        await waitForSending(b)
        await accept(b)
        await assertResult(resume, .finished)
        await assertSubmissions(["1", "2"])
    }

    func testBatchSkipsExternalFinishesAndKeepsItsMembershipAfterPopAndArrival() async {
        let a = note(1), b = note(2), c = note(3), arrival = note(4)
        await open([a, b, c])
        let first = sendPage()
        await waitForSending(a)
        await backend.replaceInboxForTest([arrival] + store.state.inbox)
        await eventually { self.store.noteVisit?.newest?.id == arrival.id }
        await backend.simulateFinishedElsewhere(requestId: b.requestId)
        await eventually { self.store.item(id: b.id) == nil }
        store.inboxPath = []
        first.cancel() // The caller left. The store still owns the batch.
        await backend.simulateFinishedElsewhere(requestId: a.requestId)
        await waitForSending(c)
        await accept(c)
        await assertResult(first, .finished)
        await assertSubmissions(["1", "3"])
        XCTAssertEqual(store.item(id: arrival.id)?.state, .pending)
        XCTAssertNil(store.receipt)

        let batch = RequestPageBatch(visitID: nil, epoch: store.requestNavigationEpoch, noteIDs: [arrival.id],
                                     questionID: nil, intent: .answer)
        let rowSend = Task { await store.sendPage(batch) }
        await waitForSending(arrival)
        await accept(arrival)
        await assertResult(rowSend, .finished)
        await assertSubmissions(["1", "3", "4"])
        XCTAssertNil(store.receipt)
    }

    func testArrowsUseOnePositionForTheVisitAfterItsOpenerLeaves() async {
        let first = note(1), second = note(2), third = note(3)
        var other = note(4)
        other.view?.ask?.isNote = false
        other.view?.agentKey = "codex:other-session"
        await open([first, second, other])
        func destinations() -> [String] {
            [-1, 1].compactMap { store.adjacentRequest(to: first.id, direction: $0) }
        }
        XCTAssertEqual(destinations(), [other.id])
        await backend.replaceInboxForTest([third] + store.state.inbox)
        await eventually { self.store.noteVisit?.members.count == 3 }
        await backend.simulateFinishedElsewhere(requestId: first.requestId)
        await eventually { self.store.noteVisit?.terminalIDs.contains(first.id) == true }
        XCTAssertEqual(destinations(), [other.id])
    }

    func testReceiveAllRechecksDraftsPreparationUploadStateFailuresAndMembership() async throws {
        let a = note(1), b = note(2)
        await open([a, b])
        store.inboxPath = []
        func row() throws -> RequestPageRow {
            try XCTUnwrap(store.requestPages(store.state.inbox).rowByMemberID[a.id])
        }
        let shown = try row()
        XCTAssertTrue(store.canReceiveAll(shown))
        let form = try XCTUnwrap(store.composer(for: b))
        let preparation = UUID()
        form.setAttachmentPreparation(preparation, active: true)
        XCTAssertFalse(store.canReceiveAll(shown))
        form.setAttachmentPreparation(preparation, active: false)
        form.uploadProgress = 0.4
        XCTAssertFalse(store.canReceiveAll(shown))
        form.uploadProgress = nil
        form.setText("Keep this", question: 0)
        XCTAssertFalse(store.canReceiveAll(try row()))
        await assertResult(Task { await store.receiveAll(shown) }, .paused)
        form.clearReply()

        var updated = b
        for state: RequestState in [.failed(clientMsgId: "id", reason: "timeout"), .sending(clientMsgId: "id", since: Date())] {
            updated.state = state
            await backend.replaceInboxForTest([a, updated])
            await eventually { self.store.item(id: b.id)?.state == state }
            XCTAssertFalse(store.canReceiveAll(try row()))
            await assertResult(Task { await store.receiveAll(shown) }, .paused)
        }
        await backend.replaceInboxForTest([a, b, note(3)])
        await eventually { self.store.pendingCount == 3 }
        await assertResult(Task { await store.receiveAll(shown) }, .paused)
        await backend.setLink(.macOffline, for: a.macId)
        await eventually { self.store.state.requestConnection(macId: a.macId) == .macOffline }
        XCTAssertFalse(store.canReceiveAll(try row()))
        await assertSubmissions([])
    }

    func testReceiveAllDoesNotSendAReplyWrittenWhileAnEarlierAcknowledgementIsPending() async throws {
        let a = note(1), b = note(2)
        await open([a, b])
        store.inboxPath = []
        let row = try XCTUnwrap(store.requestPages(store.state.inbox).rows.first)
        let send = Task { await store.receiveAll(row) }
        await waitForSending(a)
        store.openFromList(b.id)
        let form = try XCTUnwrap(store.composer(for: b))
        form.setText("Just started writing", question: 0)
        await accept(a)
        await assertResult(send, .paused)
        await assertSubmissions([a.requestId])
        XCTAssertEqual(form.answers[0].text, "Just started writing")
        XCTAssertEqual(store.item(id: b.id)?.state, .pending)
    }

    func testOfflineAtSubmitStopsAtThatMemberWithoutConsumingItsDraft() async throws {
        let a = note(1), b = note(2), c = note(3)
        await open([a, b, c])
        let form = try XCTUnwrap(store.composer(for: b))
        form.setText("Still pending", question: 0)
        store.describeError = { _ in "Localized connection error" }
        let first = sendPage()
        await waitForSending(a)
        await backend.setUnreachable([b.macId])
        await accept(a)
        await assertResult(first, .stopped(id: b.id, reason: BackendError.macOffline.localizedDescription))
        await assertSubmissions(["1"])
        XCTAssertEqual(store.item(id: b.id)?.state, .pending)
        XCTAssertEqual(store.item(id: c.id)?.state, .pending)
        XCTAssertEqual(form.answers[0].text, "Still pending")
        XCTAssertEqual(store.requestErrors[a.id], "Localized connection error")
        XCTAssertNil(store.requestErrors[b.id])
    }

    func testBatchErrorWithoutAnOpenPageShowsTheLocalizedBanner() async {
        let item = note(1)
        await open([item])
        store.inboxPath = []
        store.describeError = { _ in "Localized connection error" }
        await backend.setUnreachable([item.macId])
        let batch = RequestPageBatch(visitID: nil, epoch: store.requestNavigationEpoch, noteIDs: [item.id],
                                     questionID: nil, intent: .answer)
        let result = await store.sendPage(batch)
        XCTAssertEqual(result, .stopped(id: item.id, reason: BackendError.macOffline.localizedDescription))
        XCTAssertEqual(store.banner?.subtitle, "Localized connection error")
    }

    func testModeTurningOffBeforeTheNextStepKeepsTheReplyOnItsCard() async throws {
        let a = note(1), b = note(2), c = note(3)
        await open([a, b, c])
        let form = try XCTUnwrap(store.composer(for: b))
        form.setText("Do not acknowledge this as empty", question: 0)
        let send = sendPage()
        await waitForSending(a)
        let updated = store.state.inbox.map { $0.id == b.id ? note(2, mode: .off) : $0 }
        await backend.replaceInboxForTest(updated)
        await eventually { self.store.item(id: b.id)?.view?.ask?.noteReplyMode == .off }
        await accept(a)
        await assertResult(send, .stopped(id: b.id, reason: "unavailable"))
        await assertSubmissions(["1"])
        XCTAssertEqual(form.answers[0].text, "Do not acknowledge this as empty")
        XCTAssertEqual(store.noteVisit?.members.map(\.id), [b.id, c.id])
    }

    func testUnpairingWhileWaitingForAnAckReleasesTheBatch() async {
        let a = note(1), b = note(2)
        await open([a, b])
        let send = sendPage()
        await waitForSending(a)
        await backend.unpair(macId: a.macId)
        await assertResult(send, .stopped(id: a.id, reason: BackendError.unknownMac.localizedDescription))
        XCTAssertFalse(store.notePageBusy)
        await assertSubmissions(["1"])
    }
}

extension MockBackend {
    func holdNoteAcknowledgements() { holdsSubmissionAcknowledgements = true }
}

@MainActor
final class NoteReceiptTests: RequestPageTestCase {
    private func openWithNext(_ items: [InboxItem], hold: Bool = false) async {
        let next = pageQuestion("next", at: 20, macId: mac, agentKey: "codex:other")
        await open(items + [next], hold: hold)
        store.advanceTiming = AdvanceTiming(hold: .zero, settle: .seconds(60), note: .seconds(60))
    }

    private func assertReceipt(_ receivedOnly: Bool, file: StaticString = #filePath, line: UInt = #line) async {
        await eventually("answered receipt", file: file, line: line) { self.store.receipt != nil }
        XCTAssertEqual(store.receipt?.outcome, .answered, file: file, line: line)
        XCTAssertEqual(store.receipt?.receivedOnly, receivedOnly, file: file, line: line)
    }

    private func assertReceiptAndPill(_ receivedOnly: Bool, file: StaticString = #filePath, line: UInt = #line) async {
        await assertReceipt(receivedOnly, file: file, line: line)
        await eventually("advanced to next request", file: file, line: line) { self.store.sentNote != nil }
        XCTAssertEqual(store.sentNote?.receivedOnly, receivedOnly, file: file, line: line)
    }

    func testSingleReceivedReceiptAndPill() async throws {
        let a = note(1)
        await openWithNext([a])
        try await store.send(form(a), item: a, noteAction: .received)
        await assertReceiptAndPill(true)
    }

    func testSingleInterjectReceiptAndPill() async throws {
        let a = note(1)
        await openWithNext([a])
        form(a).setText("One reply", question: 0)
        try await store.send(form(a), item: a, noteAction: .interject)
        await assertReceiptAndPill(false)
    }

    func testSingleWakeReceipt() async throws {
        var a = note(1)
        a.view?.ask?.replyMode = NoteReplyMode.wake.rawValue
        await open([a], hold: false)
        form(a).setText("Wake up", question: 0)
        try await store.send(form(a), item: a, noteAction: .wake)
        await assertReceipt(false)
    }

    func testAllReceivedReceiptAndPill() async {
        await openWithNext([note(1), note(2)])
        await check(send(), .finished)
        await assertReceiptAndPill(true)
    }

    func testFirstReplyThenReceivedReceiptAndPill() async {
        let a = note(1)
        await openWithNext([a, note(2)])
        form(a).setText("First reply", question: 0)
        await check(send(), .finished)
        await assertReceiptAndPill(false)
    }

    func testReplyLostElsewhereBeforeReceivedFinalCardShowsReceivedReceipt() async {
        let a = note(1), b = note(2)
        await openWithNext([a, b], hold: true)
        form(a).setText("Lost reply", question: 0)
        let batch = send()
        await sending(a)
        await backend.simulateFinishedElsewhere(requestId: a.requestId)
        await sending(b)
        await accepted(b)
        await check(batch, .finished)
        await assertReceiptAndPill(true)
    }

    func testMiddleReplyThenReceivedReceipt() async {
        let b = note(2)
        await open([note(1), b, note(3)], hold: false)
        form(b).setText("Middle reply", question: 0)
        await check(send(), .finished)
        await assertReceipt(false)
    }

    func testIndividuallyReceivedNotesReceipt() async throws {
        let a = note(1), b = note(2)
        await open([a, b], hold: false)
        try await store.send(form(a), item: a, noteAction: .received)
        await eventually { self.store.noteVisit?.terminalIDs.contains(a.id) == true }
        XCTAssertNil(store.receipt)
        try await store.send(form(b), item: b, noteAction: .received)
        await assertReceipt(true)
    }

    func testAllReceivedAfterClearingFailedReply() async {
        let a = note(1)
        await open([a, note(2)], hold: false)
        form(a).setText("Unsent reply", question: 0)
        await backend.setFailNextSubmission(true)
        await check(send(), .stopped(id: a.id, reason: "timeout"))
        store.clearNoteReply(a)
        await check(send(), .finished)
        await assertReceipt(true)
    }

    func testMixedPageReceiptAndPill() async {
        let q = questionCard()
        await openWithNext([note(1), q])
        form(q).setText("Answer", question: 0)
        await check(send(), .finished)
        await assertSent(["n1", "q"])
        await assertReceiptAndPill(false)
    }

    func testRetriedReceivedReceipt() async throws {
        let a = note(1)
        await open([a], hold: false)
        await backend.setFailNextSubmission(true)
        try await store.send(form(a), item: a, noteAction: .received)
        await eventually {
            if case .failed(_, "timeout") = self.store.item(id: a.id)?.state { return true }
            return false
        }
        try await store.retry(XCTUnwrap(store.item(id: a.id)))
        await assertReceipt(true)
    }

    func testRestoredInFlightReceivedReceipt() async {
        var a = note(1)
        a.state = .sending(clientMsgId: "restored", since: Date())
        a.submissionAction = "send"
        await open([a])
        _ = await backend.finishEvent(a, .answered, receivedOnly: true)
        await assertReceipt(true)
    }

    func testReceiveAllOnOpenPageReceipt() async throws {
        await open([note(1), note(2)], hold: false)
        let row = try XCTUnwrap(store.requestPages(store.state.inbox).rows.first)
        await check(Task { await store.receiveAll(row) }, .finished)
        await assertReceipt(true)
    }
}
