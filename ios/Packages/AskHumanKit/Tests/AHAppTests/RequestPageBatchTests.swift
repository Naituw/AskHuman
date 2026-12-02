import XCTest
import AHProtocol
import AHStore
@testable import AHCore
@testable import AHMock

@MainActor
final class RequestPageBatchTests: XCTestCase {
    private var store: AppStore!
    private var backend: MockBackend!
    private let mac = MockData.homeMacId

    private func note(_ n: Int) -> InboxItem {
        var item = groupNote("n\(n)", at: Int64(n), macId: mac)
        item.view?.ask?.replyMode = NoteReplyMode.interject.rawValue
        return item
    }

    private func open(_ items: [InboxItem], hold: Bool = true) async {
        backend = MockBackend(scenario: .noteGroup, latency: 0)
        if hold { await backend.holdNoteAcknowledgements() }
        await backend.setPageCapabilities()
        await backend.replaceInboxForTest(items)
        store = AppStore(backend: backend, drafts: MemoryDraftStore(), defaults: UserDefaults(suiteName: UUID().uuidString)!)
        store.mixedRequestPages = true
        store.advanceTiming.hold = .seconds(60)
        await store.start()
        await eventually { self.store.state.inbox == items }
        store.openFromList(items[0].id)
    }

    func testNoteArrivingDuringTheControlsYieldStaysUnreadByTheBatch() async {
        let a = note(1), b = note(2), arrival = note(3)
        await open([a, b], hold: false)
        let batch = store.captureRequestPage(store.noteVisit!)
        let onTap = Task { @MainActor in
            await Task.yield()
            // Deliver the arrival before the editing yield resumes into the sender.
            await backend.replaceInboxForTest([a, b, arrival])
            await eventually { self.store.noteVisit?.newest?.id == arrival.id }
            return await store.sendPage(batch)
        }
        let result = await onTap.value
        XCTAssertEqual(result, .finished)
        let sent = await backend.submissions
        XCTAssertEqual(sent.map(\.requestId), [a.requestId, b.requestId])
        XCTAssertEqual(store.noteVisit?.members.map(\.id), [arrival.id])
        XCTAssertNil(store.receipt)
    }
    private func questionCard(_ questions: [QuestionView] = [question("Question", "A", "B")],
                              strict: Bool = false, queue: Bool = false) -> InboxItem {
        var q = pageQuestion("q", at: 0, macId: mac)
        var ask = ask(questions, selectOnly: strict)
        if !strict && !queue { ask.quickReplies = ["Proceed", "Next"] }
        ask.annotatable = true
        ask.whatsNext = queue
        q.view!.ask = ask
        return q
    }

    private func form(_ item: InboxItem) -> AnswerComposer { store.composer(for: item)! }
    private func capture(_ intent: RequestPageIntent = .answer) -> RequestPageBatch {
        store.captureRequestPage(store.noteVisit!, intent: intent)
    }

    private func send(_ intent: RequestPageIntent = .answer) -> Task<NotePageSendResult, Never> {
        let batch = capture(intent)
        return Task { await store.sendPage(batch) }
    }

    private func holdUploads() async -> AsyncStream<Void>.Continuation {
        let (release, gate) = AsyncStream<Void>.makeStream()
        await backend.holdPageUpload { for await _ in release {} }
        return gate
    }

    private func check(_ task: Task<NotePageSendResult, Never>, _ expected: NotePageSendResult,
                       file: StaticString = #filePath, line: UInt = #line) async {
        let done = expectation(description: "Batch returns \(expected)")
        Task {
            let actual = await task.value
            XCTAssertEqual(actual, expected, file: file, line: line)
            done.fulfill()
        }
        await fulfillment(of: [done], timeout: 2)
    }

    private func snapshot(_ items: [InboxItem]) async {
        await backend.replaceInboxForTest(items)
        await eventually { self.store.state.inbox == items }
    }

    private func sending(_ item: InboxItem, file: StaticString = #filePath, line: UInt = #line) async {
        await eventually("waiting for " + item.id, file: file, line: line) {
            if case .sending = self.store.item(id: item.id)?.state { return true }
            return false
        }
    }

    private func accepted(_ item: InboxItem) async {
        await backend.simulateFinished(requestId: item.requestId, macId: item.macId, outcome: .answered)
    }

    private func assertSent(_ ids: [String], file: StaticString = #filePath, line: UInt = #line) async {
        let actual = await backend.submissions.map(\.requestId)
        XCTAssertEqual(actual, ids, file: file, line: line)
    }

    func testBusyMiddleNoteBlocksQuestion() async {
        let a = note(1), b = note(2), q = questionCard()
        await open([a, b, q], hold: false)
        form(q).setText("answer", question: 0)
        form(b).setText("draft", question: 0)
        let batch = capture()
        let preparation = UUID()
        for busy in ["envelope", "sending form", "preparing", "upload", "link", "missing form", "temporary absence"] {
            var middle = b
            switch busy {
            case "envelope": middle.state = .sending(clientMsgId: "prior", since: b.receivedAt)
            case "sending form": form(b).isSending = true
            case "preparing": form(b).setAttachmentPreparation(preparation, active: true)
            case "upload": form(b).uploadProgress = 0.4
            case "link":
                await backend.setLink(.macOffline, for: mac)
                await eventually { self.store.state.requestConnection(macId: self.mac) != .ready }
            case "missing form": middle.view = nil
            default: break
            }
            if busy == "temporary absence" {
                await backend.setLink(.macOffline, for: mac)
                await backend.removeRequestForNow(macId: mac, requestId: b.requestId)
                await eventually { self.store.state.removedForNowIds.contains(b.id) }
            } else { await snapshot([a, middle, q]) }
            XCTAssertEqual(store.pageSendBlock(batch), .paused, busy)
            let result = await store.sendPage(batch)
            XCTAssertEqual(result, .paused, busy)
            await assertSent([])
            XCTAssertEqual(form(b).answers[0].text, "draft", busy)
            XCTAssertNil(store.receipt)
            form(b).isSending = false
            form(b).uploadProgress = nil
            form(b).setAttachmentPreparation(preparation, active: false)
            await backend.setLink(.online, for: mac)
            await snapshot([a, b, q])
        }
    }

