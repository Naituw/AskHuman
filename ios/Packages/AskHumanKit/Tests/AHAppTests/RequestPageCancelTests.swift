import XCTest
import AHProtocol
import AHStore
@testable import AHCore
@testable import AHMock

@MainActor
final class RequestPageCancelTests: ReadRequestPageTestCase {
    private func cancel(_ batch: RequestPageBatch) -> Task<RequestPageCancelResult, Never> {
        Task { await store.cancelPage(batch) }
    }

    private func result(_ task: Task<RequestPageCancelResult, Never>,
                        file: StaticString = #filePath, line: UInt = #line) async throws -> RequestPageCancelResult {
        let done = expectation(description: "Cancel pass settles")
        var value: RequestPageCancelResult?
        Task {
            value = await task.value
            done.fulfill()
        }
        await fulfillment(of: [done], timeout: 2)
        return try XCTUnwrap(value, file: file, line: line)
    }

    private func cancelAck(_ q: InboxItem) async {
        await backend.simulateFinished(requestId: q.requestId, macId: q.macId, outcome: .cancelled)
    }

    func testCancelReconcilesAFallbackEvenWhenItsSendingSnapshotWasSkipped() async throws {
        let a = note(1)
        var q = questionCard()
        q.state = .failed(clientMsgId: "older", reason: "timeout")
        for state in [q.state, .sending(clientMsgId: "older", since: q.receivedAt), .pending] {
            await open([a, q])
            var restored = q
            restored.state = state
            // By the time submit returns, the snapshot stream has already skipped over this cancel.
            await backend.beforePageSendingSnapshot { [restored] item in
                if item.id == restored.id { await self.snapshot([restored]) }
            }
            let task = cancel(capture(.cancel))
            await sending(a)
            await accepted(a)
            let pass = try await result(task)
            XCTAssertEqual(pass.failures.map(\.id), [q.id])
            XCTAssertEqual(pass.survivors?.ids, [q.id])
            XCTAssertFalse(store.notePageBusy)
        }
    }

    func testDelayedTimeoutEventForAnOlderAnswerCannotFailTheNewCancel() async throws {
        let a = note(1)
        var q = questionCard()
        q.state = .failed(clientMsgId: "older", reason: "timeout")
        await open([a, q])
        let task = cancel(capture(.cancel))
        await sending(a)
        await accepted(a)
        await sending(q)
        await backend.eventOut.yield(.submissionFailed(macId: mac, requestId: q.requestId, reason: "timeout"))
        let barrier = await backend.eventBarrier(mac)
        await eventually { self.store.consumed[barrier] != nil }
        XCTAssertTrue(store.notePageBusy)
        await cancelAck(q)
        let pass = try await result(task)
        XCTAssertTrue(pass.failures.isEmpty)
        XCTAssertNil(pass.survivors)
    }

    private func assertPayloads(_ notes: [InboxItem], question q: InboxItem?, batchRemainder: Bool = false,
                                file: StaticString = #filePath, line: UInt = #line) async {
        let batched = notes.count > 1 || batchRemainder
        await assertNoteBatches(batched ? [notes.map(\.requestId)] : [], file: file, line: line)
        var expected = (batched ? [] : notes).map { item in
            MockBackend.Submission(macId: item.macId, requestId: item.requestId, action: "send",
                                   answers: [AnswerItem(q: 0, sel: [0])], wireIndex: nil, dismiss: false, input: nil)
        }
        if let q {
            expected.append(.init(macId: q.macId, requestId: q.requestId, action: "cancel", answers: [],
                                  wireIndex: nil, dismiss: false, input: nil))
        }
        let actual = await backend.submissions
        let uploads = await backend.uploads
        XCTAssertEqual(actual, expected, file: file, line: line)
        XCTAssertTrue(uploads.isEmpty, file: file, line: line)
    }

    func testCancelAcknowledgesFilledNotesAsReceivedThenCancelsTheQuestion() async throws {
        var a = note(1)
        a.view!.ask!.replyMode = "wake"
        let b = note(2), q = questionCard()
        await open([b, q, a])
        let f = form(a)
        f.setText("Discard my reply", question: 0)
        let attachment = try f.addAttachment(name: "log.txt", mime: "text/plain", data: Data([1]), isImage: false, question: 0)
        let file = f.url(of: attachment)
        _ = try XCTUnwrap(f.addAnnotation(start: 0, end: 1, quote: "n", note: "note annotation"))
        let answer = form(q)
        answer.toggle(question: 0, option: 1)
        answer.setText("Discard answer", question: 0)
        answer.setTodoIds(["t1"])
        answer.directive = .away
        _ = try XCTUnwrap(answer.addAnnotation(start: 0, end: 1, quote: "q", note: "answer annotation"))
        store.todoPicker(for: q)!.addText = "another todo"
        XCTAssertTrue(store.hasTodoDraft(for: q.id))
        f.flush()
        answer.flush()
        let batch = capture(.cancel)
        XCTAssertNil(store.pageCancelBlock(batch))
        let task = cancel(batch)
        await sending(a)
        await sending(b)
        await assertPayloads([a, b], question: nil)
        XCTAssertNotNil(store.drafts.draft(key: a.id))
        await accepted(a)
        await sending(b)
        XCTAssertEqual(store.sentTick, 0)
        XCTAssertNil(store.receipt)
        await assertPayloads([a, b], question: nil)
        await accepted(b)
        await sending(q)
        await assertPayloads([a, b], question: q)
        XCTAssertNil(store.receipt)
        XCTAssertEqual(store.sentTick, 0)
        await cancelAck(q)
        let pass = try await result(task)
        XCTAssertFalse(pass.blockedBeforeStart)
        XCTAssertEqual(pass.failures, [])
        XCTAssertNil(pass.survivors)
        XCTAssertEqual(store.receipt?.from, b.id)
        XCTAssertEqual(store.receipt?.outcome, .cancelled)
        XCTAssertEqual(store.receipt?.summary, q.summary)
        XCTAssertEqual(store.sentTick, 1)
        for item in [a, b, q] {
            XCTAssertNil(store.drafts.draft(key: item.id))
            XCTAssertFalse(store.hasDraft(for: item))
        }
        XCTAssertFalse(FileManager.default.fileExists(atPath: file.path))
        XCTAssertFalse(store.hasTodoDraft(for: q.id))
        XCTAssertNil(form(q).directive)
    }

