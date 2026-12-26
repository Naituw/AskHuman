import XCTest
@testable import AHProtocol
import AHStore
@testable import AHCore

final class NoteEngineTests: XCTestCase {
    private func deliverNote(_ h: Harness) async -> RequestView {
        var note = sampleAsk(options: ["Received"], annotatable: true)
        note.ask?.questions[0].text = ""
        note.ask?.selectOnly = true
        note.ask?.isNote = true
        note.ask?.replyMode = "interject"
        await h.mac.deliver(note)
        await eventually("interjectable note") { await h.state().firstInbox?.view?.ask?.noteReplyMode == .interject }
        return note
    }

    private func reject(_ reason: NoteReplyRejection, id: String, note: RequestView, in h: Harness) async throws {
        await eventually("reply reached the Mac") { h.mac.count(AnswerSubmit.type) == 1 }
        let ack = try AHJSON.decoder.decode(
            AnswerAck.self,
            from: Data(#"{"clientMsgId":"\#(id)","requestId":"\#(note.id)","status":"invalid","reason":"\#(reason.rawValue)"}"#.utf8)
        )
        await h.mac.sendDown(ack, to: h.phoneId)
        await eventually("note rejection") { await h.state().firstInbox?.noteReplyRejection == reason }
        await eventually("note rejection event") {
            h.events.contains(.submissionFailed(macId: h.mac.macId, requestId: note.id, reason: reason.rawValue))
        }
    }

    func testRequestFinishedReportsOnlyPureNoteAcknowledgements() async throws {
        let received = AnswerItem(q: 0, sel: [0])
        let annotation = AnnotationItem(quote: "database", note: "Which version?")
        for (isNote, answer, annotations, expected) in [
            (true, received, [], true),
            (true, AnswerItem(q: 0, text: "Reply"), [], false),
            (true, received, [annotation], false),
            (false, received, [], false)
        ] {
            let h = Harness()
            await h.pair()
            let request: RequestView
            if isNote {
                request = await deliverNote(h)
            } else {
                request = sampleAsk()
                await h.mac.deliver(request)
                await eventually("question") { await h.state().firstInbox?.view != nil }
            }
            _ = try await h.engine.submitAnswer(
                macId: h.mac.macId, requestId: request.id, action: "send", answers: [answer], todoIds: [],
                directive: nil, annotations: annotations, attachmentAnnotations: [], wake: false
            )
            await eventually("accepted submission") {
                h.events.contains(.requestFinished(
                    macId: h.mac.macId, requestId: request.id, outcome: .answered, by: nil, receivedOnly: expected
                ))
            }
            let entry = try unwrap(await h.engine.history().first)
            XCTAssertEqual(entry.isNoteReceivedOnly, expected)
        }
    }

    func testLateAcceptedAckUsesOriginalNotePayloadInBothOrders() async throws {
        let received = AnswerItem(q: 0, sel: [0])
        let reply = AnswerItem(q: 0, text: "Follow-up")
        for (original, replacement, expected) in [(reply, received, false), (received, reply, true)] {
            let h = Harness()
            await h.pair()
            let note = await deliverNote(h)
            h.mac.ignoreAnswers = true
            let first = try await h.engine.submitAnswer(
                macId: h.mac.macId, requestId: note.id, action: "send", answers: [original]
            )
            await h.advance(until: { await h.state().firstInbox?.state == .failed(clientMsgId: first, reason: "timeout") })
            let second = try await h.engine.submitAnswer(
                macId: h.mac.macId, requestId: note.id, action: "send", answers: [replacement]
            )
            XCTAssertNotEqual(first, second)
            let ack = AnswerAck(clientMsgId: first, requestId: note.id, status: "accepted", reason: nil)
            await h.mac.sendDown(ack, to: h.phoneId)
            await eventually("original submission accepted") {
                h.events.contains(.requestFinished(
                    macId: h.mac.macId, requestId: note.id, outcome: .answered, by: nil, receivedOnly: expected
                ))
            }
            let entry = try unwrap(await h.engine.history().first)
            XCTAssertEqual(entry.answers, [original])
            XCTAssertEqual(entry.isNoteReceivedOnly, expected)
        }
    }

    func testNeedsWakeIsNotRetriedUntilThePhoneSubmitsWithConsent() async throws {
        let h = Harness()
        await h.pair()
        let note = await deliverNote(h)
        h.mac.ignoreAnswers = true
        let reply = [AnswerItem(q: 0, text: "Follow-up")]
        let first = try await h.engine.submitAnswer(macId: h.mac.macId, requestId: note.id, action: "send", answers: reply)
        try await reject(.needsWake, id: first, note: note, in: h)
        let failed = await h.state().firstInbox
        XCTAssertEqual(failed?.view?.ask?.noteReplyMode, .wake)
        XCTAssertTrue(h.store.outboxItems().isEmpty)
        XCTAssertEqual(h.mac.count(AnswerSubmit.type), 1)

        h.mac.ignoreAnswers = false
        let second = try await h.engine.submitAnswer(
            macId: h.mac.macId, requestId: note.id, action: "send", answers: reply, todoIds: [],
            directive: nil, annotations: [], wake: true
        )
        await eventually("confirmed reply") { await h.state().inbox.isEmpty }
        let submitted = try XCTUnwrap(h.mac.answer(for: note.id))
        XCTAssertNotEqual(first, second)
        XCTAssertEqual(submitted.clientMsgId, second)
        XCTAssertEqual(submitted.answers, reply)
        XCTAssertTrue(submitted.wake)
        await eventually("accepted event") {
            h.events.contains(.requestFinished(macId: h.mac.macId, requestId: note.id, outcome: .answered, by: nil))
        }
        let failures = h.events.filter {
            if case .submissionFailed = $0 { return true }
            return false
        }
        XCTAssertEqual(failures, [
            .submissionFailed(macId: h.mac.macId, requestId: note.id, reason: "needsWake")
        ])
    }

    @MainActor
    func testMainButtonRetriesTheSameNoteAndAttachmentUnderTheOriginalID() async throws {
        let h = Harness()
        await h.pair()
        let note = await deliverNote(h)
        let item = try unwrap(await h.state().firstInbox)
        let app = AppStore(backend: h.engine, drafts: h.store)
        let composer = try XCTUnwrap(app.composer(for: item))
        composer.setText("Follow-up", question: 0)
        _ = try composer.addAttachment(name: "log.txt", mime: "text/plain", data: Data([42]), isImage: false, question: 0)
        h.mac.ignoreAnswers = true
        try await app.send(composer, item: item, noteAction: .interject)
        let first = try XCTUnwrap(h.store.outboxItems().first)
        await h.advance(until: { await h.state().firstInbox?.state == .failed(clientMsgId: first.id, reason: "timeout") })
        await eventually("ack timeout event") {
            h.events.contains(.submissionFailed(macId: h.mac.macId, requestId: note.id, reason: "timeout"))
        }

        h.mac.ignoreAnswers = false
        let failed = try unwrap(await h.state().firstInbox)
        try await app.send(composer, item: failed, noteAction: .interject)
        await eventually("confirmed retry") { await h.state().inbox.isEmpty }
        let received = try XCTUnwrap(h.mac.answer(for: note.id))
        XCTAssertEqual(received, try AHJSON.value(AnswerSubmit.self, from: first.body))
        XCTAssertEqual(h.mac.count(UploadBegin.type), 1)
    }

    func testLateRejectionDoesNotReplaceTheEditedReply() async throws {
        try await checkLateAck(status: "invalid", reason: "needsWake")
        try await checkLateAck(status: "lost", reason: nil)
    }

    private func checkLateAck(status: String, reason: String?) async throws {
        let h = Harness()
        await h.pair()
        let note = await deliverNote(h)
        h.mac.ignoreAnswers = true
        let first = try await h.engine.submitAnswer(macId: h.mac.macId, requestId: note.id, action: "send", answers: [AnswerItem(q: 0, text: "First")])
        await h.advance(until: { await h.state().firstInbox?.state == .failed(clientMsgId: first, reason: "timeout") })
        let second = try await h.engine.submitAnswer(macId: h.mac.macId, requestId: note.id, action: "send", answers: [AnswerItem(q: 0, text: "Edited")])
        XCTAssertNotEqual(first, second)
        let ack = AnswerAck(clientMsgId: first, requestId: note.id, status: status, reason: reason)
        await h.mac.sendDown(ack, to: h.phoneId)
        await eventually("only the edited reply is outstanding") { h.store.outboxItems().map(\.id) == [second] }
        let item = try unwrap(await h.state().firstInbox)
        guard case .sending(let id, _) = item.state else { return XCTFail("The edited reply is still awaiting acknowledgement") }
        XCTAssertEqual(id, second)
        XCTAssertEqual(item.view?.ask?.noteReplyMode, .interject)
    }

    func testResolvedBeforeLostAckDoesNotRecordOurReceivedSelection() async throws {
        let h = Harness()
        await h.pair()
        let note = await deliverNote(h)
        h.mac.ignoreAnswers = true
        let id = try await h.engine.submitAnswer(
            macId: h.mac.macId, requestId: note.id, action: "send", answers: [AnswerItem(q: 0, sel: [0])]
        )
        await h.mac.resolve(note.id, how: "answered", by: nil)
        let lost = AnswerAck(clientMsgId: id, requestId: note.id, status: "lost", reason: nil)
        await h.mac.sendDown(lost, to: h.phoneId)
        await eventually("finished") { await h.state().inbox.isEmpty }
        let entry = try unwrap(await h.engine.history().first)
        XCTAssertEqual(entry.outcome, .answeredElsewhere)
        XCTAssertTrue(entry.answers.isEmpty)
    }

    @MainActor
    func testSendAgainAfterUnknownInvalidKeepsTheDraftAndRequiresNewWakeConsent() async throws {
        let h = Harness()
        await h.pair()
        let note = await deliverNote(h)
        let item = try unwrap(await h.state().firstInbox)
        let app = AppStore(backend: h.engine, drafts: h.store)
        let composer = try XCTUnwrap(app.composer(for: item))
        composer.setText("Keep this reply", question: 0)
        h.mac.answerStatus = "invalid"
        try await app.send(composer, item: item, noteAction: .wake)
        await eventually("rejected") {
            if case .failed(_, "bad answer") = await h.state().firstInbox?.state { return true }
            return false
        }
        let first = try XCTUnwrap(h.mac.answer(for: note.id))
        await eventually("invalid answer event") {
            h.events.contains(.submissionFailed(macId: h.mac.macId, requestId: note.id, reason: "bad answer"))
        }
        XCTAssertTrue(first.wake)
        XCTAssertTrue(h.store.outboxItems().isEmpty)
        XCTAssertEqual(composer.answers[0].text, "Keep this reply")

        h.mac.answerStatus = "accepted"
        let failed = try unwrap(await h.state().firstInbox)
        try await app.retry(failed)
        await eventually("accepted the new attempt") { await h.state().inbox.isEmpty }
        let second = try XCTUnwrap(h.mac.answer(for: note.id))
        XCTAssertEqual(second.answers, first.answers)
        XCTAssertFalse(second.wake)
        XCTAssertNotEqual(second.clientMsgId, first.clientMsgId)
    }

    /// An app from before notes stored the note without what it did not know, and the Mac's hash for the request has not
    /// changed: the note must be read again once, or it stays the single-option fallback form for good.
    func testANoteStoredByAnOlderAppIsReadAgainOnceToGetItsReplyBox() async throws {
        let h = Harness()
        await h.pair()
        let note = await deliverNote(h)
        await h.engine.setForeground(false)
        var stored = try XCTUnwrap(h.store.cachedRequests().first)
        XCTAssertEqual(stored.model, CachedRequest.currentModel, "a request read by this app is stored under its model")
        stored.view?.ask?.isNote = false
        stored.view?.ask?.replyMode = nil
        stored.model = 0
        h.store.saveRequest(stored)
        let asked = h.mac.count(RequestGet.type)

        let engine2 = PhoneEngine(
            vault: h.vault, store: h.store, broker: h.broker.makeClient(), clock: h.clock, relay: FakeRelay(),
            config: EngineConfig(
                deviceName: "Test iPhone", appVersion: "1.0", bundleId: "b", pushEnv: "dev", allowPlainLoopback: false,
                assetDirectory: h.root.appendingPathComponent("assets2")
            )
        )
        await engine2.start()
        let restored = await engine2.snapshot().inbox.first
        XCTAssertEqual(restored?.view?.ask?.isNote, false, "what the older app stored is the fallback form")
        await engine2.setForeground(true)
        await eventually("the note was read again") { await engine2.snapshot().inbox.first?.view?.ask?.noteReplyMode == .interject }
        XCTAssertEqual(h.mac.count(RequestGet.type), asked + 1)
        XCTAssertEqual(h.store.cachedRequests().first { $0.requestId == note.id }?.model, CachedRequest.currentModel)

        // Read under this model, it is left alone by the next snapshot.
        await h.mac.sendInboxSnapshot(to: h.phoneId)
        try await Task.sleep(nanoseconds: 100_000_000)
        XCTAssertEqual(h.mac.count(RequestGet.type), asked + 1)
    }

    func testModelOneCacheRecoversTheRegistrySequenceOnceIncludingFromAnOlderMac() async throws {
        for sequence: UInt64? in [7, nil] {
            var ask = sampleAsk()
            ask.sequence = sequence
            var old = ask
            old.sequence = nil
            try await checkCacheUpgrade(from: 1, oldView: old, current: ask)
        }
    }

    func testModelTwoCacheRecoversTheReportMarkOnce() async throws {
        var note = sampleAsk(options: ["Received"])
        note.ask!.questions[0].text = ""
        note.ask!.isNote = true
        note.ask!.selectOnly = true
        var report = note
        report.ask!.awayReport = true
        try await checkCacheUpgrade(from: 2, oldView: note, current: report)
    }

    private func checkCacheUpgrade(from model: Int, oldView: RequestView, current ask: RequestView) async throws {
        let h = Harness()
        await h.pair()
        await h.mac.deliver(ask)
        await eventually("full view cached") { h.store.cachedRequests().first?.view == ask }
        await h.engine.setForeground(false)
        var cached = try XCTUnwrap(h.store.cachedRequests().first)
        cached.view = oldView
        cached.model = model
        h.store.saveRequest(cached)
        let gets = h.mac.count(RequestGet.type)
        let restored = PhoneEngine(
            vault: h.vault, store: h.store, broker: h.broker.makeClient(), clock: h.clock, relay: FakeRelay(),
            config: EngineConfig(deviceName: "Test iPhone", appVersion: "1.0", bundleId: "b", pushEnv: "dev",
                                 allowPlainLoopback: false, assetDirectory: h.root.appendingPathComponent("restored"))
        )
        await restored.start()
        let before = await restored.snapshot().firstInbox
        XCTAssertEqual(before?.requestId, ask.id)
        XCTAssertEqual(before?.view, oldView)
        await restored.setForeground(true)
        await eventually("old full view fetched") { h.mac.count(RequestGet.type) == gets + 1 }
        await eventually("current model stored") { h.store.cachedRequests().first?.model == CachedRequest.currentModel }
        let after = await restored.snapshot().firstInbox
        XCTAssertEqual(after?.view, ask)
        await h.mac.sendInboxSnapshot(to: h.phoneId)
        let next = sampleAsk()
        await h.mac.deliver(next)
        await eventually("following request arrived") { await restored.snapshot().inbox.contains { $0.requestId == next.id } }
        XCTAssertEqual(h.mac.count(RequestGet.type), gets + 1)
        let disk = LocalStore(root: h.root.appendingPathComponent("store"))
        XCTAssertEqual(disk.cachedRequests().first { $0.requestId == ask.id }?.view, ask)
    }

    func testUnavailableKeepsTheNoteAndReceivesTheLatestModeWhenOpenedAgain() async throws {
        let h = Harness()
        await h.pair()
        let note = await deliverNote(h)
        h.mac.ignoreAnswers = true
        let id = try await h.engine.submitAnswer(
            macId: h.mac.macId, requestId: note.id, action: "send", answers: [AnswerItem(q: 0, text: "Follow-up")]
        )
        try await reject(.unavailable, id: id, note: note, in: h)
        let failed = await h.state().firstInbox
        XCTAssertEqual(failed?.view?.ask?.noteReplyMode, .off)
        XCTAssertTrue(h.store.outboxItems().isEmpty)
        XCTAssertTrue(h.store.history().isEmpty)

        await h.engine.markSeen(macId: h.mac.macId, requestId: note.id)
        await eventually("reopened note was fetched") { h.mac.count(RequestGet.type) == 1 }
        await eventually("the refreshed full request restored the Mac's current mode") {
            let reopened = await h.state().firstInbox
            return reopened?.view?.ask?.noteReplyMode == .interject && reopened?.state == .pending && reopened?.unread == false
        }
        await h.engine.markSeen(macId: h.mac.macId, requestId: note.id)
        await eventually("reopening an already-read note also fetches it") { h.mac.count(RequestGet.type) == 2 }
    }
}

extension NoteEngineTests {
    private func pendingNotes(_ ids: [String], stateBufferSize: Int = 1) async -> Harness {
        let h = Harness(stateBufferSize: stateBufferSize)
        h.mac.caps.notes = true
        h.mac.caps.batchNoteAck = true
        await h.pair()
        for id in ids {
            var note = sampleAsk(id: id, options: ["Received"])
            note.ask?.questions[0].text = ""
            note.ask?.selectOnly = true
            note.ask?.isNote = true
            await h.mac.deliver(note)
        }
        await eventually("all notes ready") {
            let inbox = await h.state().inbox
            return inbox.count == ids.count && inbox.allSatisfy { $0.view?.ask?.isNote == true && $0.state == .pending }
        }
        return h
    }