    func testExternalNoteFinishSatisfiesStep() async {
        let a = note(1), b = note(2), q = questionCard()
        await open([b, q, a])
        form(q).toggle(question: 0, option: 1)
        let task = send()
        await sending(a)
        await backend.simulateFinishedElsewhere(requestId: a.requestId)
        await sending(b)
        XCTAssertEqual(store.sentTick, 0)
        XCTAssertNil(store.receipt)
        XCTAssertTrue(store.finished.isEmpty)
        await accepted(b)
        await sending(q)
        XCTAssertEqual(store.sentTick, 1)
        await accepted(q)
        await check(task, .finished)
        await assertSent(["n1", "n2", "q"])
        XCTAssertEqual(store.receipt?.from, b.id)
        XCTAssertEqual(store.receipt?.summary, q.summary)
        XCTAssertEqual(store.sentTick, 2)
    }

    func testQuestionLostDuringFirstNoteStopsSuffix() async {
        let a = note(1), b = note(2), q = questionCard()
        await open([a, b, q])
        form(b).setText("keep", question: 0)
        form(q).setText("answer", question: 0)
        let task = send()
        await sending(a)
        // Deliver just the ordered finish. The stale inbox still lists the question.
        let barrier = await backend.finishEvent(q, .answeredElsewhere, by: "Mac")
        await eventually { self.store.consumed[barrier] != nil }
        XCTAssertTrue(store.notePageBusy)
        XCTAssertEqual(store.item(id: q.id)?.state, .pending)
        await accepted(a)
        await check(task, .paused)
        await assertSent(["n1"])
        XCTAssertEqual(form(b).answers[0].text, "keep")
        XCTAssertEqual(store.noteVisit?.members.map(\.id), [b.id])
        XCTAssertEqual(store.sentTick, 1)
        XCTAssertNil(store.receipt)
        XCTAssertFalse(store.monitorsEndedNotice(a.id))
    }

    func testQuestionGoneFromSnapshotStopsSuffixBeforeItsFinishEvent() async {
        let a = note(1), b = note(2), q = questionCard()
        await open([a, b, q])
        form(q).setText("answer", question: 0)
        let task = send()
        await sending(a)
        await snapshot(store.state.inbox.filter { $0.id != q.id })
        XCTAssertFalse(store.noteVisit!.terminalIDs.contains(q.id))
        await accepted(a)
        await check(task, .paused)
        await assertSent(["n1"])
        XCTAssertEqual(store.item(id: b.id)?.state, .pending)
        XCTAssertNil(store.receipt)
    }

    func testModeTurnsToWakeWithoutConsent() async {
        let a = note(1), b = note(2), q = questionCard()
        for refusedByHost in [false, true] {
            await open([a, b, q])
            form(b).setText("please read", question: 0)
            form(q).setText("answer", question: 0)
            let batch = capture()
            let task = Task { await store.sendPage(batch, wakeConsented: true) }
            await sending(a)
            if refusedByHost {
                await backend.failSubmission(id: b.id, reason: "needsWake")
            } else {
                var wake = b
                wake.view!.ask!.replyMode = "wake"
                await snapshot(store.state.inbox.map { $0.id == b.id ? wake : $0 })
            }
            await accepted(a)
            await check(task, .stopped(id: b.id, reason: "needsWake"))
            let sent = await backend.submissions
            XCTAssertEqual(sent.map(\.requestId), refusedByHost ? ["n1", "n2"] : ["n1"])
            XCTAssertEqual(sent.map(\.wake), Array(repeating: false, count: sent.count))
            XCTAssertEqual(form(b).answers[0].text, "please read")
            XCTAssertNil(store.receipt)
        }
    }

    func testPresetAndArmedQuestionSendLast() async throws {
        let a = note(1), b = note(2)
        let q = questionCard([question("first"), question("second"), question("last")])
        for preset in [true, false] {
            await open([b, q, a])
            let f = form(q)
            f.markSeen(2)
            f.setText("Keep first", question: 0)
            let todo = await backend.pageTodo(for: q)
            f.setTodoIds([todo])
            let n = form(b)
            n.setText("note reply", question: 0)
            _ = try XCTUnwrap(n.addAnnotation(start: 1, end: 2, quote: "n", note: "on note"))
            _ = try XCTUnwrap(f.addAnnotation(start: 1, end: 2, quote: "q", note: "on question"))
            if !preset { f.directive = AnswerDirectiveChoice(kind: .away, sessionOnly: true, note: "until tomorrow") }
            let task = send(preset ? .preset("Proceed") : .answer)
            await sending(a)
            await assertSent(["n1"])
            await accepted(a)
            await sending(b)
            await assertSent(["n1", "n2"])
            await accepted(b)
            await sending(q)
            let sent = await backend.submissions
            XCTAssertEqual(sent.map(\.requestId), ["n1", "n2", "q"])
            XCTAssertEqual(sent.map(\.action), ["send", "send", "send"])
            XCTAssertEqual(sent.map(\.wake), [false, false, false])
            XCTAssertEqual(sent.map(\.answers), [
                [AnswerItem(q: 0, sel: [0])], [AnswerItem(q: 0, text: "note reply")],
                [AnswerItem(q: 0, text: "Keep first")] + (preset ? [AnswerItem(q: 1, text: "Proceed")] : [])
            ])
            XCTAssertEqual(sent.map(\.annotations), [[], n.annotationItems, f.annotationItems])
            XCTAssertEqual(sent.map(\.todoIds), [[], [], [todo]])
            XCTAssertEqual(sent.map(\.directive), [nil, nil, f.directive?.wire])
            XCTAssertNil(store.receipt)
            await accepted(q)
            await check(task, .finished)
            XCTAssertEqual(store.receipt?.summary, q.summary)
        }
    }