    func testLaterNotesKeepTheirDraftsAndUnreadMarksWhenTheQuestionPageCancels() async throws {
        let a = note(1), q = questionCard(), last = note(12)
        var late = note(11)
        late.unread = true
        await open([q, last, a, late])
        form(late).setText("Keep this reply", question: 0)
        form(late).flush()
        for member in store.noteVisit!.members { await store.opened(member) }
        let batch = capture(.cancel)
        let summary = store.discardSummary(for: batch)
        XCTAssertEqual(summary.noteCount, 1)
        XCTAssertEqual(summary.questionCount, 1)
        XCTAssertNil(summary.counts[.noteReplies])
        let task = cancel(batch)
        await sending(a)
        await accepted(a)
        await sending(q)
        await cancelAck(q)
        let pass = try await result(task)
        XCTAssertNil(pass.survivors)
        await assertPayloads([a], question: q)
        XCTAssertEqual(store.receipt?.outcome, .cancelled)
        XCTAssertEqual(store.requestPages(store.state.inbox).rowByMemberID[last.id]?.members, [late, last])
        let seen = await backend.seen
        XCTAssertEqual(seen, [a.requestId])
        XCTAssertEqual(store.item(id: late.id)?.unread, true)
        XCTAssertEqual(store.drafts.draft(key: late.id)?.answers[0].text, "Keep this reply")
    }

    func testCancelContinuesAfterFailedNoteAndLeavesNewArrival() async throws {
        let a = note(1), b = note(2), q = questionCard(), late = note(11)
        await open([q, b, a])
        form(a).setText("survivor", question: 0)
        form(a).flush()
        await backend.failSubmission(id: a.id, reason: "needsWake")
        let task = cancel(capture(.cancel))
        await sending(b)
        await snapshot(store.state.inbox + [late])
        await accepted(b)
        await sending(q)
        await cancelAck(q)
        let pass = try await result(task)
        XCTAssertEqual(pass.failures, [.init(id: a.id, reason: "needsWake")])
        XCTAssertEqual(pass.survivors?.ids, [a.id])
        XCTAssertEqual(form(a).answers[0].text, "survivor")
        XCTAssertEqual(store.drafts.draft(key: a.id)?.answers[0].text, "survivor")
        XCTAssertEqual(store.item(id: a.id)?.noteReplyRejection, .needsWake)
        XCTAssertEqual(store.noteVisit?.members.map(\.id), [a.id])
        XCTAssertEqual(store.requestPages(store.state.inbox).rowByMemberID[late.id]?.members, [late])
        XCTAssertEqual(store.item(id: late.id)?.state, .pending)
        XCTAssertEqual(store.sentTick, 1)
        XCTAssertNil(store.receipt)
        XCTAssertNil(store.endedNotice(for: q.id))
        await assertPayloads([a, b], question: q)
        store.inboxPath = []
        XCTAssertEqual(store.requestPages(store.state.inbox).rowByMemberID[a.id]?.members.map(\.id), [a.id, late.id])
    }

    func testDiscardSummaryCountsFrozenContentWithoutChangingFormsOrDrafts() async throws {
        let a = note(1), b = note(2), q = questionCard([question("First", "A", "B"), question("Next", "X", "Y")])
        let other = groupNote("unrelated", macId: mac, agentKey: "codex:other")
        await open([other, q, a, b])
        form(other).setText("another page's draft", question: 0)
        store.openFromList(q.id)
        store.markVisitNotesSeen([a.id, b.id])
        let af = form(a), bf = form(b), qf = form(q)
        let empty = store.discardSummary(for: capture(.cancel))
        XCTAssertEqual(empty.questionCount, 1)
        XCTAssertEqual(empty.noteCount, 2)
        XCTAssertEqual(empty.counts, [:])
        qf.directive = .init(kind: .away, note: " \n ")
        XCTAssertFalse(qf.hasContent)
        XCTAssertEqual(store.discardSummary(for: capture(.cancel)).counts, [.armedInstruction: 1])
        af.setText("first", question: 0)
        bf.setText(" ", question: 0)
        qf.setText("a", question: 0)
        qf.setText(" \n ", question: 1)
        qf.toggle(question: 0, option: 1)
        qf.toggle(question: 1, option: 0)
        qf.setTodoIds(["t1", "t2"])
        qf.directive = .init(kind: .away, note: "tomorrow")
        _ = try af.addAttachment(name: "pic.png", mime: "image/png", data: Data([0]), isImage: true, question: 0)
        _ = try qf.addAttachment(name: "q.txt", mime: "text/plain", data: Data([1]), isImage: false, question: 1)
        _ = try bf.addAttachment(name: "b.txt", mime: "text/plain", data: Data([2]), isImage: false, question: 0)
        for f in [af, bf, qf] {
            _ = try XCTUnwrap(f.addAnnotation(start: 0, end: 1, quote: "x", note: f.key))
            f.flush()
        }
        store.todoPicker(for: q)!.addText = "unsubmitted"
        store.reportRequestError("prior", for: q.id)
        let items = [a, b, q]
        let drafts = items.map { store.drafts.draft(key: $0.id) }
        let answers = [af, bf, qf].map(\.answers), annotations = [af, bf, qf].map(\.annotations)
        let errors = store.requestErrors, inbox = store.state.inbox
        let batch = capture(.cancel)
        let summary = store.discardSummary(for: batch)
        XCTAssertEqual(summary.counts, [.noteReplies: 1, .choices: 2, .answerText: 1, .images: 1, .files: 2,
                                       .savedAnnotations: 3, .selectedTodos: 2,
                                       .armedInstruction: 1, .instructionNote: 1, .addTodoDraft: 1])
        XCTAssertEqual(summary.questionCount, 1)
        XCTAssertEqual(summary.noteCount, 2)
        XCTAssertEqual(items.map { store.drafts.draft(key: $0.id) }, drafts)
        XCTAssertEqual([af, bf, qf].map(\.answers), answers)
        XCTAssertEqual([af, bf, qf].map(\.annotations), annotations)
        XCTAssertEqual(qf.directive, .init(kind: .away, note: "tomorrow"))
        XCTAssertEqual(qf.todoIds, ["t1", "t2"])
        XCTAssertEqual(store.todoPicker(for: q)?.addText, "unsubmitted")
        XCTAssertEqual(store.requestErrors, errors)
        XCTAssertEqual(store.state.inbox, inbox)
        await assertNothingSent()
        bf.clearReply()
        qf.directive = nil
        await snapshot(inbox + [note(3)])
        XCTAssertEqual(store.discardSummary(for: batch), summary)
        let barrier = await backend.finishEvent(a, .expired)
        await eventually { self.store.consumed[barrier] != nil }
        let live = store.discardSummary(for: batch)
        XCTAssertEqual(live.noteCount, 1)
        XCTAssertEqual(live.questionCount, 1)
        XCTAssertNil(live.counts[.images])
        XCTAssertNil(live.counts[.noteReplies])
        XCTAssertEqual(summary.noteCount, 2)
        let endedQuestion = await backend.finishEvent(q, .expired)
        await eventually { self.store.consumed[endedQuestion] != nil }
        let onlyNote = store.discardSummary(for: batch)
        XCTAssertEqual(onlyNote.questionCount, 0)
        XCTAssertEqual(onlyNote.counts, [.files: 1, .savedAnnotations: 1])
    }