    private func submitBatch(
        _ h: Harness, _ ids: [String], file: StaticString = #filePath, line: UInt = #line
    ) async -> String? {
        do {
            return try await h.engine.submitNoteAckBatch(macId: h.mac.macId, requestIds: ids)
        } catch {
            XCTFail("Expected batch submission for \(ids), got \(error)", file: file, line: line)
            return nil
        }
    }

    private func acceptBatch(_ h: Harness, _ id: String, _ ids: [String], rev: UInt64) async {
        let results = ids.map { NoteAckBatchItem(requestId: $0, status: "accepted") }
        await h.mac.sendDown(NoteAckBatchAck(clientMsgId: id, results: results, rev: rev), to: h.phoneId)
        await eventually("batch settled") { await h.state().inbox.isEmpty && h.store.outboxItems().isEmpty }
    }

    func testSubmitNoteAckBatchSendsOneMessageAndFinishesAtomically() async throws {
        let ids = ["n1", "n2", "n3", "n4"]
        let h = await pendingNotes(ids, stateBufferSize: 16)
        let mac = h.mac.macId
        let rev = h.mac.inboxRevision + 4
        guard let id = await submitBatch(h, ids) else { return }
        await eventually("batch published") { h.mac.count(NoteAckBatch.type) == 1 }
        let messages = try h.mac.received(NoteAckBatch.type).map { try $0.body(as: NoteAckBatch.self) }
        XCTAssertEqual(messages, [NoteAckBatch(clientMsgId: id, requestIds: ids)])
        XCTAssertEqual(h.mac.count(AnswerSubmit.type), 0)
        let inbox = await h.state().inbox
        XCTAssertEqual(inbox.map(\.requestId).sorted(), ids)
        for item in inbox {
            guard case .sending(let message, _) = item.state else { return XCTFail("Expected sending for \(item.id)") }
            XCTAssertEqual(message, id)
        }

        await acceptBatch(h, id, ids, rev: rev)
        await h.engine.stateOut.finish()
        var publications: [EngineState] = []
        for await state in h.engine.states { publications.append(state) }
        let sending = try XCTUnwrap(publications.lastIndex { $0.inbox.count == ids.count })
        XCTAssertEqual(publications.count - sending - 1, 1)
        XCTAssertEqual(publications.last?.inbox, [])
        let expected = ids.map { RequestFinishedEvent(macId: mac, requestId: $0, outcome: .answered, by: nil, receivedOnly: true) }
        await eventually("one batch completion") { h.events.contains(.requestsFinished(expected)) }
        let finishes = h.events.filter {
            switch $0 {
            case .requestFinished, .requestsFinished: return true
            default: return false
            }
        }
        XCTAssertEqual(finishes, [.requestsFinished(expected)])
        let history = await h.engine.history()
        XCTAssertEqual(history.map(\.request.id).sorted(), ids)
        XCTAssertTrue(history.allSatisfy(\.isNoteReceivedOnly))
        let current = await h.engine.macs[mac]?.inboxRev
        XCTAssertEqual(current, rev)
        XCTAssertEqual(h.mac.count(Resync.type), 0)
    }

