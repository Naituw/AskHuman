import XCTest
import AHProtocol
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