    func testConfirmedProjectDraftsEndWithTheirCardAndALateDraftSurvives() async throws {
        let a = note(1), b = note(2), q = questionCard(), late = note(11)
        let other = pageQuestion("other", at: 20, macId: mac)
        await open([q, other, a, b], hold: false)
        store.bindProjectPicker(for: q.id)
        let saved = try XCTUnwrap(store.projectPicker(for: q.id))
        await saved.load()
        saved.beginAdd()
        saved.addText = "Saved separately"
        saved.addFocusChanged(false)
        store.leaveProjectPicker(for: q.id)
        store.openFromList(a.id)
        store.bindProjectPicker(for: a.id)
        let writer = try XCTUnwrap(store.projectPicker(for: a.id))
        await writer.load()
        writer.beginAdd()
        writer.addText = "Started on the second note"
        await backend.simulateFinishedElsewhere(requestId: other.requestId)
        await eventually { self.store.noteVisit?.members.map(\.id) == [a.id, b.id, q.id] }
        await backend.simulateFinishedElsewhere(requestId: b.requestId)
        await eventually { self.store.noteVisit?.members.map(\.id) == [a.id, q.id] }
        store.markVisitNotesSeen([a.id])
        store.bindProjectPicker(for: a.id)
        let batch = capture(.cancel)
        XCTAssertEqual(store.discardSummary(for: batch).counts[.addTodoDraft], 2)
        await snapshot(store.state.inbox + [late])
        form(late).setText("Outside confirmation", question: 0)
        await backend.failSubmission(id: q.id, reason: "timeout")
        let first = await store.cancelPage(batch)
        XCTAssertEqual(writer.addText, "Started on the second note")
        XCTAssertEqual(saved.addText, "Saved separately")
        let retry = try XCTUnwrap(first.survivors)
        XCTAssertEqual(retry.ids, [q.id])
        _ = await store.cancelPage(retry)
        store.bindProjectPicker(for: store.noteVisit!.id)
        XCTAssertTrue(store.projectDrafts(for: store.noteVisit!).isEmpty,
                      "The accepted card discards the two project drafts attributed to it at confirmation")
        XCTAssertEqual(store.todoPicker(for: late)?.addText, "", "The late note does not inherit the discarded draft")
        XCTAssertEqual(form(late).answers[0].text, "Outside confirmation")
        XCTAssertEqual(store.receipt?.outcome, .cancelled)
    }

    func testConfirmedRetryBecomesUnavailableWhenItsLastSurvivorEnds() async throws {
        let a = note(1), q = questionCard(), late = note(11)
        await open([a, q], hold: false)
        await backend.failSubmission(id: a.id, reason: "unavailable")
        let result = await store.cancelPage(capture(.cancel))
        let retry = try XCTUnwrap(result.survivors)
        await snapshot(store.state.inbox + [late])
        XCTAssertNotNil(store.cancellationRetry(retry))
        await backend.simulateFinishedElsewhere(requestId: a.requestId)
        await eventually { self.store.noteVisit?.terminalIDs.contains(a.id) == true }
        XCTAssertNil(store.cancellationRetry(retry), "A late note cannot keep a finished cancellation retry available")
        XCTAssertEqual(store.noteVisit?.members, [])
        XCTAssertEqual(store.requestPages(store.state.inbox).rowByMemberID[late.id]?.members, [late])
        XCTAssertNil(store.receipt)
    }

