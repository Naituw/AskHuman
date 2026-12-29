import XCTest
import AHProtocol
import AHStore
@testable import AHCore
@testable import AHMock

@MainActor
final class RequestPageBatchTests: ReadRequestPageTestCase {
    func testQuestionJoiningOnlyRefreshesCachedWakeNotesWithoutARejection() async throws {
        var wake = note(1), rejected = note(2)
        let ordinary = note(3), q = questionCard()
        wake.view!.ask!.replyMode = "wake"
        rejected.view!.ask!.replyMode = "wake"
        rejected.state = .failed(clientMsgId: "refused", reason: "needsWake")
        await open([wake, rejected, ordinary])
        form(wake).setText("Keep this reply", question: 0)
        XCTAssertNil(store.noteVisit?.wakeRefreshQuestionID(for: wake))

        await snapshot([wake, rejected, ordinary, q])
        let visit = try XCTUnwrap(store.noteVisit)
        XCTAssertEqual(visit.members.compactMap { visit.wakeRefreshQuestionID(for: $0) }, [q.id])
        XCTAssertEqual(visit.wakeRefreshQuestionID(for: wake), q.id)
        form(q).setText("Answer", question: 0)
        XCTAssertEqual(store.pageSendBlock(capture()), .stopped(id: wake.id, reason: "needsWake"))

        wake.view!.ask!.replyMode = "interject"
        await snapshot([wake, rejected, ordinary, q])
        XCTAssertNil(store.noteVisit?.wakeRefreshQuestionID(for: wake))
        XCTAssertEqual(store.item(id: rejected.id)?.noteReplyRejection, .needsWake)
        XCTAssertEqual(form(wake).answers[0].text, "Keep this reply")
        XCTAssertNil(store.pageSendBlock(capture()))
    }

    func testUnfinishedAddTodoProtectsANoteGroupFromReceiveAll() async throws {
        let a = note(1), b = note(2)
        await open([a, b])
        func row() throws -> RequestPageRow { try XCTUnwrap(store.requestPages(store.state.inbox).rowByMemberID[a.id]) }
        let original = try row()
        XCTAssertTrue(store.canReceiveAll(original))
        store.bindProjectPicker(for: a.id)
        let picker = try XCTUnwrap(store.projectPicker(for: a.id))
        picker.beginAdd()
        picker.addText = "Finish writing this todo"
        store.inboxPath = []

        let group = try row()
        XCTAssertTrue(group.hasDraft)
        XCTAssertFalse(store.canReceiveAll(group))
        let result = await store.receiveAll(original)
        XCTAssertEqual(result, .paused)
        XCTAssertEqual(picker.addText, "Finish writing this todo")
        await assertNothingSent()
    }

