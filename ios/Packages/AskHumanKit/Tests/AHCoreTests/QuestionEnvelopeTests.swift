import XCTest
@testable import AHProtocol
import AHStore
@testable import AHCore

final class QuestionEnvelopeTests: XCTestCase {
    private struct Fixture {
        let h = Harness(collectEvents: false)
        let view: RequestView
        let receivedAt: Date

        init(_ view: RequestView = sampleAsk(annotatable: true)) async {
            self.view = view
            receivedAt = h.clock.now()
            h.mac.ignoreAnswers = true
            await h.pair()
            await h.mac.deliver(view)
            await eventually("the full question") { [h, view] in await h.state().firstInbox?.view == view }
        }

        func submit(_ action: String = "send", text: String = "First") async throws -> AnswerSubmit {
            let answers = action == "cancel" ? [] : [AnswerItem(q: 0, sel: [1], text: text)]
            let annotations = action == "cancel" ? [] : [AnnotationItem(quote: "database", note: text)]
            let id = try await h.engine.submitAnswer(
                macId: h.mac.macId, requestId: view.id, action: action, answers: answers, todoIds: [],
                directive: nil, annotations: annotations
            )
            return AnswerSubmit(clientMsgId: id, requestId: view.id, action: action, answers: answers, annotations: annotations)
        }

        func resolve(_ how: String = "answered", by: String? = nil) async {
            await h.mac.resolve(view.id, how: how, by: by)
            // Wait for the delta itself, including when its only visible effect is advancing the revision.
            await eventually("resolution consumed") { await h.engine.macs[h.mac.macId]?.inboxRev == 2 }
        }

        func ack(_ envelope: AnswerSubmit, _ status: String, reason: String? = nil) async {
            await h.engine.onAnswerAck(h.mac.macId, AnswerAck(
                clientMsgId: envelope.clientMsgId, requestId: view.id, status: status, reason: reason
            ))
        }

        func timeOut(_ envelope: AnswerSubmit) async {
            await h.advance(until: { await h.state().firstInbox?.state == .failed(clientMsgId: envelope.clientMsgId, reason: "timeout") })
        }

        func entry(_ outcome: HistoryOutcome, by: String? = nil, accepted: AnswerSubmit? = nil) -> HistoryEntry {
            HistoryEntry(
                id: CachedRequest.key(h.mac.macId, view.id), macId: h.mac.macId, macName: h.mac.macName,
                request: view, outcome: outcome, by: by, answers: accepted?.answers ?? [],
                annotations: accepted?.annotations ?? [], receivedAt: receivedAt, finishedAt: h.clock.now()
            )
        }

        func finished(_ outcome: HistoryOutcome, by: String? = nil) -> EngineEvent {
            .requestFinished(macId: h.mac.macId, requestId: view.id, outcome: outcome, by: by)
        }

        func failure(_ reason: String) -> EngineEvent {
            .submissionFailed(macId: h.mac.macId, requestId: view.id, reason: reason)
        }

        func check(
            state: RequestState? = nil, outbox: [AnswerSubmit] = [], history: [HistoryEntry] = [],
            file: StaticString = #filePath, line: UInt = #line
        ) async throws {
            let inbox = await h.state().inbox
            XCTAssertEqual(inbox.map(\.state), state.map { [$0] } ?? [], file: file, line: line)
            let views = state == nil ? [] : [view]
            XCTAssertEqual(inbox.compactMap(\.view), views, file: file, line: line)
            XCTAssertEqual(h.store.cachedRequests().compactMap(\.view), views, file: file, line: line)
            let disk = h.store.outboxItems().sorted { $0.id < $1.id }
            let memory = await h.engine.outbox.values.sorted { $0.id < $1.id }
            XCTAssertEqual(memory, disk, file: file, line: line)
            let expected = outbox.sorted { $0.clientMsgId < $1.clientMsgId }
            XCTAssertEqual(disk.map(\.id), expected.map(\.clientMsgId), file: file, line: line)
            XCTAssertEqual(disk.map(\.body), try expected.map(AHJSON.tree), file: file, line: line)
            XCTAssertEqual(h.store.history(), history, file: file, line: line)
        }