    func testCancellationRetryReleasesALiveSurvivorReclassifiedOntoTheSibling() async throws {
        var first = note(1), reclassified = note(2), q = questionCard()
        first.view!.sequence = 1
        reclassified.view!.sequence = 20
        await open([first, reclassified, q], hold: false)
        form(reclassified).setText("Still mine", question: 0)
        for member in [reclassified, q] { await backend.failSubmission(id: member.id, reason: "refused") }
        let pass = await store.cancelPage(capture(.cancel))
        let confirmed = try XCTUnwrap(pass.survivors)
        XCTAssertEqual(confirmed.ids, [reclassified.id, q.id])
        q = store.item(id: q.id)!
        q.view!.sequence = 10
        await snapshot([q, store.item(id: reclassified.id)!])
        XCTAssertEqual(store.noteVisit?.members.map(\.id), [q.id])
        let retry = try XCTUnwrap(store.cancellationRetry(confirmed))
        XCTAssertEqual(retry.ids, [q.id])
        let result = await store.cancelPage(retry)
        XCTAssertNil(result.survivors)
        await assertNoteBatches([[first.requestId, reclassified.requestId]])
        await assertSent([q.requestId, q.requestId])
        XCTAssertEqual(store.receipt?.outcome, .cancelled)
        XCTAssertEqual(form(reclassified).answers[0].text, "Still mine")
    }

    func testRetryIsScopedToConfirmedSurvivors() async throws {
        let a = note(1), b = note(2), q = questionCard(), arrival = note(11)
        for questionFails in [false, true] {
            await open([a, b, q], hold: false)
            let batch = capture(.cancel)
            let failed = questionFails ? [q] : [a, b]
            for item in failed { await backend.failSubmission(id: item.id, reason: "refused") }
            let pass = await store.cancelPage(batch)
            let retry = try XCTUnwrap(pass.survivors)
            XCTAssertEqual(retry.ids, failed.map(\.id))
            XCTAssertEqual(retry.visitID, batch.visitID)
            XCTAssertEqual(retry.epoch, batch.epoch)
            XCTAssertEqual(retry.intent, .cancel)
            XCTAssertEqual(pass.failures, failed.map { .init(id: $0.id, reason: "refused") })
            XCTAssertNil(store.receipt)
            if !questionFails {
                await backend.simulateFinishedElsewhere(requestId: b.requestId)
                await eventually { self.store.noteVisit?.terminalIDs.contains(b.id) == true }
            }
            await snapshot(store.state.inbox + [arrival])
            let final = await store.cancelPage(retry)
            XCTAssertFalse(final.blockedBeforeStart)
            XCTAssertEqual(final.failures, [])
            XCTAssertNil(final.survivors)
            await assertNoteBatches([["n1", "n2"]])
            await assertSent(["q", questionFails ? "q" : "n1"])
            XCTAssertEqual(store.noteVisit?.members, [])
            XCTAssertEqual(store.item(id: arrival.id), arrival)
            XCTAssertEqual(store.receipt?.outcome, .cancelled)
        }
    }

    func testExternalQuestionFinishLeavesTheNotesToBeAcknowledged() async throws {
        let a = note(1), b = note(2), q = questionCard()
        for when in ["confirmation", "first note", "question"] {
            await open([q, a, b])
            let batch = capture(.cancel)
            func elsewhere() async {
                await backend.simulateFinishedElsewhere(requestId: q.requestId, by: "Desktop")
                await eventually { self.store.noteVisit?.terminalIDs.contains(q.id) == true }
            }
            if when == "confirmation" { await elsewhere() }
            let task = cancel(batch)
            await sending(a)
            if when == "first note" { await elsewhere() }
            await accepted(a)
            await sending(b)
            await accepted(b)
            if when == "question" { await sending(q); await elsewhere() }
            let pass = try await result(task)
            XCTAssertNil(pass.survivors, when)
            XCTAssertEqual(pass.failures, [], when)
            await assertPayloads([a, b], question: when == "question" ? q : nil)
            XCTAssertNil(store.receipt, when)
            XCTAssertTrue(store.monitorsEndedNotice(q.id), when)
            XCTAssertEqual(store.endedNotice(for: q.id)?.by, "Desktop", when)
            XCTAssertEqual(store.sentTick, 1, when)
        }
    }

    func testCancelledReceiptUsesTheCapturedSummaryAndEpoch() async throws {
        let a = note(1), q = questionCard()
        let separate = groupNote("other", macId: mac, agentKey: "codex:other")
        for navigation in ["stay", "away", "return"] {
            await open([a, q, separate])
            let batch = capture(.cancel)
            var changed = q
            changed.summary.preview = "Changed since confirmation"
            await snapshot([a, changed, separate])
            let task = cancel(batch)
            await sending(a)
            if navigation != "stay" { store.openFromList(separate.id) }
            if navigation == "return" { store.openFromList(a.id) }
            await accepted(a)
            await sending(q)
            await cancelAck(q)
            let pass = try await result(task)
            XCTAssertNil(pass.survivors)
            if navigation == "stay" {
                XCTAssertEqual(store.receipt?.summary, q.summary)
                XCTAssertEqual(store.receipt?.outcome, .cancelled)
                XCTAssertEqual(store.receipt?.from, a.id)
            } else {
                XCTAssertNil(store.receipt, navigation)
                XCTAssertFalse(store.monitorsEndedNotice(a.id), navigation)
            }
        }
    }

    func testLateConfirmationArrivalAndBackgroundPausePreserveTheUnstartedSuffix() async throws {
        let prefix = firstChunk, b = note(2), q = questionCard(), late = note(11)
        let a = prefix[0]
        await open(prefix + [b, q])
        let batch = capture(.cancel)
        await snapshot(prefix + [b, q, late])
        let task = cancel(batch)
        await sending(a)
        await store.setForeground(false)
        await store.setForeground(true)
        await eventually { self.store.state.foreground }
        try await acceptChunk(prefix)
        let first = try await result(task)
        XCTAssertFalse(first.blockedBeforeStart)
        XCTAssertEqual(first.failures, [])
        let retry = try XCTUnwrap(first.survivors)
        XCTAssertEqual(retry.ids, [b.id, q.id])
        await assertPayloads(prefix, question: nil)
        let next = cancel(retry)
        await sending(b)
        await accepted(b)
        await sending(q)
        await cancelAck(q)
        let completed = try await result(next)
        XCTAssertNil(completed.survivors)
        await assertNoteBatches([prefix.map(\.requestId)])
        await assertSent([b.requestId, q.requestId])
        XCTAssertEqual(store.noteVisit?.members, [])
        XCTAssertEqual(store.requestPages(store.state.inbox).rowByMemberID[late.id]?.members, [late])
        XCTAssertEqual(store.receipt?.outcome, .cancelled)
    }