    func testOnlyQuestionAckCompletesOriginatingVisit() async {
        let a = note(1), q = questionCard()
        for end in ["accepted", "named", "lost", "expired", "cancelled"] {
            await open([a, q])
            form(q).setText("answer", question: 0)
            let task = send()
            await sending(a)
            await accepted(a)
            await sending(q)
            XCTAssertNil(store.receipt)
            XCTAssertTrue(store.finished.isEmpty)
            XCTAssertFalse(store.monitorsEndedNotice(a.id))
            XCTAssertEqual(store.sentTick, 1)
            let outcome: HistoryOutcome
            switch end {
            case "lost": outcome = .answeredElsewhere
            case "expired": outcome = .expired
            case "cancelled": outcome = .cancelled
            default: outcome = .answered
            }
            let by = end == "named" ? "Other phone" : nil
            await backend.simulateFinished(requestId: q.requestId, outcome: outcome, by: by)
            await check(task, end == "accepted" ? .finished : .paused)
            await assertSent(["n1", "q"])
            XCTAssertEqual(store.finished[a.id]?.outcome, outcome)
            XCTAssertEqual(store.finished[a.id]?.by, by)
            XCTAssertEqual(store.receipt?.from, end == "accepted" ? a.id : nil)
            XCTAssertEqual(store.receipt?.summary, end == "accepted" ? q.summary : nil)
            XCTAssertEqual(store.sentTick, end == "accepted" ? 2 : 1)
            XCTAssertEqual(store.monitorsEndedNotice(a.id), end != "accepted")
        }
    }

    func testLateNoteKeepsItsVisitAndReadingPosition() async {
        let a = note(1), q = questionCard(), late = note(2)
        await open([a, q])
        form(q).setText("answer", question: 0)
        let position = RequestReadPosition(anchor: a.id, distance: 6, fallback: 90)
        store.saveRequestReadPosition(position, for: a.id)
        let task = send()
        await sending(a)
        await snapshot(store.state.inbox + [late])
        form(late).setText("later", question: 0)
        await accepted(a)
        await sending(q)
        await accepted(q)
        await check(task, .finished)
        await assertSent(["n1", "q"])
        XCTAssertEqual(store.inboxPath, [a.id])
        XCTAssertEqual(store.noteVisit?.members.map(\.id), [late.id])
        XCTAssertEqual(store.requestReadPosition(for: a.id), position)
        XCTAssertEqual(form(late).answers[0].text, "later")
        XCTAssertEqual(store.sentTick, 1)
        XCTAssertFalse(store.monitorsEndedNotice(a.id))
        XCTAssertNil(store.receipt)
        XCTAssertNil(store.pageSendBlock(capture()), "the remaining note can now send on its own")
    }

    func testReturnToSameOpenerCannotClaimEarlierTap() async {
        let a = note(1), q = questionCard()
        await open([a, q])
        form(q).setText("answer", question: 0)
        let task = send()
        await sending(a)
        store.inboxPath = []
        store.openFromList(a.id)
        await accepted(a)
        await sending(q)
        await accepted(q)
        await check(task, .finished)
        XCTAssertNil(store.receipt)
        XCTAssertEqual(store.inboxPath, [a.id])
        XCTAssertEqual(store.endedNotice(for: a.id)?.outcome, .answered)
        XCTAssertFalse(store.monitorsEndedNotice(a.id))
    }

    func testQuestionFinishBeforeItsSendingSnapshotAndSubmitReturn() async {
        let a = note(1), q = questionCard()
        await open([a, q])
        form(q).setText("answer", question: 0)
        let entered = expectation(description: "question envelope received")
        let (release, gate) = AsyncStream<Void>.makeStream()
        await backend.beforePageSendingSnapshot { item in
            if item.id == q.id {
                entered.fulfill()
                for await _ in release {}
            }
        }
        let task = send()
        await sending(a)
        await accepted(a)
        await fulfillment(of: [entered], timeout: 2)
        XCTAssertEqual(store.displayItem(id: q.id)?.state, .pending)
        let barrier = await backend.finishEvent(q, .answered)
        await eventually { self.store.consumed[barrier] != nil }
        XCTAssertEqual(store.item(id: q.id)?.state, .pending)
        XCTAssertNil(store.receipt, "enqueue has not returned")
        XCTAssertFalse(store.monitorsEndedNotice(a.id))
        await snapshot([])
        gate.finish()
        await check(task, .finished)
        XCTAssertEqual(store.receipt?.summary, q.summary)
        XCTAssertEqual(store.sentTick, 2)
    }

    func testQuestionEndsBeforeItsTurnAndLastNoteCannotClaimItsReceipt() async {
        let a = note(1), q = questionCard()
        await open([a, q])
        form(q).setText("answer", question: 0)
        let task = send()
        await sending(a)
        await accepted(q) // A previously timed-out submission of this phone won.
        await eventually { self.store.noteVisit?.terminalIDs.contains(q.id) == true }
        await accepted(a)
        await check(task, .paused)
        await assertSent(["n1"])
        XCTAssertNil(store.receipt)
        XCTAssertEqual(store.endedNotice(for: a.id)?.outcome, .answered)
    }

    func testEmptySnapshotBeforeEitherTerminalWaitsForQuestionOutcome() async {
        let a = note(1), q = questionCard()
        await open([a, q])
        form(q).setText("answer", question: 0)
        let task = send()
        await sending(a)
        await snapshot([])
        let noteEnd = await backend.finishEvent(a, .answered)
        await eventually { self.store.consumed[noteEnd] != nil }
        XCTAssertTrue(store.finished.isEmpty)
        XCTAssertNil(store.receipt)
        XCTAssertEqual(store.sentTick, 1)
        XCTAssertFalse(store.monitorsEndedNotice(a.id))
        await check(task, .paused)
        let qEnd = await backend.finishEvent(q, .answeredElsewhere, by: "Mac")
        await eventually { self.store.consumed[qEnd] != nil }
        XCTAssertEqual(store.endedNotice(for: a.id)?.by, "Mac")
    }

    func testQuestionBecomesUnsendableAtItsTurn() async {
        let a = note(1), q = questionCard()
        await open([a, q])
        form(q).setText("original", question: 0)
        let task = send()
        await sending(a)
        form(q).setText("   ", question: 0)
        await accepted(a)
        await check(task, .paused)
        await assertSent(["n1"])
        XCTAssertEqual(store.item(id: q.id)?.state, .pending)
        XCTAssertEqual(form(q).answers[0].text, "   ")
        XCTAssertNil(store.receipt)
    }