        // Closing the harness's unbounded stream lets the test count even a duplicate or a late event.
        func checkEvents(_ expected: [EngineEvent], file: StaticString = #filePath, line: UInt = #line) async {
            await h.engine.eventOut.finish()
            let observedAt = ContinuousClock.now
            func ignoringArrivalTime(_ event: EngineEvent) -> EngineEvent {
                if case let .requestArrived(mac, id, glowOnly, _) = event {
                    return .requestArrived(macId: mac, requestId: id, glowOnly: glowOnly, observedAt: observedAt)
                }
                return event
            }
            var actual: [EngineEvent] = []
            for await event in h.engine.events { actual.append(ignoringArrivalTime(event)) }
            let setup: [EngineEvent] = [.pairingFinished(macId: h.mac.macId), .requestArrived(macId: h.mac.macId, requestId: view.id)]
            XCTAssertEqual(actual, (setup + expected).map(ignoringArrivalTime), file: file, line: line)
        }
    }

    private func resolutionBeforeAck(action: String, status: String, outcome: HistoryOutcome) async throws {
        let q = await Fixture()
        let envelope = try await q.submit(action)
        await q.resolve()
        try await q.check(state: .sending(clientMsgId: envelope.clientMsgId, since: q.receivedAt), outbox: [envelope])
        await q.ack(envelope, status)
        try await q.check(history: [q.entry(outcome, accepted: status == "accepted" ? envelope : nil)])
        await q.checkEvents([q.finished(outcome)])
    }

    func testAnswerResolutionBeforeAcceptedAck() async throws {
        try await resolutionBeforeAck(action: "send", status: "accepted", outcome: .answered)
    }

    func testAnswerResolutionBeforeLostAck() async throws {
        try await resolutionBeforeAck(action: "send", status: "lost", outcome: .answeredElsewhere)
    }

    func testCancelResolutionBeforeAcceptedAck() async throws {
        try await resolutionBeforeAck(action: "cancel", status: "accepted", outcome: .cancelled)
    }

    func testCancelResolutionBeforeLostAck() async throws {
        try await resolutionBeforeAck(action: "cancel", status: "lost", outcome: .answeredElsewhere)
    }

    func testResolutionBeforeExpiredAck() async throws {
        try await resolutionBeforeAck(action: "send", status: "expired", outcome: .expired)
    }

    func testAcceptedAckBeforeResolutionFinishesOnlyOnce() async throws {
        for (action, outcome) in [("send", HistoryOutcome.answered), ("cancel", .cancelled)] {
            let q = await Fixture()
            let envelope = try await q.submit(action)
            await q.ack(envelope, "accepted")
            let history = [q.entry(outcome, accepted: envelope)]
            try await q.check(history: history)
            await q.resolve()
            try await q.check(history: history)
            await q.checkEvents([q.finished(outcome)])
        }
    }

    func testExternalResolutionsOmitOurOutstandingAnswerAndAnnotations() async throws {
        let cases: [(HistoryOutcome, String?)] = [(.answeredElsewhere, "Other iPhone"), (.cancelled, "Agent"), (.expired, nil)]
        for (outcome, by) in cases {
            let q = await Fixture()
            let envelope = try await q.submit()
            await q.resolve(outcome.rawValue, by: by)
            let history = [q.entry(outcome, by: by)]
            try await q.check(history: history)
            await q.ack(envelope, outcome == .expired ? "expired" : "lost")
            try await q.check(history: history)
            await q.checkEvents([q.finished(outcome, by: by)])
        }
    }

    func testAnonymousResolutionWithoutAnOutstandingEnvelopeFinishesImmediately() async throws {
        let q = await Fixture()
        let envelope = try await q.submit()
        await q.timeOut(envelope)
        await q.h.engine.discardSubmission(clientMsgId: envelope.clientMsgId)
        try await q.check(state: .pending)
        await q.resolve()
        try await q.check(history: [q.entry(.answered)])
        await q.checkEvents([q.failure("timeout"), q.finished(.answered)])
    }

    func testOlderAcceptedEnvelopeWinsAfterAnEditedResend() async throws {
        let q = await Fixture()
        let first = try await q.submit()
        await q.timeOut(first)
        let second = try await q.submit(text: "Edited")
        await q.resolve()
        try await q.check(state: .sending(clientMsgId: second.clientMsgId, since: q.h.clock.now()), outbox: [first, second])
        await q.ack(first, "accepted")
        let history = [q.entry(.answered, accepted: first)]
        try await q.check(history: history)
        await q.ack(second, "lost")
        try await q.check(history: history)
        await q.checkEvents([q.failure("timeout"), q.finished(.answered)])
    }