    func testCancelPreflightChecksEveryReadyMemberBeforeEffects() async throws {
        let a = note(1), b = note(2), q = questionCard()
        for condition in ["envelope", "form sending", "preparing", "upload", "offline", "background", "temporarily removed", "snapshot gap"] {
            await open([a, b, q], hold: false)
            let batch = capture(.cancel)
            switch condition {
            case "envelope":
                var sending = b
                sending.state = .sending(clientMsgId: "old", since: b.receivedAt)
                await snapshot([a, sending, q])
            case "form sending": form(b).isSending = true
            case "preparing": form(q).setAttachmentPreparation(UUID(), active: true)
            case "upload": form(b).uploadProgress = 0.5
            case "offline":
                await backend.setLink(.macOffline, for: mac)
                await eventually { self.store.state.requestConnection(macId: self.mac) == .macOffline }
            case "background":
                await store.setForeground(false)
                await eventually { !self.store.state.foreground }
            case "temporarily removed":
                await backend.setLink(.macOffline, for: mac)
                await backend.removeRequestForNow(macId: mac, requestId: b.requestId)
                await eventually { self.store.state.removedForNowIds.contains(b.id) }
            default: await snapshot([a, q])
            }
            XCTAssertEqual(store.pageCancelBlock(batch), .paused, condition)
            let pass = await store.cancelPage(batch)
            XCTAssertTrue(pass.blockedBeforeStart, condition)
            XCTAssertEqual(pass.failures, [], condition)
            XCTAssertEqual(pass.survivors?.ids, batch.ids, condition)
            await assertNothingSent()
        }
    }

    func testCancelIgnoresStrictCompletenessReadingPositionAndWake() async throws {
        var a = note(1)
        a.view!.ask!.replyMode = "wake"
        let q = questionCard([question("First", "A"), question("Last", "B")], strict: true)
        await open([q, a], hold: false)
        form(a).setText("do not wake", question: 0)
        XCTAssertFalse(form(q).hasReachedEnd)
        XCTAssertFalse(form(q).canSend)
        XCTAssertEqual(store.pageSendBlock(capture()), .paused)
        let batch = capture(.cancel)
        XCTAssertNil(store.pageCancelBlock(batch))
        let pass = await store.cancelPage(batch)
        XCTAssertNil(pass.survivors)
        await assertPayloads([a], question: q)
    }

    func testLinkDropsMidPassRecordsEachRemainingFailure() async throws {
        let prefix = firstChunk, b = note(2), c = note(3), q = questionCard()
        let a = prefix[0]
        for published in [true, false] {
            await open(prefix + [b, c, q])
            form(c).setText("keep", question: 0)
            store.describeError = { _ in "Localized offline" }
            let task = cancel(capture(.cancel))
            await sending(a)
            if published {
                await backend.setLink(.macOffline, for: mac)
                await eventually { self.store.state.requestConnection(macId: self.mac) == .macOffline }
            } else {
                await backend.setUnreachable([mac])
            }
            try await acceptChunk(prefix)
            let pass = try await result(task)
            XCTAssertFalse(pass.blockedBeforeStart)
            XCTAssertEqual(pass.failures, [b, c, q].map { .init(id: $0.id, reason: BackendError.macOffline.localizedDescription) })
            XCTAssertEqual(pass.survivors?.ids, [b.id, c.id, q.id])
            XCTAssertEqual(form(c).answers[0].text, "keep")
            if !published { XCTAssertEqual(store.requestErrors[a.id], "Localized offline") }
            await assertPayloads(prefix, question: nil)
            XCTAssertNil(store.receipt)
        }
    }

    func testCancelReservationRefusesConflictingPageAndDirectActions() async throws {
        let a = note(1), b = note(2), q = questionCard()
        await open([a, b, q])
        await backend.setFailNextSubmission(true)
        form(b).setText("failed reply", question: 0)
        try await store.send(form(b), item: b, noteAction: .interject)
        await eventually { if case .failed = self.store.item(id: b.id)?.state { true } else { false } }
        let failed = try XCTUnwrap(store.item(id: b.id))
        form(q).setText("ordinary answer", question: 0)
        let batch = capture(.cancel), answer = capture()
        let task = cancel(batch)
        await sending(a)
        XCTAssertEqual(store.pageCancelBlock(batch), .paused)
        let duplicate = await store.cancelPage(batch)
        XCTAssertTrue(duplicate.blockedBeforeStart)
        let duplicateSend = await store.sendPage(answer)
        XCTAssertEqual(duplicateSend, .paused)
        try await store.retry(failed)
        await store.discardFailure(failed)
        try await store.send(form(b), item: b, noteAction: .interject)
        try await store.cancel(b)
        await sending(b)
        XCTAssertEqual(store.item(id: b.id)?.state.submissionId, store.item(id: a.id)?.state.submissionId)
        await assertNoteBatches([["n1", "n2"]])
        await assertSent(["n2"])
        await accepted(a)
        await sending(b)
        await accepted(b)
        await sending(q)
        await cancelAck(q)
        _ = try await result(task)
    }