    func testQuestionRefusalOrOfflineAtSubmitKeepsTheQuestion() async {
        let a = note(1), q = questionCard()
        for reason in [Wire.todoGone, "timeout", "offline"] {
            await open([a, q])
            form(q).setText("answer", question: 0)
            let task = send()
            await sending(a)
            if reason == "offline" { await backend.setUnreachable([mac]) }
            else { await backend.failSubmission(id: q.id, reason: reason) }
            await accepted(a)
            let expected = reason == "offline" ? BackendError.macOffline.localizedDescription : reason
            await check(task, .stopped(id: q.id, reason: expected))
            await assertSent(reason == "offline" ? ["n1"] : ["n1", "q"])
            if reason == "offline" {
                XCTAssertEqual(store.item(id: q.id)?.state, .pending)
                XCTAssertEqual(store.requestErrors[a.id], expected)
            } else {
                await eventually {
                    if case .failed(_, reason) = self.store.item(id: q.id)?.state { return true }
                    return false
                }
            }
            XCTAssertEqual(form(q).answers[0].text, "answer")
            XCTAssertNil(store.receipt)
        }
    }

    func testBackgroundingPausesTheQuestionAndAFreshTapReplans() async {
        let a = note(1), q = questionCard()
        await open([a, q])
        form(q).setText("answer", question: 0)
        let task = send()
        await sending(a)
        await store.setForeground(false)
        await store.setForeground(true)
        await eventually { self.store.state.foreground }
        await accepted(a)
        await check(task, .paused)
        await assertSent(["n1"])
        XCTAssertNil(store.receipt)
        let retry = send()
        await sending(q)
        await accepted(q)
        await check(retry, .finished)
        await assertSent(["n1", "q"])
        XCTAssertEqual(store.receipt?.from, a.id)
        XCTAssertEqual(store.receipt?.summary, q.summary)
    }

    func testActiveBatchReservesParticipantsAndAnIndependentRequestCanSend() async throws {
        let a = note(1), q = questionCard()
        let other = groupNote("other", macId: mac, agentKey: "codex:other")
        await open([q, other])
        form(q).setText("draft", question: 0)
        await backend.setFailNextSubmission(true)
        try await store.send(form(q), item: q)
        await eventually { if case .failed = self.store.item(id: q.id)?.state { true } else { false } }
        let failed = store.item(id: q.id)!
        await snapshot([failed, a, other])
        let task = send()
        await sending(a)
        let second = await store.sendPage(capture())
        XCTAssertEqual(second, .paused)
        store.inboxPath = []
        try await store.retry(failed)
        await store.discardFailure(failed)
        try await store.cancel(q)
        try await store.send(form(q), item: q)
        try await store.send(form(other), item: other, noteAction: .received)
        await sending(other)
        await assertSent(["q", "n1", "other"])
        XCTAssertEqual(store.item(id: q.id)?.state, failed.state)
        await accepted(a)
        await sending(q)
        await accepted(q)
        await check(task, .finished)
    }

    func testIndividualNoteAcknowledgementKeepsTheMixedQuestionOpen() async throws {
        let a = note(1), q = questionCard()
        await open([a, q], hold: false)
        form(q).setText("keep reading", question: 0)
        try await store.send(form(a), item: a, noteAction: .received)
        await eventually { self.store.noteVisit?.terminalIDs.contains(a.id) == true }
        await assertSent(["n1"])
        XCTAssertEqual(store.noteVisit?.members.map(\.id), [q.id])
        XCTAssertEqual(form(q).answers[0].text, "keep reading")
        XCTAssertNil(store.receipt)
    }

    func testDirectQuestionSendAndPresetUseThePageOrder() async throws {
        let a = note(1), q = questionCard()
        for preset: String? in [nil, "Proceed"] {
            await open([a, q], hold: false)
            if preset == nil { form(q).setText("typed", question: 0) }
            try await store.send(form(q), item: q, quickReply: preset)
            let sent = await backend.submissions
            XCTAssertEqual(sent.map(\.requestId), ["n1", "q"])
            XCTAssertEqual(sent.map(\.answers), [[AnswerItem(q: 0, sel: [0])], [AnswerItem(q: 0, text: preset ?? "typed")]])
            XCTAssertEqual(store.receipt?.summary, q.summary)
        }
    }

    func testEndedVisitDisablesSend() async {
        let q = questionCard()
        await open([q])
        await backend.simulateFinishedElsewhere(requestId: q.requestId)
        await eventually { self.store.endedNotice(for: q.id) != nil }
        XCTAssertEqual(store.pageSendBlock(capture()), .paused)
        await assertSent([])
    }

    func testNoteOnlyBusyMemberBlocksEarlierAcknowledgement() async {
        let a = note(1)
        var b = note(2)
        b.state = .sending(clientMsgId: "already-sent", since: b.receivedAt)
        await open([a, b], hold: false)
        let batch = capture()
        let result = await store.sendPage(batch)
        let sent = await backend.submissions
        XCTAssertEqual(result, .paused)
        XCTAssertEqual(sent.map(\.requestId), [])
        XCTAssertEqual(store.item(id: a.id)?.state, .pending)
    }

    func testUncapturedNoteEndingInTheQuestionsSnapshotCannotSettleTheVisit() async {
        let a = note(1), late = note(2), q = questionCard()
        await open([a, q])
        form(q).setText("answer", question: 0)
        let task = send()
        await sending(a)
        await snapshot(store.state.inbox + [late])
        await accepted(a)
        await sending(q)
        await snapshot([])
        let noteEnd = await backend.finishEvent(late, .answeredElsewhere, by: "Mac")
        await eventually { self.store.consumed[noteEnd] != nil }
        XCTAssertTrue(store.finished.isEmpty)
        XCTAssertFalse(store.monitorsEndedNotice(a.id))
        let qEnd = await backend.finishEvent(q, .answered)
        await eventually { self.store.consumed[qEnd] != nil }
        await check(task, .finished)
        XCTAssertEqual(store.receipt?.summary, q.summary)
    }