    func testOlderLostOrExpiredEnvelopeLeavesTheEditedAnswerActive() async throws {
        for status in ["lost", "expired"] {
            let q = await Fixture()
            let first = try await q.submit()
            await q.timeOut(first)
            let second = try await q.submit(text: "Edited")
            let sent = q.h.clock.now()
            await q.h.clock.advance(by: 1)
            await q.ack(first, status)
            try await q.check(state: .sending(clientMsgId: second.clientMsgId, since: sent), outbox: [second])
            await q.ack(second, "accepted")
            try await q.check(history: [q.entry(.answered, accepted: second)])
            await q.checkEvents([q.failure("timeout"), q.finished(.answered)])
        }
    }

    func testEditedEnvelopeLosingFirstPreservesTheOlderAnswerAndItsFailure() async throws {
        let q = await Fixture()
        let first = try await q.submit()
        await q.timeOut(first)
        let second = try await q.submit(text: "Edited")
        await q.timeOut(second)
        let third = try await q.submit("cancel")
        await q.ack(third, "lost")
        try await q.check(state: .failed(clientMsgId: second.clientMsgId, reason: "timeout"), outbox: [first, second])
        await q.ack(first, "accepted")
        try await q.check(history: [q.entry(.answered, accepted: first)])
        await q.checkEvents([q.failure("timeout"), q.failure("timeout"), q.finished(.answered)])
    }

    @MainActor
    func testLostMixedPageCancelReleasesThePageWhileOlderAnswersRemainInTheOutbox() async throws {
        var question = sampleAsk()
        question.agentKey = "codex:session"
        let q = await Fixture(question)
        let h = q.h
        let app = AppStore(backend: h.engine, drafts: h.store, defaults: UserDefaults(suiteName: UUID().uuidString)!)
        await app.start()
        let first = try await q.submit()
        await q.timeOut(first)
        let second = try await q.submit(text: "Edited")
        await q.timeOut(second)

        var note = sampleAsk(options: ["Received"])
        note.agentKey = question.agentKey
        note.createdAt = question.createdAt - 1
        note.ask!.isNote = true
        await h.mac.deliver(note)
        let noteID = CachedRequest.key(h.mac.macId, note.id)
        let questionID = CachedRequest.key(h.mac.macId, question.id)
        let timeout = RequestState.failed(clientMsgId: second.clientMsgId, reason: "timeout")
        await eventually { app.item(id: noteID)?.view != nil && app.item(id: questionID)?.state == timeout }
        app.openFromList(noteID)
        app.markVisitNotesSeen([noteID])
        let batch = app.captureRequestPage(try XCTUnwrap(app.noteVisit), intent: .cancel)
        XCTAssertEqual(batch.ids, [noteID, questionID])
        var result: RequestPageCancelResult?
        Task { result = await app.cancelPage(batch) }

        await eventually { h.store.outboxItems().contains { $0.subject == note.id } }
        let receipt = try XCTUnwrap(h.store.outboxItems().first { $0.subject == note.id })
        await h.mac.sendDown(AnswerAck(clientMsgId: receipt.id, requestId: note.id, status: "accepted"), to: h.phoneId)
        await eventually { app.item(id: questionID)?.submissionAction == "cancel" }
        let third = try XCTUnwrap(app.item(id: questionID)?.state.submissionId)
        XCTAssertTrue(app.notePageBusy)
        await h.mac.sendDown(AnswerAck(clientMsgId: third, requestId: question.id, status: "lost"), to: h.phoneId)
        await eventually("the cancel returns on the fallback snapshot") { result != nil }
        let pass = try XCTUnwrap(result)
        XCTAssertEqual(pass.failures, [.init(id: questionID, reason: "timeout")])
        XCTAssertEqual(pass.survivors?.ids, [questionID])
        XCTAssertFalse(app.notePageBusy)
        XCTAssertEqual(app.item(id: questionID)?.state, timeout)
        XCTAssertEqual(Set(h.store.outboxItems().map(\.id)), [first.clientMsgId, second.clientMsgId])

        h.mac.ignoreAnswers = false
        let other = sampleAsk()
        await h.mac.deliver(other)
        let otherID = CachedRequest.key(h.mac.macId, other.id)
        await eventually { app.item(id: otherID)?.view != nil }
        app.openFromList(otherID)
        let next = app.captureRequestPage(try XCTUnwrap(app.noteVisit), intent: .cancel)
        let nextPass = await app.cancelPage(next)
        XCTAssertFalse(nextPass.blockedBeforeStart)
        XCTAssertNil(nextPass.survivors)
        XCTAssertEqual(h.mac.answer(for: other.id)?.action, "cancel")
    }