    func testCancelUsesFreshReceivedAndCancelEnvelopesAfterFailedReplies() async throws {
        let a = note(1), q = questionCard()
        await open([q])
        form(q).setText("old answer", question: 0)
        await backend.setFailNextSubmission(true)
        try await store.send(form(q), item: q)
        await eventually { if case .failed = self.store.item(id: q.id)?.state { true } else { false } }
        await snapshot(store.state.inbox + [a])
        form(a).setText("discard this interjection", question: 0)
        await backend.setFailNextSubmission(true)
        try await store.send(form(a), item: a, noteAction: .interject)
        await eventually { if case .failed = self.store.item(id: a.id)?.state { true } else { false } }
        let task = cancel(capture(.cancel))
        await sending(a)
        await accepted(a)
        await sending(q)
        await cancelAck(q)
        _ = try await result(task)
        let wire = await backend.submissions
        XCTAssertEqual(wire.map(\.requestId), ["q", "n1", "n1", "q"])
        XCTAssertEqual(wire.map(\.action), ["send", "send", "send", "cancel"])
        XCTAssertEqual(wire.map(\.answers), [[AnswerItem(q: 0, text: "old answer")],
                                             [AnswerItem(q: 0, text: "discard this interjection")],
                                             [AnswerItem(q: 0, sel: [0])], []])
    }

    func testDirectMixedCancelRunsThePageWhileSingletonUsesItsOwnEnvelope() async throws {
        let a = note(1), q = questionCard()
        for mixed in [false, true] {
            await open(mixed ? [a, q] : [q])
            let task = Task { try await store.cancel(q) }
            if mixed {
                await sending(a)
                await assertPayloads([a], question: nil)
                await accepted(a)
            }
            await sending(q)
            await assertPayloads(mixed ? [a] : [], question: q)
            await cancelAck(q)
            try await task.value
            await eventually { self.store.receipt?.outcome == .cancelled }
            XCTAssertEqual(store.receipt?.from, mixed ? a.id : q.id)
        }
    }

    func testFailedCancelRetryTouchesOnlyItsEnvelopeIncludingOnAFreshStore() async throws {
        let a = note(1), q = questionCard()
        for relaunch in [false, true] {
            if relaunch {
                // The original store submits through the singleton API. Only the relaunched store
                // subscribes to this backend's single-consumer snapshot and event streams.
                backend = MockBackend(scenario: .notesPage, latency: 0)
                await backend.holdNoteAcknowledgements()
                await backend.replaceInboxForTest([q])
                let drafts = MemoryDraftStore()
                store = AppStore(backend: backend, drafts: drafts)
                await backend.setFailNextSubmission(true)
                try await store.cancel(q)
                form(a).setText("retain across launch", question: 0)
                form(a).flush()
                let items = await backend.state.inbox + [a]
                await backend.replaceInboxForTest(items)
                store = AppStore(backend: backend, drafts: drafts)
                await store.start()
                await eventually { self.store.state.inbox == items }
                store.openFromList(q.id)
            } else {
                await open([q])
                await backend.setFailNextSubmission(true)
                try await store.cancel(q)
                await eventually { if case .failed = self.store.item(id: q.id)?.state { true } else { false } }
                await snapshot(store.state.inbox + [a])
                form(a).setText("retain across launch", question: 0)
            }
            let failed = try XCTUnwrap(store.item(id: q.id))
            guard case .failed(let id, "timeout") = failed.state else { return XCTFail("expected failed cancel") }
            XCTAssertEqual(failed.submissionAction, "cancel")
            XCTAssertEqual(store.noteVisit?.notes.map(\.id), [a.id])
            XCTAssertEqual(form(a).answers[0].text, "retain across launch")
            let enqueued = expectation(description: "retry returns after enqueueing the failed cancel")
            Task {
                do { try await store.retry(failed) } catch { XCTFail(error.localizedDescription) }
                enqueued.fulfill()
            }
            await fulfillment(of: [enqueued], timeout: 2)
            await sending(q)
            await assertPayloads([], question: q)
            if case .sending(let actual, _) = store.item(id: q.id)?.state { XCTAssertEqual(actual, id) }
            else { XCTFail("the original cancel envelope must be active") }
            await cancelAck(q)
            XCTAssertEqual(store.item(id: a.id)?.state, .pending)
            XCTAssertEqual(form(a).answers[0].text, "retain across launch")
        }
    }

    func testNotesOnlyRetryReportsWakeRefusalThenShowsTheCancelledQuestionReceipt() async throws {
        let a = note(1), q = questionCard()
        await open([a, q], hold: false)
        await backend.failSubmission(id: a.id, reason: "unavailable")
        let first = await store.cancelPage(capture(.cancel))
        let notes = try XCTUnwrap(first.survivors)
        await backend.failSubmission(id: a.id, reason: "needsWake")
        let second = await store.cancelPage(notes)
        XCTAssertEqual(second.failures, [.init(id: a.id, reason: "needsWake")])
        let final = await store.cancelPage(try XCTUnwrap(second.survivors))
        XCTAssertNil(final.survivors)
        XCTAssertEqual(store.receipt?.from, a.id)
        XCTAssertEqual(store.receipt?.outcome, .cancelled)
        XCTAssertEqual(store.receipt?.summary, q.summary)
        XCTAssertNil(store.endedNotice(for: a.id))
        XCTAssertEqual(store.sentTick, 2)
    }