    func testClosedVisitStillObservesAnUnstartedNotesOrderedTerminal() async {
        let a = note(1), b = note(2), q = questionCard()
        await open([a, b, q])
        form(q).setText("answer", question: 0)
        let task = send()
        await sending(a)
        store.inboxPath = []
        let barrier = await backend.finishEvent(b, .answeredElsewhere, by: "Mac")
        await eventually { self.store.consumed[barrier] != nil }
        await accepted(a)
        await sending(q)
        await accepted(q)
        await check(task, .finished)
        await assertSent(["n1", "q"])
        XCTAssertNil(store.receipt)
    }

    func testSeparateRowCannotStartASecondPageOperation() async {
        let a = note(1), q = questionCard()
        let other = groupNote("other", macId: mac, agentKey: "codex:separate")
        let last = groupNote("last", macId: mac, agentKey: "codex:separate")
        await open([a, q, other, last])
        form(q).setText("answer", question: 0)
        let first = send()
        await sending(a)
        store.openFromList(other.id)
        let second = send()
        await check(second, .paused)
        await assertSent(["n1"])
        await accepted(a)
        await sending(q)
        await accepted(q)
        await check(first, .finished)
    }

    func testPreflightPrefersABusyCardToAWakePrompt() async {
        let a = note(1)
        var b = note(2)
        b.view!.ask!.replyMode = "wake"
        let c = note(3)
        await open([a, b, c], hold: false)
        form(b).setText("reply", question: 0)
        form(c).uploadProgress = 0.3
        let result = await store.sendPage(capture())
        XCTAssertEqual(result, .paused)
        await assertSent([])
    }

    func testBackgroundBeforeTapPausesWithoutSending() async {
        let a = note(1), q = questionCard()
        await open([a, q], hold: false)
        form(q).setText("answer", question: 0)
        await store.setForeground(false)
        await eventually { !self.store.state.foreground }
        let result = await store.sendPage(capture())
        XCTAssertEqual(result, .paused)
        await assertSent([])
    }

    func testQuestionAlreadyEndedWhenTheCaptureResumesStopsBeforeTheFirstNote() async {
        let a = note(1), q = questionCard()
        await open([a, q], hold: false)
        form(q).setText("answer", question: 0)
        let batch = capture()
        let barrier = await backend.finishEvent(q, .answeredElsewhere, by: "Mac")
        await eventually { self.store.consumed[barrier] != nil }
        let result = await store.sendPage(batch)
        XCTAssertEqual(result, .paused)
        await assertSent([])
    }

    func testAbsentCapturedNoteWithMatchingHistoryAfterPopIsSatisfied() async {
        let seed = MockData.history(now: Date()).first { $0.macId == mac }!
        let a = groupNote(seed.request.id, at: 1, macId: mac)
        let b = note(2)
        await open([a, b], hold: false)
        let batch = capture()
        store.inboxPath = []
        await snapshot([b])
        let result = await store.sendPage(batch)
        XCTAssertEqual(result, .finished)
        await assertSent(["n2"])
    }

    func testDisarmingDuringTheNotesPausesAnArmedQuestion() async {
        let a = note(1), q = questionCard()
        await open([a, q])
        form(q).directive = .mute
        let task = send()
        await sending(a)
        form(q).directive = nil
        await accepted(a)
        await check(task, .paused)
        await assertSent(["n1"])
    }

    func testNoteUploadObservesItsOwnTerminalAndChangesInReadiness() async throws {
        for change in ["ordered finish", "offline", "missing card"] {
            let a = note(1), q = questionCard()
            await open([a, q])
            let f = form(a)
            _ = try f.addAttachment(name: "file.txt", mime: "text/plain", data: Data([1]), isImage: false, question: 0)
            _ = try f.addAttachment(name: "second.txt", mime: "text/plain", data: Data([2]), isImage: false, question: 0)
            form(q).setText("answer", question: 0)
            let gate = await holdUploads()
            let task = send()
            await eventually { f.uploadProgress != nil }
            switch change {
            case "ordered finish":
                let barrier = await backend.finishEvent(a, .expired)
                await eventually { self.store.consumed[barrier] != nil }
            case "offline":
                await backend.setLink(.macOffline, for: mac)
                await eventually { self.store.state.requestConnection(macId: self.mac) == .macOffline }
            default: await snapshot([q])
            }
            gate.finish()
            if change == "ordered finish" {
                await sending(q)
                await accepted(q)
                await check(task, .finished)
                await assertSent(["q"])
            } else {
                await check(task, .paused)
                await assertSent([])
                XCTAssertEqual(f.attachmentCount, 2)
            }
            let uploaded = await backend.uploads.map(\.name)
            XCTAssertEqual(uploaded, ["file.txt"], change)
        }
    }

    func testReaderOnOtherQuestionVisitCannotReceiveTheFirstVisitsReceipt() async {
        let a = note(1), q = questionCard()
        await open([a, q])
        form(q).setText("answer", question: 0)
        let task = send()
        await sending(a)
        store.inboxPath = []
        store.openFromList(q.id)
        await accepted(a)
        await sending(q)
        await accepted(q)
        await check(task, .finished)
        XCTAssertEqual(store.inboxPath, [q.id])
        XCTAssertNil(store.receipt)
        XCTAssertEqual(store.endedNotice(for: q.id)?.outcome, .answered)
        XCTAssertFalse(store.monitorsEndedNotice(q.id))
    }

    func testOtherVisitKeepsItsOwnReceiptWhileTheBatchWaits() async throws {
        let a = note(1), q = questionCard()
        var other = pageQuestion("other", at: 3, macId: mac, agentKey: "codex:other")
        other.view!.ask = q.view!.ask
        await open([a, q, other])
        form(q).setText("answer", question: 0)
        let task = send()
        await sending(a)
        store.openFromList(other.id)
        try await store.send(form(other), item: other)
        await sending(other)
        await accepted(other)
        await eventually { self.store.receipt?.from == other.id }
        let receipt = store.receipt
        let otherEnd = store.finished[other.id]
        await accepted(a)
        await sending(q)
        await accepted(q)
        await check(task, .finished)
        XCTAssertEqual(store.receipt, receipt)
        XCTAssertEqual(store.finished[other.id], otherEnd)
        XCTAssertEqual(store.inboxPath, [other.id])
    }