    func testNoteAckBatchPartialOutcomesAndRetry() async throws {
        let ids = ["n1", "n2", "n3"]
        let h = await pendingNotes(ids)
        let mac = h.mac.macId
        let rev = h.mac.inboxRevision + 1
        guard let id = await submitBatch(h, ids) else { return }
        await h.mac.sendDown(NoteAckBatchAck(clientMsgId: id, results: [
            .init(requestId: "n1", status: "accepted"),
            .init(requestId: "n2", status: "lost", reason: "Popup"),
            .init(requestId: "n3", status: "retry")
        ], rev: rev), to: h.phoneId)
        await eventually("only n3 needs retry") {
            let inbox = await h.state().inbox
            guard inbox.map(\.requestId) == ["n3"], case .failed = inbox[0].state else { return false }
            return true
        }
        let history = await h.engine.history()
        XCTAssertEqual(history.map(\.request.id).sorted(), ["n1", "n2"])
        let first = try XCTUnwrap(history.first { $0.request.id == "n1" })
        XCTAssertEqual(first.outcome, .answered)
        XCTAssertTrue(first.isNoteReceivedOnly)
        let second = try XCTUnwrap(history.first { $0.request.id == "n2" })
        XCTAssertEqual(second.outcome, .answeredElsewhere)
        XCTAssertEqual(second.by, "Popup")
        let current = await h.engine.macs[mac]?.inboxRev
        XCTAssertEqual(current, rev)
        XCTAssertEqual(h.mac.count(Resync.type), 0)

        guard let retry = await submitBatch(h, ["n3"]) else { return }
        await acceptBatch(h, retry, ["n3"], rev: rev + 1)
        XCTAssertTrue(h.store.history().contains { $0.request.id == "n3" && $0.isNoteReceivedOnly })
    }