    func testInvalidEditedAnswerRemainsFailedUntilAnOlderAcceptedAck() async throws {
        let q = await Fixture()
        let first = try await q.submit()
        await q.timeOut(first)
        let second = try await q.submit(text: "Edited")
        await q.ack(second, "invalid", reason: Wire.todoGone)
        try await q.check(state: .failed(clientMsgId: second.clientMsgId, reason: Wire.todoGone), outbox: [first])
        await q.ack(first, "accepted")
        try await q.check(history: [q.entry(.answered, accepted: first)])
        await q.checkEvents([q.failure("timeout"), q.failure(Wire.todoGone), q.finished(.answered)])
    }

    private func reconnect(_ action: String, outcome: HistoryOutcome) async throws {
        let q = await Fixture()
        let h = q.h
        let envelope = try await q.submit(action)
        await eventually("initial envelope at the Mac") { h.mac.count(AnswerSubmit.type) == 1 }
        await h.engine.setForeground(false)
        await h.mac.resolve(q.view.id, how: "answered", by: nil)
        await h.engine.setForeground(true)
        await eventually("new session synced") { await h.state().macs.first?.link == .online }
        await eventually("journal replay for a request missing from the new snapshot") { h.mac.count(AnswerSubmit.type) == 2 }
        let submissions = h.mac.received(AnswerSubmit.type)
        XCTAssertEqual(submissions.map(\.b), try [envelope, envelope].map(AHJSON.tree))
        let replay = try XCTUnwrap(submissions.dropFirst().first).body(as: AnswerSubmit.self)
        try await q.check(state: .sending(clientMsgId: envelope.clientMsgId, since: h.clock.now()), outbox: [envelope])
        await h.mac.sendDown(AnswerAck(clientMsgId: replay.clientMsgId, requestId: replay.requestId, status: "accepted"), to: h.phoneId)
        await eventually("journal ack consumed") { await h.state().inbox.isEmpty }
        try await q.check(history: [q.entry(outcome, accepted: envelope)])
        await q.checkEvents([q.finished(outcome)])
    }

    func testReconnectReplaysTheMissingQuestionsAnswer() async throws {
        try await reconnect("send", outcome: .answered)
    }

    func testReconnectReplaysTheMissingQuestionsCancel() async throws {
        try await reconnect("cancel", outcome: .cancelled)
    }

    func testExpiredResendDuringReplayLeavesTheOlderAnswerAwaitingItsAck() async throws {
        let q = await Fixture()
        let h = q.h
        let first = try await q.submit()
        await q.timeOut(first)
        let second = try await q.submit("cancel")
        await eventually("both envelopes reached the Mac") { h.mac.count(AnswerSubmit.type) == 2 }
        await h.engine.setForeground(false)
        await h.mac.resolve(q.view.id, how: "answered", by: nil)
        await h.engine.setForeground(true)
        await eventually("both envelopes replayed") { h.mac.count(AnswerSubmit.type) == 4 }
        await q.ack(second, "expired")
        try await q.check(state: .sending(clientMsgId: first.clientMsgId, since: h.clock.now()), outbox: [first])
        await q.ack(first, "accepted")
        try await q.check(history: [q.entry(.answered, accepted: first)])
        await q.checkEvents([q.failure("timeout"), q.finished(.answered)])
    }

    func testSameSessionSnapshotKeepsThePendingAnswerTimer() async throws {
        let q = await Fixture()
        let envelope = try await q.submit()
        let cached = try XCTUnwrap(q.h.store.cachedRequests().first)
        await q.h.engine.onInboxSnapshot(q.h.mac.macId, InboxSnapshot(epoch: q.h.mac.epoch, rev: 1, items: [cached.summary]))
        XCTAssertEqual(q.h.store.outboxItems().map(\.attempts), [1])
        try await q.check(state: .sending(clientMsgId: envelope.clientMsgId, since: q.receivedAt), outbox: [envelope])
        await q.ack(envelope, "accepted")
        try await q.check(history: [q.entry(.answered, accepted: envelope)])
        await q.checkEvents([q.finished(.answered)])
    }

    func testConfirmationKeepsItsPendingTimerAndResolutionStillRecordsItsChoice() async throws {
        let q = await Fixture(sampleConfirm())
        let h = q.h
        _ = try await h.engine.submitConfirm(macId: h.mac.macId, requestId: q.view.id, wireIndex: 0, dismiss: false, input: "Okay")
        await eventually("decision reached the Mac") { h.mac.count(ConfirmDecide.type) == 1 }
        await h.engine.setForeground(false)
        await h.engine.setForeground(true)
        await eventually("new session synced") { await h.state().macs.first?.link == .online }
        XCTAssertEqual(h.store.outboxItems().map(\.attempts), [1])
        await q.resolve()
        var entry = q.entry(.answered)
        entry.confirmChoice = "Allow"
        entry.confirmInput = "Okay"
        try await q.check(history: [entry])
        await q.checkEvents([q.finished(.answered)])
    }