    func testForeignFailureDoesNotReleaseTheNoteWaiter() async throws {
        let a = note(1), q = questionCard()
        let other = groupNote("other", macId: mac, agentKey: "codex:other")
        await open([a, q, other])
        form(q).setText("answer", question: 0)
        let task = send()
        await sending(a)
        await backend.setFailNextSubmission(true)
        try await store.send(form(other), item: other, noteAction: .received)
        let barrier = await backend.eventBarrier(mac)
        await eventually { self.store.consumed[barrier] != nil }
        XCTAssertTrue(store.notePageBusy)
        await assertSent(["n1", "other"])
        await accepted(a)
        await sending(q)
        await accepted(q)
        await check(task, .finished)
        XCTAssertEqual(store.receipt?.from, a.id)
    }

    func testNavigatingBetweenCaptureAndExecutionSendsOnlyTheCapturedPage() async {
        let a = note(1), q = questionCard()
        let other = groupNote("other", macId: mac, agentKey: "codex:other")
        await open([a, q, other], hold: false)
        form(q).setText("answer", question: 0)
        let batch = capture()
        store.openFromList(other.id)
        let result = await store.sendPage(batch)
        XCTAssertEqual(result, .finished)
        await assertSent(["n1", "q"])
        XCTAssertEqual(store.inboxPath, [other.id])
        XCTAssertEqual(store.item(id: other.id)?.state, .pending)
        XCTAssertNil(store.receipt)
        XCTAssertFalse(store.monitorsEndedNotice(other.id))
    }

    func testRemoteQuestionAfterLeavingAndReturningDoesNotStartACountdown() async {
        let a = note(1), q = questionCard()
        await open([a, q])
        form(q).setText("answer", question: 0)
        let task = send()
        await sending(a)
        store.inboxPath = []
        store.openFromList(a.id)
        await accepted(a)
        await sending(q)
        await backend.simulateFinishedElsewhere(requestId: q.requestId)
        await check(task, .paused)
        XCTAssertNotNil(store.endedNotice(for: a.id))
        XCTAssertFalse(store.monitorsEndedNotice(a.id))
        XCTAssertNil(store.receipt)
    }

    func testTwoMixedWakeRoutesReportTheFirstBlockedCard() async {
        var a = note(1), b = note(2)
        let q = questionCard()
        a.view!.ask!.replyMode = "wake"
        b.view!.ask!.replyMode = "wake"
        await open([b, a, q], hold: false)
        for item in [a, b, q] { form(item).setText("reply", question: 0) }
        let result = await store.sendPage(capture())
        XCTAssertEqual(result, .stopped(id: a.id, reason: "needsWake"))
        await assertSent([])
    }

    func testInboxSwipeOnTheOpenRowSettlesItsActualVisit() async throws {
        let a = note(1), b = note(2)
        await open([b, a], hold: false)
        let row = try XCTUnwrap(store.requestPages(store.state.inbox).rowByMemberID[a.id])
        let result = await store.receiveAll(row)
        XCTAssertEqual(result, .finished)
        await assertSent(["n1", "n2"])
        XCTAssertEqual(store.receipt?.from, b.id)
    }

    func testInboxSwipeOnAnotherRowReportsItsOwnError() async throws {
        let a = note(1)
        let b = groupNote("b", at: 2, macId: mac, agentKey: "codex:separate")
        let c = groupNote("c", at: 3, macId: mac, agentKey: "codex:separate")
        await open([a, b, c])
        let row = try XCTUnwrap(store.requestPages(store.state.inbox).rowByMemberID[b.id])
        await backend.setUnreachable([mac])
        let result = await store.receiveAll(row)
        XCTAssertEqual(result, .stopped(id: b.id, reason: BackendError.macOffline.localizedDescription))
        XCTAssertNil(store.requestErrors[a.id])
        XCTAssertEqual(store.banner?.subtitle, BackendError.macOffline.localizedDescription)
    }

    func testPriorQuestionEnvelopeWinsDuringUploadBeforeThisBatchEnqueues() async throws {
        let a = note(1), q = questionCard()
        await open([q])
        let f = form(q)
        f.setText("first answer", question: 0)
        await backend.setFailNextSubmission(true)
        try await store.send(f, item: q)
        await eventually { if case .failed = self.store.item(id: q.id)?.state { true } else { false } }
        await snapshot([store.item(id: q.id)!, a])
        f.setText("edited answer", question: 0)
        _ = try f.addAttachment(name: "edited.txt", mime: "text/plain", data: Data([2]), isImage: false, question: 0)
        let gate = await holdUploads()
        let task = send()
        await sending(a)
        await accepted(a)
        await eventually { f.uploadProgress != nil }
        await accepted(q)
        await eventually { self.store.noteVisit?.terminalIDs.contains(q.id) == true }
        gate.finish()
        await check(task, .paused)
        await assertSent(["q", "n1"])
        XCTAssertNil(store.receipt)
        XCTAssertEqual(store.endedNotice(for: q.id)?.outcome, .answered)
    }

    func testAnonymousAnswerAfterTheEditedEnvelopeIsEnqueuedSettlesTheCurrentVisit() async throws {
        let a = note(1), q = questionCard()
        await open([q])
        let f = form(q)
        f.setText("first", question: 0)
        await backend.setFailNextSubmission(true)
        try await store.send(f, item: q)
        await eventually { if case .failed = self.store.item(id: q.id)?.state { true } else { false } }
        await snapshot([store.item(id: q.id)!, a])
        store.inboxPath = []
        store.openFromList(a.id)
        form(q).setText("edited", question: 0)
        let task = send()
        await sending(a)
        await accepted(a)
        await sending(q)
        let sent = await backend.submissions
        XCTAssertEqual(sent.map(\.requestId), ["q", "n1", "q"])
        XCTAssertEqual(sent.map(\.answers), [[AnswerItem(q: 0, text: "first")], [AnswerItem(q: 0, sel: [0])],
                                           [AnswerItem(q: 0, text: "edited")]])
        // Both local envelopes address this question. The ordered terminal has no envelope identity.
        await accepted(q)
        await check(task, .finished)
        XCTAssertEqual(store.receipt?.from, a.id)
        XCTAssertEqual(store.receipt?.summary, q.summary)
        XCTAssertEqual(store.sentTick, 2)
    }