    func testNoteAckBatchTimeoutIdempotentRetryAndExternalFinishRetention() async throws {
        let ids = ["n1", "n2", "n3"]
        let h = await pendingNotes(ids)
        guard let id = await submitBatch(h, ids) else { return }
        await h.mac.resolve("n1", how: "answered", by: "Popup")
        await eventually("external finish") { h.store.history().first?.by == "Popup" }
        XCTAssertEqual(h.store.outboxItems().filter { $0.kind == .noteAckBatch }.map(\.id), [id])
        await h.mac.sendDown(NoteAckBatchAck(clientMsgId: id, results: [
            .init(requestId: "n1", status: "lost", reason: "Popup"),
            .init(requestId: "n2", status: "accepted"),
            .init(requestId: "n3", status: "accepted")
        ], rev: h.mac.inboxRevision + 2), to: h.phoneId)
        await eventually("remaining notes settled") { await h.state().inbox.isEmpty && h.store.outboxItems().isEmpty }
        let history = h.store.history()
        XCTAssertEqual(history.map(\.request.id).sorted(), ids)
        XCTAssertEqual(history.filter(\.isNoteReceivedOnly).map(\.request.id).sorted(), ["n2", "n3"])

        let pair = ["n1", "n2"]
        let timed = await pendingNotes(pair)
        guard let original = await submitBatch(timed, pair) else { return }
        await timed.advance(until: {
            let inbox = await timed.state().inbox
            return inbox.count == 2 && inbox.allSatisfy { $0.state == .failed(clientMsgId: original, reason: "timeout") }
        })
        guard let retry = await submitBatch(timed, pair) else { return }
        XCTAssertEqual(retry, original)
        await eventually("batch republished") { timed.mac.count(NoteAckBatch.type) >= 2 }
        let messages = try timed.mac.received(NoteAckBatch.type).map { try $0.body(as: NoteAckBatch.self) }
        XCTAssertTrue(messages.allSatisfy { $0 == NoteAckBatch(clientMsgId: original, requestIds: pair) })
        await acceptBatch(timed, original, pair, rev: timed.mac.inboxRevision + 2)
        XCTAssertEqual(timed.store.history().filter(\.isNoteReceivedOnly).map(\.request.id).sorted(), pair)
    }
}

extension NoteEngineTests {
    func testNoteAckBatchRestoresAndReplaysMissingNotesAfterRestart() async throws {
        try await verifyBatchRestart(interruptWrite: false)
    }