    func testCancelRetrySettlesOnlyTheOriginalLocallyCancelledQuestion() async throws {
        let a = note(1), b = note(2), q = questionCard(), late = note(11)
        let other = groupNote("other", macId: mac, agentKey: "codex:other")
        for scenario in ["accepted", "older answer", "named cancel", "expired", "unsubmitted", "return", "late", "older hydration"] {
            await open([q, other])
            if scenario == "unsubmitted" || scenario == "older answer" {
                await backend.setFailNextSubmission(true)
                if scenario == "unsubmitted" {
                    try await store.cancel(q)
                } else {
                    form(q).setText("An earlier answer", question: 0)
                    try await store.send(form(q), item: q)
                }
                await eventually { if case .failed = self.store.item(id: q.id)?.state { true } else { false } }
            }
            store.openFromList(other.id)
            await snapshot([a, b] + store.state.inbox)
            store.openFromList(a.id)
            store.markVisitNotesSeen([a.id, b.id])
            let batch = capture(.cancel)
            XCTAssertEqual(batch.visitID, a.id)
            var edited = try XCTUnwrap(store.item(id: q.id))
            edited.summary.preview = "A later revision"
            await snapshot([a, b, edited, other])
            await backend.failSubmission(id: a.id, reason: "timeout")
            let first = cancel(batch)
            await sending(b)
            if scenario == "older hydration" { await snapshot(store.state.inbox + [note(3)]) }
            if scenario == "unsubmitted" { await cancelAck(q) }
            await accepted(b)
            if scenario != "unsubmitted" {
                await sending(q)
                switch scenario {
                case "older answer": await accepted(q)
                case "named cancel": await backend.simulateFinished(requestId: q.requestId, macId: mac, outcome: .cancelled, by: "Mac")
                case "expired": await backend.simulateFinished(requestId: q.requestId, macId: mac, outcome: .expired)
                default: await cancelAck(q)
                }
            }
            let partial = try await result(first)
            let retry = try XCTUnwrap(partial.survivors)
            XCTAssertEqual(retry.ids, [a.id], scenario)
            XCTAssertNil(store.receipt, scenario)
            if scenario == "return" {
                store.openFromList(other.id)
                store.openFromList(a.id)
                XCTAssertEqual(store.noteVisit?.id, retry.visitID)
                XCTAssertFalse(store.isCurrentPage(retry), "Returning to the same ID starts a different visit")
            }
            if scenario == "late" { await snapshot(store.state.inbox + [late]) }
            let last = cancel(retry)
            await sending(a)
            await accepted(a)
            let final = try await result(last)
            XCTAssertNil(final.survivors, scenario)
            if scenario == "accepted" || scenario == "late" {
                XCTAssertEqual(store.receipt?.summary, q.summary, "The accepted question keeps its confirmation-time summary")
                XCTAssertEqual(store.receipt?.outcome, .cancelled)
                XCTAssertEqual(store.receipt?.from, a.id)
                XCTAssertEqual(store.sentTick, 2, "The partial pass and its retry each tick once")
            } else {
                XCTAssertNil(store.receipt, "No Cancelled receipt for " + scenario)
            }
        }
    }

    func testQuestionOnlySurvivorKeepsItsDraftUntilTheFreshCancelIsAccepted() async throws {
        let a = note(1), q = questionCard()
        await open([a, q], hold: false)
        form(q).setText("retain after timeout", question: 0)
        form(q).flush()
        await backend.failSubmission(id: q.id, reason: "refused")
        let first = await store.cancelPage(capture(.cancel))
        let retry = try XCTUnwrap(first.survivors)
        XCTAssertEqual(retry.ids, [q.id])
        XCTAssertEqual(first.failures, [.init(id: q.id, reason: "refused")])
        XCTAssertEqual(store.drafts.draft(key: q.id)?.answers[0].text, "retain after timeout")
        XCTAssertNil(store.receipt)
        XCTAssertEqual(store.sentTick, 1)
        let second = await store.cancelPage(retry)
        XCTAssertNil(second.survivors)
        XCTAssertEqual(store.receipt?.from, a.id)
        XCTAssertEqual(store.receipt?.outcome, .cancelled)
        XCTAssertEqual(store.receipt?.summary, q.summary)
        XCTAssertNil(store.drafts.draft(key: q.id))
        XCTAssertEqual(store.sentTick, 2)
        await assertSent(["n1", "q", "q"])
    }

    func testAgentCancellingTheQuestionDuringOurSubmitKeepsTheEndedStrip() async throws {
        let a = note(1), q = questionCard()
        await open([a, q])
        let task = cancel(capture(.cancel))
        await sending(a)
        await accepted(a)
        await sending(q)
        await backend.simulateFinished(requestId: q.requestId, outcome: .cancelled, by: "Agent")
        let pass = try await result(task)
        XCTAssertNil(pass.survivors)
        XCTAssertNil(store.receipt)
        XCTAssertEqual(store.endedNotice(for: a.id)?.by, "Agent")
        XCTAssertEqual(store.sentTick, 1)
    }

    func testUnknownRequestDuringCancelNeedsTerminalEvidenceAndStillAttemptsTheSuffix() async throws {
        let seeded = try XCTUnwrap(MockData.history(now: Date()).first { $0.macId == mac })
        for known in [false, true] {
            let a = groupNote(known ? seeded.request.id : "missing", at: 1, macId: mac)
            let b = note(2), q = questionCard()
            await open([a, b, q], hold: false)
            let batch = capture(.cancel)
            await backend.removeWithoutPublishing(a)
            let pass = await store.cancelPage(batch)
            XCTAssertEqual(pass.failures, known ? [] : [.init(id: a.id, reason: BackendError.unknownRequest.localizedDescription)])
            XCTAssertEqual(pass.survivors?.ids, known ? nil : [a.id])
            await assertPayloads([b], question: q, batchRemainder: true)
            XCTAssertEqual(store.receipt?.outcome, known ? .cancelled : nil)
        }
    }

    func testUnconfirmedFailurePreventsSettlementEvenWhenTheSnapshotIsEmpty() async throws {
        let a = note(1), q = questionCard()
        await open([q, a])
        await backend.failSubmission(id: a.id, reason: "unavailable")
        let task = cancel(capture(.cancel))
        await sending(q)
        await snapshot([])
        let barrier = await backend.finishEvent(q, .cancelled)
        await eventually { self.store.consumed[barrier] != nil }
        let pass = try await result(task)
        XCTAssertEqual(pass.survivors?.ids, [a.id])
        XCTAssertEqual(pass.failures, [.init(id: a.id, reason: "unavailable")])
        XCTAssertNil(store.receipt)
        XCTAssertNil(store.endedNotice(for: q.id))
        XCTAssertFalse(store.monitorsEndedNotice(q.id))
    }