    func testMixedPageS8Eligibility() async throws {
        struct Row {
            let name: String
            let enabled: Bool
            let intent: RequestPageIntent
            init(_ name: String, _ enabled: Bool, _ intent: RequestPageIntent = .answer) {
                self.name = name
                self.enabled = enabled
                self.intent = intent
            }
        }
        let rows: [Row] = [
            Row("empty", false), Row("spaces", false), Row("annotations", false),
            Row("note only", false), Row("selection", true), Row("text", true),
            Row("image", true), Row("file", true), Row("strict incomplete", false),
            Row("strict armed incomplete", false), Row("strict complete", true),
            Row("picked todo", true), Row("unsupported picked todo", false),
            Row("queue todo", true), Row("queue end", true),
            Row("away", true), Row("away with note", true), Row("mute", true),
            Row("unsupported armed", false), Row("preset fills", true, .preset("Proceed")),
            Row("preset partially filled", true, .preset("Proceed")),
            Row("preset no target", false, .preset("Proceed")),
            Row("preset whitespace draft", false, .preset("Proceed")),
            Row("preset not offered", false, .preset("other")), Row("unsupported menu", false, .preset("Proceed")),
            Row("strict preset", false, .preset("Proceed")), Row("queue preset", false, .preset("Proceed")),
            Row("unread last", false), Row("unread last preset", false, .preset("Proceed")),
            Row("add todo wins", false), Row("add todo before preset", false, .preset("Proceed")),
            Row("offline", false)
        ]
        for row in rows {
            let a = note(1)
            let queue = row.name.hasPrefix("queue")
            let questions = queue ? [QuestionView(text: "What's next?", options: [
                OptionView(text: "Task", recommended: false, todo: true), OptionView(text: "End", recommended: false)
            ])] : [question("First", "A", "B"), question("Last", "End")]
            let q = questionCard(questions, strict: row.name.hasPrefix("strict"), queue: queue)
            await open([a, q])
            let f = form(q)
            if !row.name.hasPrefix("unread") { f.markSeen(1) }
            switch row.name {
            case "spaces": f.setText(" \n ", question: 0)
            case "annotations": _ = try XCTUnwrap(f.addAnnotation(start: 0, end: 1, quote: "q", note: "only"))
            case "note only": form(a).setText("note reply", question: 0)
            case "selection", "strict incomplete", "unread last", "preset partially filled":
                f.toggle(question: 0, option: 0)
            case "text": f.setText(" yes ", question: 0)
            case "image", "file":
                let image = row.name == "image"
                _ = try f.addAttachment(name: image ? "pic.png" : "log.txt", mime: image ? "image/png" : "text/plain",
                                        data: Data([1]), isImage: image, question: 0)
            case "strict armed incomplete": f.toggle(question: 0, option: 0); f.directive = .away
            case "strict complete", "strict preset": f.toggle(question: 0, option: 0); f.toggle(question: 1, option: 0)
            case "picked todo", "unsupported picked todo": f.setTodoIds(["picked"])
            case "queue todo":
                f.toggle(question: 0, option: 1)
                f.setTodoIds(["picked"])
                XCTAssertEqual(f.answers[0].selected, [])
            case "queue end":
                f.setTodoIds(["picked"])
                f.toggle(question: 0, option: 1)
                XCTAssertEqual(f.todoIds, [])
            case "away", "unsupported armed": f.directive = .away
            case "away with note": f.directive = AnswerDirectiveChoice(kind: .away, note: "tomorrow")
            case "mute": f.directive = .mute
            case "preset no target": f.setText("one", question: 0); f.setTodoIds(["two"])
            case "preset whitespace draft": f.setText(" ", question: 0); f.setText(" \n ", question: 1)
            case "add todo wins", "add todo before preset": f.setText("ready", question: 0); store.todoPicker(for: q)!.addText = "draft"
            case "offline":
                f.setText("answer", question: 0)
                await backend.setLink(.macOffline, for: mac)
                await eventually { self.store.state.requestConnection(macId: self.mac) == .macOffline }
            default: break
            }
            if row.name.hasPrefix("unsupported") {
                await backend.setPageCapabilities(supported: false)
                await eventually { !self.store.offersDirectives(for: q) }
            }
            XCTAssertEqual(store.pageSendBlock(capture(row.intent)) == nil, row.enabled, row.name)
        }
    }

    func testRetryOfFailedQuestionReusesItsEnvelopeAfterTheNotes() async throws {
        let a = note(1), q = questionCard()
        for preset: String? in [nil, "Proceed"] {
            await open([q])
            let f = form(q)
            if preset == nil { f.setText("original", question: 0) }
            await backend.setFailNextSubmission(true)
            try await store.send(f, item: q, quickReply: preset)
            await eventually { if case .failed = self.store.item(id: q.id)?.state { true } else { false } }
            let failed = store.item(id: q.id)!
            guard case .failed(let message, _) = failed.state else { return XCTFail("missing envelope") }
            if preset == nil { f.setText("edited", question: 0) }
            else { XCTAssertTrue(f.answers[0].isEmpty, "the preset text belongs to the envelope") }
            await snapshot([failed, a])
            let retry = Task { try await store.retry(failed) }
            await sending(a)
            XCTAssertEqual(store.item(id: q.id)?.state, failed.state)
            XCTAssertNil(store.receipt)
            await accepted(a)
            await sending(q)
            guard case .sending(let retransmitted, _) = store.item(id: q.id)?.state else { return XCTFail("missing retry") }
            XCTAssertEqual(retransmitted, message)
            let sent = await backend.submissions
            XCTAssertEqual(sent.map(\.requestId), ["q", "n1"])
            XCTAssertEqual(sent.map(\.answers), [[AnswerItem(q: 0, text: preset ?? "original")], [AnswerItem(q: 0, sel: [0])]])
            XCTAssertTrue(store.notePageBusy)
            await accepted(q)
            try await retry.value
            XCTAssertEqual(store.receipt?.summary, q.summary)
            XCTAssertEqual(store.sentTick, 2)
        }
    }