    func testInterruptedHistoryWritePreservesBatchForSingleWriteOnRestart() async throws {
        try await verifyBatchRestart(interruptWrite: true)
    }

    private func verifyBatchRestart(interruptWrite: Bool) async throws {
        let ids = ["n1", "n2"]
        let h = await pendingNotes(ids)
        let id = try await h.engine.submitNoteAckBatch(macId: h.mac.macId, requestIds: ids)
        await eventually("first publication") { h.mac.count(NoteAckBatch.type) == 1 }
        if interruptWrite {
            // Block atomic replacement at the history path without affecting the outbox or request cache.
            let path = h.store.root.appendingPathComponent("history.json")
            try FileManager.default.createDirectory(at: path, withIntermediateDirectories: true)
            let results = ids.map { NoteAckBatchItem(requestId: $0, status: "accepted") }
            await h.mac.sendDown(NoteAckBatchAck(clientMsgId: id, results: results), to: h.phoneId)
            await eventually("history write failed") { h.store.outboxItems().first?.failure == "history write failed" }
            XCTAssertEqual(h.store.outboxItems().map(\.id), [id])
            XCTAssertEqual(h.store.cachedRequests().map(\.requestId).sorted(), ids)
            try FileManager.default.removeItem(at: path)
        }
        await h.engine.setForeground(false)
        for request in ids { await h.mac.resolve(request, how: "answered", by: nil) }

        let disk = LocalStore(root: h.store.root)
        let restored = PhoneEngine(
            vault: h.vault, store: disk, broker: h.broker.makeClient(), clock: h.clock, relay: FakeRelay(),
            config: EngineConfig(deviceName: "Test iPhone", appVersion: "1.0", bundleId: "b", pushEnv: "dev",
                                 allowPlainLoopback: false, assetDirectory: h.root.appendingPathComponent("restored"))
        )
        await restored.start()
        let inbox = await restored.snapshot().inbox
        XCTAssertEqual(inbox.map(\.requestId).sorted(), ids)
        XCTAssertTrue(inbox.allSatisfy { $0.state == .sending(clientMsgId: id, since: h.clock.now()) })
        await restored.setForeground(true)
        await eventually("replay despite empty snapshot") { h.mac.count(NoteAckBatch.type) == 2 }
        let original = NoteAckBatch(clientMsgId: id, requestIds: ids)
        XCTAssertEqual(try h.mac.received(NoteAckBatch.type).map { try $0.body(as: NoteAckBatch.self) }, [original, original])
        let results = ids.map { NoteAckBatchItem(requestId: $0, status: "accepted") }
        await h.mac.sendDown(NoteAckBatchAck(clientMsgId: id, results: results), to: h.phoneId)
        await eventually("both restored notes settled") { await restored.snapshot().inbox.isEmpty }
        #if DEBUG
        XCTAssertEqual(disk.historyWriteCount, 1)
        #endif
        XCTAssertEqual(LocalStore(root: disk.root).history().filter(\.isNoteReceivedOnly).map(\.request.id).sorted(), ids)
        XCTAssertTrue(h.store.outboxItems().isEmpty)
    }

