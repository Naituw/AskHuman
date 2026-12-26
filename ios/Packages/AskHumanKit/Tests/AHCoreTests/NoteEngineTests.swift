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