    func testArmedDirectiveAloneMarksTheQuestionRowAsADraft() async throws {
        let q = questionCard()
        await open([q])
        let composer = form(q)
        for directive in [AnswerDirectiveChoice.mute, .away] {
            composer.directive = directive
            XCTAssertTrue(store.hasDraft(for: q))
            XCTAssertTrue(try XCTUnwrap(store.requestPages([q]).rows.first).hasDraft)
        }
        composer.directive = nil
        XCTAssertFalse(store.hasDraft(for: q))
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
        await assertNoteBatches([[a.requestId, b.requestId]])
        await assertSent([])
        XCTAssertEqual(store.noteVisit?.members.map(\.id), [arrival.id])
        XCTAssertNil(store.receipt)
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
            await assertNothingSent()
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
        XCTAssertEqual(store.sentTick, 0)
        await accepted(q)
        await check(task, .finished)
        await assertNoteBatches([["n1", "n2"]])
        await assertSent(["q"])
        XCTAssertEqual(store.receipt?.from, b.id)
        XCTAssertEqual(store.receipt?.summary, q.summary)
        XCTAssertEqual(store.sentTick, 1)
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
        form(a).setText("First reply", question: 0)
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
            XCTAssertEqual(store.sentTick, 0)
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
            XCTAssertEqual(store.sentTick, 1)
            XCTAssertEqual(store.monitorsEndedNotice(a.id), end != "accepted")
        }
    }

    func testInboxSwipeStopsAfterThePrefixChunkIsAcknowledgedDuringASplit() async throws {
        let prefix = firstChunk, q = questionCard(), late = note(11), last = note(12)
        let first = prefix[0]
        var summary = q
        summary.view = nil
        await open(prefix + [summary, late, last])
        store.inboxPath = []
        let row = try XCTUnwrap(store.requestPages(store.state.inbox).rowByMemberID[first.id])
        let swipe = Task { await store.receiveAll(row) }
        await sending(first)
        await snapshot(store.state.inbox.map { $0.id == q.id ? q : $0 })
        try await acceptChunk(prefix)
        await check(swipe, .paused)
        await assertNoteBatches([prefix.map(\.requestId)])
        await assertSent([])
        XCTAssertEqual(store.requestPages(store.state.inbox).rowByMemberID[late.id]?.members, [late, last])
        XCTAssertEqual(store.item(id: q.id), q)
        XCTAssertNil(store.receipt)
    }

    func testQuestionCannotSendAReclassifiedNoteBeforeOrDuringItsUpload() async throws {
        for (duringUpload, leave) in [(false, false), (true, false), (true, true)] {
            var n = note(2), q = questionCard()
            n.view!.sequence = 20
            await open([q, n])
            let f = form(n)
            _ = try f.addAttachment(name: "draft.txt", mime: "text/plain", data: Data([1]), isImage: false, question: 0)
            form(q).setText("answer", question: 0)
            let batch = capture()
            let gate = await holdUploads()
            let task: Task<NotePageSendResult, Never>?
            if duringUpload {
                task = Task { await store.sendPage(batch) }
                await eventually { f.uploadProgress != nil }
            } else { task = nil }
            if leave { store.inboxPath = [] }
            q.view!.sequence = 10
            await snapshot([q, n])
            XCTAssertEqual(store.requestPages(store.state.inbox).rowByMemberID[q.id]?.members, [q])
            gate.finish()
            if let task { await check(task, .paused) }
            else { XCTAssertEqual(store.pageSendBlock(batch), .paused) }
            await assertNothingSent()
            XCTAssertEqual(f.answers[0].attachments.count, 1)
            XCTAssertEqual(store.item(id: n.id), n)
            XCTAssertNil(store.receipt)
        }
    }

    func testRetryAfterHydrationSubmitsOnlyTheFailedNotesCurrentQuestionPage() async throws {
        let first = note(1), q = questionCard()
        var late = note(11)
        late.unread = true
        var summary = q
        summary.view = nil
        await open([first, summary, late])
        form(first).setText("Retry on prefix", question: 0)
        await backend.setFailNextSubmission(true)
        try await store.send(form(first), item: first, noteAction: .interject)
        await eventually { if case .failed = self.store.item(id: first.id)?.state { true } else { false } }
        let failed = store.item(id: first.id)!
        await snapshot([failed, q, late])
        form(late).setText("Keep on suffix", question: 0)
        form(q).setText("answer", question: 0)
        store.openNoteSlot(first.id)
        XCTAssertFalse(store.canRetry(failed), "A failed card must not send the page while its reply is open")
        let blocked = try await store.captureRetry(failed)()
        XCTAssertEqual(blocked, .paused)
        await assertSent([first.requestId])
        store.collapseNoteSlot()
        XCTAssertTrue(store.canRetry(failed))
        let perform = store.captureRetry(failed)
        let task = Task { try await perform() }
        await sending(first)
        await accepted(first)
        await sending(q)
        await accepted(q)
        let result = try await task.value
        XCTAssertEqual(result, .finished)
        await assertSent([first.requestId, first.requestId, q.requestId])
        XCTAssertEqual(store.receipt?.summary, q.summary)
        XCTAssertEqual(store.item(id: late.id), late)
        XCTAssertEqual(form(late).answers[0].text, "Keep on suffix")
    }

    func testFailureOnTheReassignedOpenerIsReportedOnItsOwnRow() async throws {
        let first = note(1), q = questionCard(), late = note(11), last = note(12)
        var summary = q
        summary.view = nil
        await open([late, first, last, summary], hold: false)
        await snapshot([late, first, last, q])
        let side = try XCTUnwrap(store.requestPages(store.state.inbox).rowByMemberID[late.id])
        await backend.setUnreachable([mac])
        let result = await store.receiveAll(side)
        XCTAssertEqual(result, .stopped(id: late.id, reason: BackendError.macOffline.localizedDescription))
        XCTAssertEqual(store.banner?.subtitle, BackendError.macOffline.localizedDescription)
        XCTAssertNil(store.requestErrors[store.requestPageErrorOwner(for: late.id)], "The prefix detail has no error to present")
        XCTAssertNotNil(store.requestErrors[late.id])
        await assertNothingSent()
        XCTAssertEqual(store.noteVisit?.members, [first, q])
    }

    func testAutoAdvanceCanOpenTheLiveSiblingThatUsedToBeTheVisitsOpener() async {
        let first = note(1), q = questionCard(), late = note(11)
        var summary = q
        summary.view = nil
        await open([late, first, summary])
        await snapshot([late, q, first])
        XCTAssertEqual(store.noteVisit?.id, late.id)
        XCTAssertEqual(store.noteVisit?.members, [first, q])
        form(q).setText("answer", question: 0)
        store.advanceTiming = .immediate
        let epoch = store.requestNavigationEpoch
        let task = send()
        await sending(first)
        await accepted(first)
        await sending(q)
        await accepted(q)
        await check(task, .finished)
        await eventually("Auto-advance opens the surviving row") { self.store.noteVisit?.members == [late] }
        XCTAssertEqual(store.noteVisit?.id, late.id)
        XCTAssertEqual(store.requestNavigationEpoch, epoch + 1)
        await assertSent(["n1", "q"])
    }

    func testLaterNotesKeepTheirDraftsAndUnreadMarksWhenTheQuestionPageSends() async {
        let a = note(1), q = questionCard()
        var late = note(11)
        late.unread = true
        let last = note(12)
        await open([a, q, late])
        form(q).setText("answer", question: 0)
        form(late).setText("later", question: 0)
        form(late).flush()
        for member in store.noteVisit!.members { await store.opened(member) }
        let task = send()
        await sending(a)
        await snapshot(store.state.inbox + [last])
        await accepted(a)
        await sending(q)
        await accepted(q)
        await check(task, .finished)
        await assertSent(["n1", "q"])
        let seen = await backend.seen
        XCTAssertEqual(seen, [a.requestId])
        XCTAssertEqual(store.item(id: late.id)?.unread, true)
        XCTAssertEqual(store.noteVisit?.members, [])
        XCTAssertEqual(store.receipt?.summary, q.summary)
        XCTAssertEqual(store.requestPages(store.state.inbox).rows.map(\.members), [[late, last]])
        XCTAssertEqual(store.drafts.draft(key: late.id)?.answers[0].text, "later")
        let q2 = pageQuestion("q2", at: 13, macId: mac)
        store.openFromList(late.id)
        let editor = form(late)
        let position = RequestReadPosition(owner: late.id, anchor: late.id, distance: 6, fallback: 90)
        store.saveRequestReadPosition(position, for: late.id)
        await snapshot([late, last, q2])
        store.markVisitNotesSeen([last.id])
        XCTAssertEqual(store.noteVisit?.id, late.id)
        XCTAssertEqual(store.noteVisit?.members, [late, last, q2])
        XCTAssertTrue(form(late) === editor)
        XCTAssertEqual(editor.answers[0].text, "later")
        XCTAssertEqual(store.requestReadPosition(for: late.id), position)

        form(q2).toggle(question: 0, option: 0)
        let nextBatch = send()
        await sending(late)
        await assertSent(["n1", "q", "n11"])
        let reply = await backend.submissions.last?.answers
        XCTAssertEqual(reply, [AnswerItem(q: 0, text: "later")])
        await accepted(late)
        await sending(last)
        await accepted(last)
        await sending(q2)
        await assertSent(["n1", "q", "n11", "n12", "q2"])
        await accepted(q2)
        await check(nextBatch, .finished)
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
        XCTAssertEqual(store.sentTick, 1)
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
        XCTAssertFalse(store.monitorsEndedNotice(a.id))
        await check(task, .paused)
        XCTAssertEqual(store.sentTick, 1)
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
        store.markVisitNotesSeen([a.id])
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
        await assertNothingSent()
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
        form(a).setText("First reply", question: 0)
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
        await assertNothingSent()
    }

    func testBackgroundBeforeTapPausesWithoutSending() async {
        let a = note(1), q = questionCard()
        await open([a, q], hold: false)
        form(q).setText("answer", question: 0)
        await store.setForeground(false)
        await eventually { !self.store.state.foreground }
        let result = await store.sendPage(capture())
        XCTAssertEqual(result, .paused)
        await assertNothingSent()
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
        await assertNothingSent()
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
                await assertNothingSent()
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
        await assertNothingSent()
    }

    func testInboxSwipeOnTheOpenRowSettlesItsActualVisit() async throws {
        let a = note(1), b = note(2)
        await open([b, a], hold: false)
        let row = try XCTUnwrap(store.requestPages(store.state.inbox).rowByMemberID[a.id])
        let result = await store.receiveAll(row)
        XCTAssertEqual(result, .finished)
        await assertNoteBatches([["n1", "n2"]])
        await assertSent([])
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
        store.markVisitNotesSeen([a.id])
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
        store.markVisitNotesSeen([a.id])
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
        XCTAssertEqual(store.sentTick, 1)
    }

    func testQuestionBodyAnnotationAloneSendsAfterTheNoteReceipt() async throws {
        let n = note(1), q = questionCard()
        await open([n, q], hold: false)
        let f = form(q)
        let annotation = try XCTUnwrap(f.addAnnotation(start: 0, end: 1, quote: "q", note: "Why?"))
        XCTAssertEqual(f.answeredCount, 0)
        XCTAssertNil(store.pageSendBlock(capture()))

        try await store.send(f, item: q)
        let sent = await backend.submissions
        XCTAssertEqual(sent.map(\.requestId), ["n1", "q"])
        XCTAssertEqual(sent.map(\.answers), [[AnswerItem(q: 0, sel: [0])], []])
        XCTAssertEqual(sent.map(\.annotations), [[], [AnnotationItem(quote: annotation.quote, note: annotation.note)]])
    }

    func testOnlyTheQuestionsOwnBodyAnnotationEnablesSend() async throws {
        let n = note(1), q = questionCard()
        await open([n, q])
        _ = try XCTUnwrap(form(n).addAnnotation(start: 0, end: 1, quote: "n", note: "On the note"))
        XCTAssertEqual(store.pageSendBlock(capture()), .paused)
        let annotation = try XCTUnwrap(form(q).addAnnotation(start: 0, end: 1, quote: "q", note: "On the question"))
        XCTAssertNil(store.pageSendBlock(capture()))
        form(q).removeAnnotation(id: annotation.id)
        XCTAssertEqual(store.pageSendBlock(capture()), .paused)
    }

    func testQuestionAttachmentAnnotationAloneSendsAfterTheNoteReceipt() async throws {
        for (name, mime) in [("design.md", "text/markdown"), ("shot.png", "image/png"), ("page.html", "text/html")] {
            let n = note(1)
            var q = questionCard()
            q.view!.ask!.message.files = [AssetRef(assetId: "a", name: name, size: 100, mime: mime, isImage: mime == "image/png")]
            await open([n, q], hold: false)
            let f = form(q)
            let target = AttachmentAnnotationTarget.attachment(assetId: "a", name: name)
            switch mime {
            case "image/png":
                let mark = try XCTUnwrap(f.addImageMark(for: target, geometry: .pin(x: 0.5, y: 0.5)))
                XCTAssertNil(store.pageSendBlock(capture()))
                f.removeImageMark(for: target, number: mark.number)
                XCTAssertEqual(store.pageSendBlock(capture()), .paused)
                XCTAssertTrue(f.undoImageMark(for: target))
            case "text/html":
                let button = HtmlAnnotationKind.element(label: "Save", selector: "#save", htmlSnippet: "<button>Save</button>",
                                                        bbox: HtmlRect(x: 0, y: 0, w: 60, h: 32))
                XCTAssertNotNil(f.addHtmlAnnotation(for: target, payload: button, viewport: HtmlViewport(width: 390, height: 640)))
            default:
                XCTAssertTrue(f.addTextAttachmentAnnotation(assetId: "a", name: name, viewMode: .raw, quote: "Draft", note: "Why?"))
            }
            XCTAssertEqual(f.answeredCount, 0)
            XCTAssertNil(store.pageSendBlock(capture()), name)
            try await store.send(f, item: q)
            let sent = await backend.submissions
            XCTAssertEqual(sent.map(\.requestId), ["n1", "q"], name)
            XCTAssertEqual(sent.map(\.answers), [[AnswerItem(q: 0, sel: [0])], []], name)
            XCTAssertEqual(sent.map(\.attachmentAnnotations), [[], f.attachmentAnnotations], name)
        }
    }

    func testUnsupportedAttachmentAnnotationCannotSendAnEmptyQuestion() async {
        let q = questionCard()
        await open([note(1), q])
        XCTAssertTrue(form(q).addTextAttachmentAnnotation(assetId: "a", name: "plan.md", viewMode: .raw, quote: "Plan", note: "Why?"))
        await backend.setPageCapabilities(supported: false)
        await eventually { !self.store.allowsAttachmentAnnotations(q) }
        XCTAssertEqual(store.pageSendBlock(capture()), .paused)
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
            Row("empty", false), Row("spaces", false), Row("annotations", true),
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
            store.markVisitNotesSeen([a.id])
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
            XCTAssertEqual(store.sentTick, 1)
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
        store.markVisitNotesSeen([a.id])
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
        form(a).setText("First reply", question: 0)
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
        await assertNothingSent()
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
        await assertNothingSent()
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
        await assertNothingSent()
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

extension RequestPageBatchTests {
    func testQuestionTapFreezesSingletonOrMixedMembersBeforeItsTask() async throws {
        let a = note(1), late = note(2), q = questionCard()
        for mixed in [false, true] {
            let initial = mixed ? [a, q] : [q]
            await open(initial, hold: false)
            let f = form(q)
            f.setText("answer", question: 0)
            f.markSeen(0)
            let tapped = store.captureSend(f, item: q)
            await snapshot(initial + [late])
            form(late).setText("not submitted", question: 0)
            let result = try await tapped()
            await eventually { self.store.item(id: q.id) == nil }
            await assertSent(mixed ? [a.requestId, q.requestId] : [q.requestId])
            XCTAssertEqual(result, mixed ? .finished : nil)
            XCTAssertEqual(form(late).answers[0].text, "not submitted")
            XCTAssertNil(store.receipt)
        }
    }
}

extension RequestPageBatchTests {
    func testOnlyAnExpandedGroupedReplyWithContentTakesThePrimaryButton() async throws {
        let n = note(1), q = questionCard()
        await open([n])
        let reply = form(n)
        func mode(busy: Bool = false, ended: Bool = false) -> RequestPagePrimaryMode {
            store.primaryMode(for: store.noteVisit!, picker: nil, busy: busy, ended: ended)
        }

        reply.setText(" ", question: 0)
        XCTAssertEqual(mode(), .ordinary, "A single note sends directly")
        await snapshot([n, q])
        store.openNoteSlot(n.id)
        XCTAssertEqual(mode(), .finishReply, "An open reply needs no keyboard focus and preserves spaces")
        XCTAssertEqual(mode(busy: true), .ordinary)
        XCTAssertEqual(mode(ended: true), .ordinary)
        reply.setText("", question: 0)
        XCTAssertEqual(mode(), .ordinary)
        reply.replyHasMarkedText = true
        XCTAssertEqual(mode(), .finishReply, "The input method owns text that is not in the draft yet")
        reply.replyHasMarkedText = false
        let file = try reply.addAttachment(name: "note.txt", mime: "text/plain", data: Data([1]), isImage: false, question: 0)
        XCTAssertEqual(mode(), .finishReply)
        store.collapseNoteSlot()
        XCTAssertEqual(mode(), .ordinary)
        store.openNoteSlot(n.id)
        reply.removeAttachment(id: file.id, question: 0)
        XCTAssertEqual(mode(), .ordinary)
        reply.setText("leave with this card", question: 0)
        await snapshot([q])
        XCTAssertEqual(mode(), .ordinary)
    }

    func testFinishingAReplyLeavesTheExistingAddTodoDraftNextInLine() async {
        let first = note(1), second = note(2)
        await open([first, second])
        let id = store.noteVisit!.id
        store.bindProjectPicker(for: id)
        let picker = store.projectPicker(for: id)!
        await picker.load()
        picker.beginAdd()
        picker.addText = "Review the todo"
        func mode() -> RequestPagePrimaryMode {
            store.primaryMode(for: store.noteVisit!, picker: picker, busy: false, ended: false)
        }
        XCTAssertEqual(mode(), .addTodo)
        store.openNoteSlot(first.id)
        form(first).setText("Keep my reply", question: 0)
        XCTAssertEqual(mode(), .finishReply)
        store.collapseNoteSlot()
        XCTAssertEqual(mode(), .addTodo)
        XCTAssertEqual(picker.addText, "Review the todo")
        XCTAssertEqual(form(first).answers[0].text, "Keep my reply")
    }

    func testFoldedProjectDraftsKeepTheirOwnersAndResumeInDisplayOrder() async {
        let q = questionCard(), other = pageQuestion("other", at: 20, macId: mac), n = note(1)
        for (add, noteLeaves) in [(false, false), (true, true)] {
            await open([q, other, n])
            let first = store.noteVisit!
            XCTAssertEqual(first.members.map(\.id), [q.id])
            store.bindProjectPicker(for: first.id)
            let saved = store.projectPicker(for: first.id)!
            await saved.load()
            saved.beginAdd()
            saved.addText = "saved on the question"
            saved.addFocusChanged(false)
            store.closed(id: first.id)
            store.leaveProjectPicker(for: first.id)

            store.openFromList(n.id)
            let route = store.noteVisit!.id
            XCTAssertEqual(store.noteVisit!.members.map(\.id), [n.id])
            store.bindProjectPicker(for: route)
            let writing = store.projectPicker(for: route)!
            await writing.load()
            writing.beginAdd()
            writing.addText = "being written on the note"
            await backend.simulateFinishedElsewhere(requestId: other.requestId, macId: mac)
            await eventually { self.store.noteVisit?.members.map(\.id) == [n.id, q.id] }
            store.bindProjectPicker(for: route)
            var drafts = store.projectDrafts(for: store.noteVisit!)
            XCTAssertEqual(drafts.map(\.owner), [n.id, q.id])
            XCTAssertEqual(drafts.map { $0.picker.addText }, ["being written on the note", "saved on the question"])
            XCTAssertTrue(store.projectPicker(for: route) === writing)
            XCTAssertTrue(writing.addFocused)
            if noteLeaves {
                await backend.simulateFinishedElsewhere(requestId: n.requestId, macId: mac)
                await eventually { self.store.noteVisit?.members.map(\.id) == [q.id] && self.store.item(id: n.id) == nil }
                store.bindProjectPicker(for: route)
                await backend.setLink(.macOffline, for: mac)
                await eventually { !writing.canWrite && !saved.canWrite }
                let remoteTodo = await backend.pageTodo(for: q)
                await backend.setLink(.online, for: mac)
                await eventually { writing.canWrite && saved.todos.contains { $0.id == remoteTodo } }
            } else {
                // A fresh visit has no active writer. Its first saved draft is the first displayed member.
                writing.addFocusChanged(false)
                store.closed(id: route)
                store.leaveProjectPicker(for: route)
                store.openFromList(q.id)
                store.bindProjectPicker(for: store.noteVisit!.id)
                XCTAssertTrue(store.projectPicker(for: store.noteVisit!.id) === writing)
            }
            let current = store.noteVisit!
            XCTAssertEqual(store.discardSummary(for: capture(.cancel)).counts[.addTodoDraft], 2)
            if add { writing.submitAdd(to: saved) } else { writing.discardDraft() }
            store.projectDraftDidEnd(in: current.id)
            drafts = store.projectDrafts(for: current)
            XCTAssertEqual(drafts.map(\.owner), [q.id])
            XCTAssertEqual(writing.addText, "")
            XCTAssertEqual(saved.addText, "saved on the question")
            XCTAssertTrue(store.projectPicker(for: current.id) === saved)
            XCTAssertEqual(saved.addFocused, add)
            if add { await eventually { saved.confirmed?.pending.contains { $0.text == "being written on the note" } == true } }
            let writes = await backend.todoOps.compactMap(\.text)
            XCTAssertEqual(writes, add ? ["being written on the note"] : [])
            saved.discardDraft()
            store.projectDraftDidEnd(in: current.id)
            XCTAssertTrue(store.projectDrafts(for: current).isEmpty)
            await assertNothingSent()
        }
    }

    func testProjectWriterOfADepartedNonOpenerStillOwnsOneDraft() async {
        let a = note(1), b = note(2), q = questionCard(strict: true)
        await open([a, b])
        let visitID = store.noteVisit!.id
        store.bindProjectPicker(for: visitID)
        let writer = store.projectPicker(for: visitID)!
        await writer.load()
        writer.beginAdd()
        writer.addText = "finish this project todo"
        await snapshot([a, b, q])
        form(q).toggle(question: 0, option: 0)
        form(q).markSeen(0)
        store.bindProjectPicker(for: visitID)
        for retained in [true, false] {
            if !retained {
                await backend.simulateFinishedElsewhere(requestId: b.requestId)
                await eventually { self.store.noteVisit?.notes.map(\.id) == [a.id] }
            }
            XCTAssertTrue(store.projectPicker(for: visitID) === writer)
            XCTAssertEqual(store.pageSendBlock(capture()), .paused)
            let summary = store.discardSummary(for: capture(.cancel))
            XCTAssertEqual(summary.counts[.addTodoDraft], 1)
        }
        await backend.setLink(.macOffline, for: mac)
        await eventually { !writer.canWrite }
        XCTAssertEqual(writer.addText, "finish this project todo")
        await backend.setLink(.online, for: mac)
        await eventually { writer.canWrite }
        writer.discardDraft()
        XCTAssertNil(store.pageSendBlock(capture()))
    }
}