    func testUpdateTimeoutReleasesParkedBatchAndReplaysOnReturn() async throws {
        let ids = ["n1", "n2"]
        let h = await pendingNotes(ids)
        let id = try await h.engine.submitNoteAckBatch(macId: h.mac.macId, requestIds: ids)
        await eventually("first send") { h.mac.count(NoteAckBatch.type) == 1 }
        await h.mac.publishPresence(online: false, update: "updating")
        await eventually("updating") { await h.state().requestConnection(macId: h.mac.macId) == .updating }
        await h.pass(seconds: 40)
        let parked = await h.state().inbox
        XCTAssertEqual(parked.count, 2)
        XCTAssertTrue(parked.allSatisfy { if case .sending(id, _) = $0.state { return true }; return false })
        await h.advance(until: {
            let inbox = await h.state().inbox
            return inbox.count == 2 && inbox.allSatisfy { $0.state == .failed(clientMsgId: id, reason: "timeout") }
        }, limit: 60)
        XCTAssertEqual(h.store.outboxItems().map(\.id), [id])
        h.mac.epoch = "updated-epoch"
        await h.mac.publishPresence(online: true)
        await eventually("replayed after recovery") { h.mac.count(NoteAckBatch.type) == 2 }
        let results = ids.map { NoteAckBatchItem(requestId: $0, status: "accepted") }
        await h.mac.sendDown(NoteAckBatchAck(clientMsgId: id, results: results), to: h.phoneId)
        await eventually("replayed batch accepted") { await h.state().inbox.isEmpty }
        XCTAssertTrue(h.store.outboxItems().isEmpty)
        XCTAssertEqual(h.store.history().filter(\.isNoteReceivedOnly).count, 2)
    }

    func testNoteAckBatchMissingResultCanRetryIndividuallyAndGapResyncs() async throws {
        let ids = ["n1", "n2"]
        let h = await pendingNotes(ids)
        let mac = h.mac.macId
        let id = try await h.engine.submitNoteAckBatch(macId: mac, requestIds: ids)
        await h.mac.sendDown(NoteAckBatchAck(clientMsgId: id, results: [
            .init(requestId: "n1", status: "expired")
        ], rev: h.mac.inboxRevision + 1), to: h.phoneId)
        await eventually("inbox revision gap") { h.mac.count(Resync.type) == 1 }
        XCTAssertEqual(try h.mac.received(Resync.type).first?.body(as: Resync.self).stream, "inbox")
        await eventually("missing result rejected") {
            h.events.contains(.submissionFailed(macId: mac, requestId: "n2", reason: "invalid"))
        }
        XCTAssertEqual(h.store.history().first?.outcome, .expired)
        XCTAssertTrue(h.store.outboxItems().isEmpty)
        let failed = try unwrap(await h.state().inbox.first { $0.requestId == "n2" })
        guard case .failed(let failedId, "invalid") = failed.state else { return XCTFail("Expected an invalid result") }
        try await h.engine.retrySubmission(clientMsgId: failedId)
        await eventually("individual retry accepted") {
            h.store.history().contains { $0.request.id == "n2" && $0.isNoteReceivedOnly }
        }
        let retry = try XCTUnwrap(h.mac.answer(for: "n2"))
        XCTAssertNotEqual(retry.clientMsgId, id)
        XCTAssertEqual(retry.answers, [AnswerItem(q: 0, sel: [0])])
    }