    func testEarlierAnswerWinningDuringCancelCannotProduceACancelledReceipt() async throws {
        let a = note(1), q = questionCard()
        await open([q])
        form(q).setText("older answer", question: 0)
        await backend.setFailNextSubmission(true)
        try await store.send(form(q), item: q)
        await eventually { if case .failed = self.store.item(id: q.id)?.state { true } else { false } }
        await snapshot(store.state.inbox + [a])
        store.markVisitNotesSeen([a.id])
        let task = cancel(capture(.cancel))
        await sending(a)
        await accepted(a)
        await sending(q)
        await accepted(q)
        let pass = try await result(task)
        XCTAssertNil(pass.survivors)
        XCTAssertNil(store.receipt)
        XCTAssertEqual(store.endedNotice(for: q.id)?.outcome, .answered)
        XCTAssertEqual(store.sentTick, 1)
    }

    func testCancelledQuestionEventBeforeSubmitReturnsWaitsForTheEnqueue() async throws {
        let a = note(1), q = questionCard()
        await open([a, q])
        let entered = expectation(description: "cancel reached the backend")
        let (release, gate) = AsyncStream<Void>.makeStream()
        await backend.beforePageSendingSnapshot { item in
            if item.id == q.id {
                entered.fulfill()
                for await _ in release {}
            }
        }
        let task = cancel(capture(.cancel))
        await sending(a)
        await accepted(a)
        await fulfillment(of: [entered], timeout: 2)
        let barrier = await backend.finishEvent(q, .cancelled)
        await eventually { self.store.consumed[barrier] != nil }
        XCTAssertNil(store.receipt)
        XCTAssertEqual(store.item(id: q.id)?.state, .pending)
        gate.finish()
        let pass = try await result(task)
        XCTAssertNil(pass.survivors)
        XCTAssertEqual(store.receipt?.outcome, .cancelled)
        XCTAssertEqual(store.sentTick, 1)
    }

    func testAnotherMixedPageCannotConfirmCancelWhileTheFirstOwnsTheReservation() async throws {
        let a = note(1), q = questionCard()
        let b = groupNote("other", macId: mac, agentKey: "codex:other")
        let r = pageQuestion("other-question", at: 3, macId: mac, agentKey: "codex:other")
        await open([a, q, b, r])
        let task = cancel(capture(.cancel))
        await sending(a)
        store.openFromList(r.id)
        store.markVisitNotesSeen([b.id])
        let other = capture(.cancel)
        XCTAssertEqual(other.ids, [b.id, r.id])
        XCTAssertEqual(store.pageCancelBlock(other), .paused)
        await accepted(a)
        await sending(q)
        await cancelAck(q)
        _ = try await result(task)
        XCTAssertNil(store.pageCancelBlock(other))
        await assertPayloads([a], question: q)
    }

    func testMockExposesOnlyRetainedAnswerActionsAndRetriesCancelAsCancelled() async throws {
        let q = questionCard()
        await open([q], hold: false)
        await backend.failSubmission(id: q.id, reason: Wire.todoGone)
        try await store.send(form(q), item: q)
        await eventually { if case .failed = self.store.item(id: q.id)?.state { true } else { false } }
        XCTAssertNil(store.item(id: q.id)?.submissionAction)
        for discard in [true, false] {
            await backend.setFailNextSubmission(true)
            try await store.cancel(q)
            await eventually { self.store.item(id: q.id)?.submissionAction == "cancel" }
            let failed = try XCTUnwrap(store.item(id: q.id))
            if discard {
                await store.discardFailure(failed)
                await eventually { self.store.item(id: q.id)?.state == .pending }
                XCTAssertNil(store.item(id: q.id)?.submissionAction)
            } else {
                try await store.retry(failed)
                await eventually { self.store.item(id: q.id) == nil }
                let history = await backend.history()
                XCTAssertEqual(history.first?.outcome, .cancelled)
            }
        }
    }

    func testLaterMemberCannotClearTheLatestThrownErrorForThePageOpener() async throws {
        let a = note(1), b = note(2), q = questionCard()
        for opener in [b, q] {
            await open(opener.id == b.id ? [b, a, q] : [q, a, b], hold: false)
            store.reportRequestError("previous", for: opener.id)
            store.describeError = { _ in "Captured note disappeared" }
            let batch = capture(.cancel)
            await backend.removeWithoutPublishing(a)
            let pass = await store.cancelPage(batch)
            XCTAssertEqual(pass.failures, [.init(id: a.id, reason: BackendError.unknownRequest.localizedDescription)])
            XCTAssertEqual(store.requestErrors[opener.id], "Captured note disappeared")
            await assertPayloads([b], question: q, batchRemainder: true)
        }
    }

    func testOnlyAStartedCancelClearsThePriorPageErrorWhenItsOpenerHasEnded() async throws {
        let a = note(1), q = questionCard()
        await open([q, a])
        let batch = capture(.cancel)
        store.reportRequestError("old error", for: q.id)
        let barrier = await backend.finishEvent(q, .answeredElsewhere, by: "Desktop")
        await eventually { self.store.consumed[barrier] != nil }
        XCTAssertEqual(store.item(id: q.id)?.state, .pending)
        await backend.removeWithoutPublishing(q)
        form(a).isSending = true
        let blocked = await store.cancelPage(batch)
        XCTAssertTrue(blocked.blockedBeforeStart)
        XCTAssertEqual(store.requestErrors[q.id], "old error")
        form(a).isSending = false
        let task = cancel(batch)
        await sending(a)
        XCTAssertNil(store.requestErrors[q.id])
        await accepted(a)
        _ = try await result(task)
        XCTAssertEqual(store.endedNotice(for: q.id)?.by, "Desktop")
        XCTAssertNil(store.receipt)
    }
}
