import XCTest
@testable import AHProtocol
import AHStore
@testable import AHCore

final class VisibleEnvelopeActionTests: XCTestCase {
    func testPublishedActionFollowsTheVisibleAnswerAcrossRetryEditLossAndRelaunch() async throws {
        let h = Harness(), q = sampleAsk()
        h.mac.ignoreAnswers = true
        await h.pair()
        await h.mac.deliver(q)
        await eventually("full question") { await h.state().firstInbox?.view == q }
        func check(_ expected: String?, file: StaticString = #filePath, line: UInt = #line) async {
            let row = await h.state().firstInbox
            XCTAssertNotNil(row, file: file, line: line)
            XCTAssertEqual(row?.submissionAction, expected, file: file, line: line)
        }
        await check(nil)
        let send = try await h.engine.submitAnswer(macId: h.mac.macId, requestId: q.id, action: "send",
                                                   answers: [AnswerItem(q: 0, text: "first")])
        await check("send")
        await h.advance(until: { await h.state().firstInbox?.state == .failed(clientMsgId: send, reason: "timeout") })
        let cancel = try await h.engine.submitAnswer(macId: h.mac.macId, requestId: q.id, action: "cancel", answers: [])
        await check("cancel")
        XCTAssertEqual(Set(h.store.outboxItems().map(\.id)), [send, cancel])
        await h.advance(until: { await h.state().firstInbox?.state == .failed(clientMsgId: cancel, reason: "timeout") })
        await check("cancel")
        try await h.engine.retrySubmission(clientMsgId: cancel)
        await check("cancel")
        await h.engine.onAnswerAck(h.mac.macId, AnswerAck(clientMsgId: cancel, requestId: q.id, status: "lost"))
        await check("send")
        let updated = try await h.engine.submitAnswer(macId: h.mac.macId, requestId: q.id, action: "cancel", answers: [])
        await h.engine.setForeground(false)
        let next = PhoneEngine(vault: h.vault, store: h.store, broker: h.broker.makeClient(), clock: h.clock, relay: FakeRelay(),
                               config: EngineConfig(deviceName: "Test", appVersion: "1", bundleId: "b", pushEnv: "dev",
                                                    allowPlainLoopback: false, assetDirectory: h.root))
        await next.start()
        let restored = await next.snapshot().firstInbox
        XCTAssertEqual(restored?.submissionAction, "cancel")
        if case .sending(let id, _) = restored?.state { XCTAssertEqual(id, updated) } else { XCTFail("expected restored envelope") }
    }

    func testConfirmEnvelopesAndDiscardedOrRejectedAnswersHaveNoAction() async throws {
        let h = Harness(), q = sampleAsk(), c = sampleConfirm()
        h.mac.ignoreAnswers = true
        await h.pair()
        await h.mac.deliver(c)
        await h.mac.deliver(q)
        await eventually("both full requests") { await h.state().inbox.compactMap(\.view).count == 2 }
        let choice = try await h.engine.submitConfirm(macId: h.mac.macId, requestId: c.id, wireIndex: 0, dismiss: false, input: nil)
        let row = await h.state().inbox.first { $0.requestId == c.id }
        XCTAssertNotNil(row)
        XCTAssertNil(row?.submissionAction)
        XCTAssertTrue(h.store.outboxItems().contains { $0.id == choice })
        for discard in [true, false] {
            let id = try await h.engine.submitAnswer(macId: h.mac.macId, requestId: q.id, action: "send", answers: [])
            if discard { await h.engine.discardSubmission(clientMsgId: id) }
            else { await h.engine.onAnswerAck(h.mac.macId, AnswerAck(clientMsgId: id, requestId: q.id, status: "invalid", reason: "todoGone")) }
            let question = await h.state().inbox.first { $0.requestId == q.id }
            XCTAssertEqual(question?.state, discard ? .pending : .failed(clientMsgId: id, reason: "todoGone"))
            XCTAssertNil(question?.submissionAction)
        }
    }
}
