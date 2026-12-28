import XCTest
import AHCore
import AHMock
import AHProtocol

final class InboxAttachmentDragTests: RequestPageTestCase {
    func testListEdgesOnlySuppressOpeningWhenThereIsMoreToScroll() {
        let viewport = CGRect(x: 0, y: 100, width: 320, height: 500)
        XCTAssertTrue(InboxAttachmentDrag.isScrolling(y: 104, visible: viewport, height: 900))
        XCTAssertFalse(InboxAttachmentDrag.isScrolling(y: 300, visible: viewport, height: 900))
        XCTAssertTrue(InboxAttachmentDrag.isScrolling(y: 580, visible: viewport, height: 900))
        XCTAssertFalse(InboxAttachmentDrag.isScrolling(y: 580, visible: viewport, height: 600))
        XCTAssertFalse(InboxAttachmentDrag.isScrolling(y: 5, visible: viewport.offsetBy(dx: 0, dy: -100), height: 900))
    }

    func testNavigationRequiresMovementBeforeAnotherWait() {
        var drag = InboxAttachmentDrag()
        drag.aim(at: .list, point: .zero)
        XCTAssertEqual(drag.waiting?.milliseconds, 500)
        XCTAssertTrue(drag.finishWait(for: .list, hit: .list, at: .zero))
        drag.aim(at: .row("b"), point: CGPoint(x: 2, y: 2))
        XCTAssertNil(drag.waiting)
        drag.aim(at: .row("b"), point: CGPoint(x: 4, y: 0))
        XCTAssertEqual(drag.waiting, .row("b"))
        XCTAssertEqual(drag.waiting?.milliseconds, 250)
        drag.aim(at: nil, point: .zero)
        XCTAssertNil(drag.waiting)
    }

    func testAReplacedOrInvalidatedHoverCannotOpenThePreviousRow() {
        var drag = InboxAttachmentDrag()
        drag.aim(at: .row("a"), point: .zero)
        drag.aim(at: .row("b"), point: .zero)
        XCTAssertFalse(drag.finishWait(for: .row("a"), hit: .row("a"), at: .zero))
        XCTAssertEqual(drag.waiting, .row("b"))
        XCTAssertFalse(drag.finishWait(for: .row("b"), hit: nil, at: .zero))
        XCTAssertNil(drag.waiting)
        XCTAssertTrue(drag.aim(at: .row("b"), point: .zero))
        drag.cancelWait()
        XCTAssertFalse(drag.finishWait(for: .row("b"), hit: .row("b"), at: .zero))
    }

    func testTravellingThroughARowRestartsItsWaitAndLeavingCancelsIt() {
        var drag = InboxAttachmentDrag()
        XCTAssertTrue(drag.aim(at: .row("b"), point: .zero))
        XCTAssertFalse(drag.aim(at: .row("b"), point: CGPoint(x: 1, y: 2)))
        XCTAssertTrue(drag.aim(at: .row("b"), point: CGPoint(x: 1, y: 20)))
        XCTAssertTrue(drag.aim(at: .row("c"), point: CGPoint(x: 1, y: 21)))
        drag.cancelWait()
        XCTAssertNil(drag.waiting)
        XCTAssertTrue(drag.aim(at: .row("c"), point: CGPoint(x: 1, y: 21)))
    }

    func testAFullOrClosedRequestCannotReceiveARowDrop() async throws {
        let q = questionCard(), other = note(1)
        await open([q])
        let row = try XCTUnwrap(store.requestPages([q]).rows.first)
        for index in 0..<Wire.maxReplyAttachments {
            try form(q).addAttachment(name: "file-\(index).txt", mime: "text/plain", data: Data([1]), isImage: false, question: 0)
        }
        XCTAssertNil(store.attachmentDestination(in: row, from: nil))
        for file in form(q).answers[0].attachments { form(q).removeAttachment(id: file.id, question: 0) }
        XCTAssertEqual(store.attachmentDestination(in: row, from: nil)?.id, q.id)
        await snapshot([other])
        XCTAssertNil(store.attachmentDestination(in: row, from: nil))
    }

    func testMixedRowUsesQuestionAndRejectsTheSourceAndBusyTargets() async throws {
        let n = note(1), q = questionCard()
        await open([n, q])
        let row = try XCTUnwrap(store.requestPages([n, q]).rows.first)
        XCTAssertEqual(store.attachmentDestination(in: row, from: nil)?.id, q.id)
        XCTAssertNil(store.attachmentDestination(in: row, from: n.id))
        XCTAssertNil(store.attachmentDestination(in: row, from: q.id))
        form(q).attachmentPreparation(for: 0).working = true
        XCTAssertNil(store.attachmentDestination(in: row, from: "another"))
        form(q).attachmentPreparation(for: 0).working = false
        form(n).isSending = true
        XCTAssertNil(store.attachmentDestination(in: row, from: "another"))
    }

    func testStaleRowCannotTakeADropDuringSubmission() async throws {
        var n = note(1)
        let q = questionCard()
        await open([n, q])
        let row = try XCTUnwrap(store.requestPages([n, q]).rows.first)
        n.state = .sending(clientMsgId: "send", since: .now)
        await snapshot([n, q])
        XCTAssertNil(store.attachmentDestination(in: row, from: nil))
        n.state = .pending
        await snapshot([n, q])
        XCTAssertEqual(store.attachmentDestination(in: row, from: nil)?.id, q.id)
    }

    func testNotesPreferOpenThenNewestWritableAndSkipDisabledReplies() async throws {
        let a = note(1), b = note(2)
        var off = note(3)
        off.view?.ask?.replyMode = NoteReplyMode.off.rawValue
        let items = [a, b, off]
        await open(items)
        let row = try XCTUnwrap(store.requestPages(items).rows.first)
        XCTAssertEqual(store.attachmentDestination(in: row, from: nil)?.id, b.id)
        store.openNoteSlot(a.id)
        XCTAssertEqual(store.attachmentDestination(in: row, from: nil)?.id, a.id)
        XCTAssertNil(store.attachmentDestination(in: store.requestPages([off]).rows[0], from: nil))
    }

    func testConfirmationAndSelectOnlyHaveNoDropDestination() async throws {
        let items = MockData.inbox().filter { $0.view?.confirm != nil || $0.view?.ask?.selectOnly == true }
        await open(items)
        XCTAssertFalse(items.isEmpty)
        for row in store.requestPages(items).rows {
            XCTAssertNil(store.attachmentDestination(in: row, from: nil))
        }
    }
}