    func testNoteAckBatchDiscardReleasesAllMembersAndIgnoresLateAck() async throws {
        let ids = ["n1", "n2"]
        let h = await pendingNotes(ids)
        let id = try await h.engine.submitNoteAckBatch(macId: h.mac.macId, requestIds: ids)
        await h.engine.discardSubmission(clientMsgId: id)
        let results = ids.map { NoteAckBatchItem(requestId: $0, status: "accepted") }
        await h.engine.onNoteAckBatchAck(h.mac.macId, NoteAckBatchAck(clientMsgId: id, results: results))
        let inbox = await h.state().inbox
        XCTAssertEqual(inbox.map(\.requestId).sorted(), ids)
        XCTAssertTrue(inbox.allSatisfy { $0.state == .pending })
        XCTAssertTrue(h.store.history().isEmpty)
        XCTAssertTrue(h.store.outboxItems().isEmpty)
    }
}

extension NoteEngineTests {
    func testReplayedBatchLeavesNextInboxDeltaAvailable() async throws {
        let ids = ["n1", "n2"]
        let h = await pendingNotes(ids)
        let last = h.mac.inboxRevision
        let message = try await h.engine.submitNoteAckBatch(macId: h.mac.macId, requestIds: ids)
        let results = ids.map { NoteAckBatchItem(requestId: $0, status: "accepted") }
        await h.mac.sendDown(NoteAckBatchAck(clientMsgId: message, results: results), to: h.phoneId)
        await eventually("journal replay settled") { await h.state().inbox.isEmpty }
        let current = await h.engine.macs[h.mac.macId]?.inboxRev
        XCTAssertEqual(current, last)
        await h.mac.deliver(sampleAsk(id: "next"))
        await eventually("next delta applied") { await h.state().firstInbox?.requestId == "next" }
        XCTAssertEqual(h.mac.inboxRevision, last + 1)
        XCTAssertEqual(h.mac.count(Resync.type), 0)
    }

    func testBatchRevisionMustAccountForExactlyTheAcceptedNotes() async throws {
        let ids = ["n1", "n2"]
        for delta: UInt64 in [1, 3] {
            let h = await pendingNotes(ids)
            let message = try await h.engine.submitNoteAckBatch(macId: h.mac.macId, requestIds: ids)
            let results = ids.map { NoteAckBatchItem(requestId: $0, status: "accepted") }
            let ack = NoteAckBatchAck(clientMsgId: message, results: results, rev: h.mac.inboxRevision + delta)
            await h.mac.sendDown(ack, to: h.phoneId)
            await eventually("resync for delta \(delta)") { h.mac.count(Resync.type) == 1 }
            XCTAssertEqual(try h.mac.received(Resync.type).first?.body(as: Resync.self).stream, "inbox")
        }
    }

    func testNegativeBatchResultPreservesCompetingReplyInEitherOrder() async throws {
        for status in ["lost", "expired"] {
            for replyFirst in [false, true] {
                let h = await pendingNotes(["n1", "n2"])
                let mac = h.mac.macId
                h.mac.ignoreAnswers = true
                let answers = [AnswerItem(q: 0, text: "Keep the reply")]
                let reply = try await h.engine.submitAnswer(macId: mac, requestId: "n1", action: "send", answers: answers)
                let timedOut = RequestState.failed(clientMsgId: reply, reason: "timeout")
                await h.advance(until: { await h.state().inbox.contains { $0.state == timedOut } })
                let batch = try await h.engine.submitNoteAckBatch(macId: mac, requestIds: ["n1", "n2"])
                let accepted = AnswerAck(clientMsgId: reply, requestId: "n1", status: "accepted", reason: nil)
                let ack = NoteAckBatchAck(clientMsgId: batch, results: [
                    .init(requestId: "n1", status: status), .init(requestId: "n2", status: "accepted")
                ])
                if replyFirst { await h.mac.sendDown(accepted, to: h.phoneId) }
                await h.mac.sendDown(ack, to: h.phoneId)
                await eventually("batch consumed") { h.store.history().contains { $0.request.id == "n2" } }
                if !replyFirst {
                    let remaining = await h.state().firstInbox
                    XCTAssertEqual(remaining?.state, timedOut)
                    XCTAssertEqual(h.store.outboxItems().map(\.id), [reply])
                    await h.mac.sendDown(accepted, to: h.phoneId)
                }
                await eventually("winning reply recorded") { await h.state().inbox.isEmpty }
                let history = h.store.history()
                XCTAssertEqual(history.count, 2)
                XCTAssertEqual(history.first { $0.request.id == "n1" }?.answers, answers)
                XCTAssertTrue(h.store.outboxItems().isEmpty)
            }
        }
    }

    func testRejectedBatchMembersRetryAndDiscardIndependently() async throws {
        let h = await pendingNotes(["n1", "n2"])
        let mac = h.mac.macId
        let id = try await h.engine.submitNoteAckBatch(macId: mac, requestIds: ["n1", "n2"])
        await h.mac.sendDown(NoteAckBatchAck(clientMsgId: id, results: [
            .init(requestId: "n1", status: "invalid"), .init(requestId: "n2", status: "retry")
        ]), to: h.phoneId)
        await eventually("both cards failed") { h.store.outboxItems().isEmpty }
        let inbox = await h.state().inbox
        guard case .failed(let first, "invalid") = inbox.first(where: { $0.requestId == "n1" })?.state,
              case .failed(let second, "retry") = inbox.first(where: { $0.requestId == "n2" })?.state
        else { return XCTFail("Both notes need individual retry identities") }
        XCTAssertNotEqual(first, second)
        h.mac.ignoreAnswers = true
        try await h.engine.retrySubmission(clientMsgId: second)
        await eventually("only n2 retried") { h.mac.count(AnswerSubmit.type) == 1 }
        let retry = try XCTUnwrap(h.mac.received(AnswerSubmit.type).first).body(as: AnswerSubmit.self)
        XCTAssertEqual(retry.requestId, "n2")
        let afterRetry = await h.state().inbox
        XCTAssertEqual(afterRetry.first { $0.requestId == "n1" }?.state, .failed(clientMsgId: first, reason: "invalid"))
        await h.engine.discardSubmission(clientMsgId: first)
        let afterDiscard = await h.state().inbox
        XCTAssertEqual(afterDiscard.first { $0.requestId == "n1" }?.state, .pending)
        XCTAssertEqual(afterDiscard.first { $0.requestId == "n2" }?.state.submissionId, retry.clientMsgId)
        XCTAssertEqual(h.store.outboxItems().map(\.id), [retry.clientMsgId])
    }