    func testDiscardingTheFailureBeforeTheCapturedRetryStartsBlocksIt() async throws {
        let a = note(1), q = questionCard()
        await open([q], hold: false)
        form(q).setText("original", question: 0)
        await backend.setFailNextSubmission(true)
        try await store.send(form(q), item: q)
        await eventually { if case .failed = self.store.item(id: q.id)?.state { true } else { false } }
        let failed = store.item(id: q.id)!
        guard case .failed(let message, _) = failed.state else { return XCTFail("missing failed envelope") }
        await snapshot([failed, a])
        let batch = capture(.retry(clientMsgId: message))
        await store.discardFailure(failed)
        await eventually { self.store.item(id: q.id)?.state == .pending }
        let result = await store.sendPage(batch)
        XCTAssertEqual(result, .paused)
        await assertSent(["q"])
    }

    func testChangingTheNextNoteToBusyPausesAtItsCard() async {
        let a = note(1), b = note(2), q = questionCard()
        await open([a, b, q])
        form(q).setText("answer", question: 0)
        let task = send()
        await sending(a)
        form(b).setAttachmentPreparation(UUID(), active: true)
        await accepted(a)
        await check(task, .paused)
        await assertSent(["n1"])
        XCTAssertEqual(store.noteVisit?.members.map(\.id), [b.id, q.id])
    }

    func testLostQuestionDuringNoteUploadDoesNotEnqueueTheNote() async throws {
        let a = note(1), q = questionCard()
        await open([a, q])
        let f = form(a)
        _ = try f.addAttachment(name: "file.txt", mime: "text/plain", data: Data([1]), isImage: false, question: 0)
        form(q).setText("answer", question: 0)
        let gate = await holdUploads()
        let task = send()
        await eventually { f.uploadProgress != nil }
        await backend.simulateFinishedElsewhere(requestId: q.requestId)
        await eventually { self.store.noteVisit?.terminalIDs.contains(q.id) == true }
        gate.finish()
        await check(task, .paused)
        await assertSent([])
        XCTAssertEqual(f.attachmentCount, 1)
        XCTAssertEqual(store.item(id: a.id)?.state, .pending)
        XCTAssertNil(store.receipt)
    }

    func testNoteRouteChangesDuringUploadKeepItsDraft() async throws {
        let a = note(1), q = questionCard()
        await open([a, q])
        let f = form(a)
        _ = try f.addAttachment(name: "file.txt", mime: "text/plain", data: Data([1]), isImage: false, question: 0)
        form(q).setText("answer", question: 0)
        let gate = await holdUploads()
        let task = send()
        await eventually { f.uploadProgress != nil }
        var changed = a
        changed.view!.ask!.replyMode = "wake"
        await snapshot([changed, q])
        gate.finish()
        await check(task, .paused)
        await assertSent([])
        XCTAssertEqual(f.attachmentCount, 1)
    }

    func testQuestionEligibilityIsCheckedAfterItsAttachmentUpload() async throws {
        let a = note(1), q = questionCard()
        await open([a, q])
        let f = form(q)
        let file = try f.addAttachment(name: "file.txt", mime: "text/plain", data: Data([1]), isImage: false, question: 0)
        let gate = await holdUploads()
        let task = send()
        await sending(a)
        await accepted(a)
        await eventually { f.uploadProgress != nil }
        f.removeAttachment(id: file.id, question: 0)
        gate.finish()
        await check(task, .paused)
        await assertSent(["n1"])
        XCTAssertNil(store.receipt)
    }

    func testFailedUploadLeavesTheDraftAndSuffix() async throws {
        let a = note(1), q = questionCard()
        await open([a, q])
        form(q).setText("answer", question: 0)
        let f = form(a)
        _ = try f.addAttachment(name: "file.txt", mime: "text/plain", data: Data([1]), isImage: false, question: 0)
        await backend.setUnreachable([mac])
        await check(send(), .stopped(id: a.id, reason: BackendError.macOffline.localizedDescription))
        await assertSent([])
        XCTAssertEqual(f.attachmentCount, 1)
        XCTAssertEqual(form(q).answers[0].text, "answer")
        XCTAssertNil(store.receipt)
    }

    func testUnknownRequestRequiresMatchingHistoryBeforeSendingQuestion() async throws {
        for hasHistory in [false, true] {
            // Exercise the window after the engine removed a request and before the store consumed its event/snapshot.
            let seed = MockData.history(now: Date()).first { $0.macId == mac }!
            let a = groupNote(hasHistory ? seed.request.id : "unconfirmed", at: 1, macId: mac)
            let q = questionCard()
            await open([a, q], hold: false)
            form(q).setText("answer", question: 0)
            await backend.removeWithoutPublishing(a)
            let result = await store.sendPage(capture())
            XCTAssertEqual(result, hasHistory ? .finished : .paused)
            await assertSent(hasHistory ? ["q"] : [])
        }
    }

    func testOrderedTerminalBetweenCaptureAndExecutionSkipsTheNote() async {
        let a = note(1), b = note(2), q = questionCard()
        await open([a, b, q])
        form(q).setText("answer", question: 0)
        let batch = capture()
        let barrier = await backend.finishEvent(b, .answeredElsewhere, by: "Mac")
        await eventually { self.store.consumed[barrier] != nil }
        let task = Task { await store.sendPage(batch) }
        await sending(a)
        await accepted(a)
        await sending(q)
        await accepted(q)
        await check(task, .finished)
        await assertSent(["n1", "q"])
    }
}

private extension MockBackend {
    func setPageCapabilities(supported: Bool = true) {
        state.macs[0].caps.away = supported
        state.macs[0].caps.answerTodos = supported
        publish()
    }

    func finishEvent(_ item: InboxItem, _ outcome: HistoryOutcome, by: String? = nil) -> String {
        eventOut.yield(.requestFinished(macId: item.macId, requestId: item.requestId, outcome: outcome, by: by))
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