    func testLostConfirmationStillFinishesWhileAnEditedDecisionIsOutstanding() async throws {
        let q = await Fixture(sampleConfirm())
        let h = q.h
        let first = try await h.engine.submitConfirm(macId: h.mac.macId, requestId: q.view.id, wireIndex: 0, dismiss: false, input: nil)
        await h.advance(until: { await h.state().firstInbox?.state == .failed(clientMsgId: first, reason: "timeout") })
        _ = try await h.engine.submitConfirm(macId: h.mac.macId, requestId: q.view.id, wireIndex: 1, dismiss: false, input: nil)
        await h.engine.onConfirmAck(h.mac.macId, ConfirmAck(clientMsgId: first, requestId: q.view.id, status: "lost"))
        try await q.check(history: [q.entry(.answeredElsewhere)])
        await q.checkEvents([q.failure("timeout"), q.finished(.answeredElsewhere)])
    }

    func testReplayAndLostAckAreScopedToTheirMacAndRequest() async throws {
        let q = await Fixture()
        let h = q.h
        let office = TestMac(broker: h.broker, user: "u1", clock: h.clock, macName: "Office")
        defer { office.stop() }
        office.ignoreAnswers = true
        await office.start(password: "pw")
        await h.engine.startPairing(code: office.startPairing(password: "pw"))
        await eventually("Office received the pairing request") { office.sas != nil }
        await office.allow()
        await eventually("Office synced") { await h.state().macs.contains { $0.id == office.macId && $0.link == .online } }

        let distinct = sampleAsk()
        await h.mac.deliver(distinct)
        await eventually("Home received its second question") { await h.state().inbox.count == 2 }
        await office.deliver(q.view)
        await eventually("three live requests") { await h.state().inbox.count == 3 }
        // Pairing both Macs used the broker's burst on a stationary clock. Start the sends with a full bucket.
        let bucket = await h.engine.bucket
        await h.clock.advance(by: bucket.burst / bucket.rate)
        let original = try await q.submit()
        let otherRequest = try await h.engine.submitAnswer(macId: h.mac.macId, requestId: distinct.id, action: "cancel", answers: [])
        let otherMac = try await h.engine.submitAnswer(macId: office.macId, requestId: q.view.id, action: "cancel", answers: [])

        await office.publishPresence(online: false)
        await eventually("Office left the session") { await h.engine.macs[office.macId]?.epoch == nil }
        await office.publishPresence(online: true)
        await eventually("Office recovered its envelope") { office.count(AnswerSubmit.type) == 2 }
        // A snapshot on Home still belongs to its original session.
        let home = h.store.cachedRequests().filter { $0.macId == h.mac.macId }
        await h.engine.onInboxSnapshot(h.mac.macId, InboxSnapshot(epoch: h.mac.epoch, rev: 2, items: home.map(\.summary)))
        XCTAssertEqual(h.store.outboxItems().filter { $0.macId == h.mac.macId }.map(\.attempts), [1, 1])

        await q.ack(original, "lost")
        let inbox = await h.state().inbox
        let survivors = [CachedRequest.key(h.mac.macId, distinct.id): otherRequest, CachedRequest.key(office.macId, q.view.id): otherMac]
        XCTAssertEqual(Dictionary(uniqueKeysWithValues: inbox.map { ($0.id, $0.state) }),
                       survivors.mapValues { .sending(clientMsgId: $0, since: h.clock.now()) })
        XCTAssertEqual(Set(h.store.cachedRequests().map(\.id)), Set(survivors.keys))
        let disk = h.store.outboxItems()
        XCTAssertEqual(Set(disk.map(\.id)), Set(survivors.values))
        let memory = await h.engine.outbox
        XCTAssertEqual(memory, Dictionary(uniqueKeysWithValues: disk.map { ($0.id, $0) }))
        XCTAssertEqual(h.store.history(), [q.entry(.answeredElsewhere)])
        await q.checkEvents([
            .pairingFinished(macId: office.macId), .requestArrived(macId: h.mac.macId, requestId: distinct.id),
            .requestArrived(macId: office.macId, requestId: q.view.id), q.finished(.answeredElsewhere)
        ])
    }
}