    func testDisconnectDuringThrottleFailsSendingAndKeepsOutbox() async throws {
        let h = await pendingNotes(["n1"])
        let mac = h.mac.macId
        await h.engine.depletePublishBucket()
        let submission = Task {
            try await h.engine.submitAnswer(macId: mac, requestId: "n1", action: "send", answers: [AnswerItem(q: 0, sel: [0])])
        }
        await eventually("throttled submission") { await !h.engine.transmittingOutboxIds.isEmpty }
        h.phone.drop()
        await eventually("session lost") { await h.engine.macs[mac]?.epoch == nil }
        await h.advance(until: { await h.engine.transmittingOutboxIds.isEmpty }, step: 0.1, limit: 2)
        let id = try await submission.value
        let state = await h.state().firstInbox?.state
        XCTAssertEqual(state, .failed(clientMsgId: id, reason: "not sent"))
        XCTAssertEqual(h.store.outboxItems().map(\.id), [id])
        XCTAssertEqual(h.store.outboxItems().first?.failure, "not sent")
        XCTAssertEqual(h.mac.count(AnswerSubmit.type), 0)
    }

    func testRetryDowngradesOutstandingBatchWhenCapabilityIsGone() async throws {
        let h = await pendingNotes(["n1", "n2"])
        let mac = h.mac.macId
        let batch = try await h.engine.submitNoteAckBatch(macId: mac, requestIds: ["n1", "n2"])
        await h.advance(until: { await h.state().firstInbox?.state == .failed(clientMsgId: batch, reason: "timeout") })
        await h.engine.disableBatchAcknowledgements(mac)
        try await h.engine.retrySubmission(clientMsgId: batch)
        await eventually("legacy answers accepted") { await h.state().inbox.isEmpty }
        XCTAssertEqual(h.mac.count(NoteAckBatch.type), 1)
        XCTAssertEqual(h.mac.count(AnswerSubmit.type), 2)
        XCTAssertEqual(h.store.history().filter(\.isNoteReceivedOnly).map(\.request.id).sorted(), ["n1", "n2"])
        XCTAssertTrue(h.store.outboxItems().isEmpty)
    }

    func testQueuedBatchDowngradesOnLegacyReconnect() async throws {
        let h = await pendingNotes(["n1", "n2", "n3"])
        let mac = h.mac.macId
        let batch = try await h.engine.submitNoteAckBatch(macId: mac, requestIds: ["n1", "n2", "n3"])
        await eventually("batch reached modern Mac") { h.mac.count(NoteAckBatch.type) == 1 }
        await h.engine.setForeground(false)
        h.mac.caps.batchNoteAck = false
        await h.mac.resolve("n3")
        await h.clock.advance(by: 2)
        await h.engine.setForeground(true)
        await h.advance(until: { await h.state().inbox.isEmpty })
        XCTAssertEqual(h.mac.count(NoteAckBatch.type), 1)
        let legacy = try h.mac.received(AnswerSubmit.type).map { try $0.body(as: AnswerSubmit.self) }
        XCTAssertEqual(legacy.map(\.requestId).sorted(), ["n1", "n2"])
        XCTAssertTrue(legacy.allSatisfy { $0.clientMsgId == "\(batch):\($0.requestId)" })
        XCTAssertTrue(legacy.allSatisfy { $0.action == "send" && $0.answers == [AnswerItem(q: 0, sel: [0])] })
        XCTAssertEqual(h.store.history().first { $0.request.id == "n3" }?.outcome, .ended)
        XCTAssertTrue(h.store.outboxItems().isEmpty)
    }

    func testSingleNoteAckKeepsInMemoryHistoryWhenDiskWriteFails() async throws {
        let h = await pendingNotes(["n1"])
        let path = h.store.root.appendingPathComponent("history.json")
        try FileManager.default.createDirectory(at: path, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: path) }
        _ = try await h.engine.submitAnswer(
            macId: h.mac.macId, requestId: "n1", action: "send", answers: [AnswerItem(q: 0, sel: [0])]
        )
        await eventually("single note settled") { await h.state().inbox.isEmpty }
        XCTAssertEqual(h.store.history().map(\.request.id), ["n1"])
        XCTAssertTrue(h.store.history().first?.isNoteReceivedOnly == true)
    }
}

private extension PhoneEngine {
    func disableBatchAcknowledgements(_ mac: String) {
        macs[mac]?.caps?.batchNoteAck = false
    }

    func depletePublishBucket() {
        while bucket.take(now: clock.now().timeIntervalSince1970) == 0 {}
    }
}
