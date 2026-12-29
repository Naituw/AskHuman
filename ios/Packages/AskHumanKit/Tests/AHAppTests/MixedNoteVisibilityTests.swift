import XCTest
import AHProtocol
@testable import AHCore
@testable import AHMock

@MainActor
final class MixedNoteVisibilityTests: RequestPageTestCase {
    private lazy var n1 = unreadNote(1)
    private lazy var n2 = unreadNote(2)
    private lazy var q = questionCard()
    private var page: [InboxItem] { [n1, n2, q] }

    private func unreadNote(_ number: Int) -> InboxItem {
        var item = note(number)
        item.unread = true
        return item
    }

    private func layout(_ items: [InboxItem], top: Double, height: Double = 200,
                        cardHeight: Double = 200) -> RequestReadLayout {
        let markers = items.enumerated().map { index, item in
            let y = Double(index) * cardHeight
            return RequestReadLayout.Marker(owner: item.id, name: item.id, top: y, bottom: y + cardHeight)
        }
        return RequestReadLayout(members: items.map(\.id), markers: markers, requestTop: 0,
                                 top: top, bottom: top + height)
    }

    private func scroll(to top: Double, settled: Bool = true) {
        store.updateVisitNoteVisibility(for: store.noteVisit!.id, layout: layout(page, top: top), canMarkSeen: settled)
    }

    private func answer() async {
        form(q).setText("Proceed", question: 0)
        await check(send(), .finished)
        let submission = await backend.submissions.last
        XCTAssertEqual(submission?.action, "send")
        XCTAssertEqual(submission?.answers, [AnswerItem(q: 0, text: "Proceed")])
    }

    func testAnswerWithoutVisibilityLeavesBothNotesUnreadAndConfirmsSend() async {
        await open(page, hold: false)
        await answer()
        await assertSent(["q"])
        await assertNoteBatches([])
        XCTAssertEqual(store.state.inbox, [n1, n2])
        XCTAssertEqual(store.noteVisit?.members, [n1, n2])
        XCTAssertEqual(store.sentNote?.receivedOnly, false)
    }

    func testAnswerAcknowledgesOnlyTheSecondNoteAfterScrollingBackToQuestion() async {
        await open(page, hold: false)
        scroll(to: 200)
        scroll(to: 400)
        await answer()
        await assertNoteBatches([])
        await assertSent(["n2", "q"])
        let receipt = await backend.submissions.first
        XCTAssertEqual(receipt?.answers, [AnswerItem(q: 0, sel: [0])])
        XCTAssertEqual(store.state.inbox, [n1])
        XCTAssertEqual(store.noteVisit?.members, [n1])
    }

    func testScrollingUpClearsUnseenNotesAndBatchesThemInPageOrder() async {
        await open(page, hold: false)
        scroll(to: 400)
        XCTAssertEqual(store.noteVisit?.unseenAboveNoteIDs, [n1.id, n2.id])
        scroll(to: 200)
        XCTAssertEqual(store.noteVisit?.unseenAboveNoteIDs, [n1.id])
        scroll(to: 0)
        XCTAssertEqual(store.noteVisit?.unseenAboveNoteIDs, [])
        scroll(to: 400)
        XCTAssertEqual(store.noteVisit?.unseenAboveNoteIDs, [])
        await answer()
        await assertNoteBatches([["n1", "n2"]])
        await assertSent(["q"])
        XCTAssertTrue(store.state.inbox.isEmpty)
    }

    func testInsertionAboveAnchoredQuestionAndUnsettledLayoutDoNotMarkNotesSeen() async throws {
        await open([q])
        let before = layout([q], top: 0)
        await snapshot(page)
        let inserted = layout(page, top: 0)
        let top = try XCTUnwrap(before.correction(to: inserted)?.top(in: inserted, maximum: 400))
        XCTAssertEqual(top, 400)
        scroll(to: top)
        XCTAssertEqual(store.noteVisit?.unseenAboveNoteIDs, [n1.id, n2.id])
        scroll(to: top - 71)
        XCTAssertEqual(store.noteVisit?.unseenAboveNoteIDs, [n1.id, n2.id])
        scroll(to: 200, settled: false)
        XCTAssertEqual(store.noteVisit?.unseenAboveNoteIDs, [n1.id])
        XCTAssertEqual(store.noteVisit?.seenNoteIDs, [])
        XCTAssertEqual(capture().ids, [q.id])
        scroll(to: top - 72)
        XCTAssertEqual(store.noteVisit?.seenNoteIDs, [n2.id])
    }

    func testCompactCardsAndShortViewportsScaleTheVisibilityThreshold() {
        func visible(top: Double, height: Double = 200, card: Double = 200) -> Bool {
            layout([n1], top: top, height: height, cardHeight: card).visibleNoteIDs(among: [n1.id]) == [n1.id]
        }
        XCTAssertFalse(visible(top: 37, card: 80))
        XCTAssertTrue(visible(top: 36, card: 80))
        XCTAssertFalse(visible(top: 151, height: 100))
        XCTAssertTrue(visible(top: 150, height: 100))
        XCTAssertFalse(visible(top: 0, height: 15))
        XCTAssertTrue(visible(top: 0, height: 16))
    }

    func testInteractionAboveViewportIncludesOnlyTheTouchedNote() async throws {
        let interactions: [() throws -> Void] = [
            { self.store.openNoteSlot(self.n2.id) },
            { self.form(self.n2).setText("Reply", question: 0) },
            { _ = try XCTUnwrap(self.form(self.n2).addAnnotation(start: 0, end: 1, quote: "M", note: "Why?")) }
        ]
        for interact in interactions {
            await open(page)
            scroll(to: 400)
            try interact()
            scroll(to: 400)
            XCTAssertEqual(store.noteVisit?.unseenAboveNoteIDs, [n1.id])
            XCTAssertEqual(capture().ids, [n2.id, q.id])
        }
    }

    func testOtherIntentsAndCancelSummaryExcludeUnseenSibling() async {
        await open(page, hold: false)
        // Mount even the untouched composer so the summary must filter by eligibility.
        _ = form(n1)
        form(n2).setText("Reply", question: 0)
        _ = form(q)
        for intent in [RequestPageIntent.preset("Proceed"), .armed, .retry(clientMsgId: "previous")] {
            XCTAssertEqual(capture(intent).ids, [n2.id, q.id])
        }
        let batch = capture(.cancel)
        XCTAssertEqual(batch.ids, [n2.id, q.id])
        let summary = store.discardSummary(for: batch)
        XCTAssertEqual(summary.noteCount, 1)
        XCTAssertEqual(summary.questionCount, 1)
        XCTAssertEqual(summary.counts, [.noteReplies: 1])
        let result = await store.cancelPage(batch)
        XCTAssertTrue(result.failures.isEmpty)
        await assertSent(["n2", "q"])
        await assertNoteBatches([])
        XCTAssertEqual(store.state.inbox, [n1])
    }

    func testAllReceivedBatchesBothNotesWithoutVisibilityOnNoteOnlyPage() async {
        await open([n1, n2], hold: false)
        await check(send(), .finished)
        await assertNoteBatches([["n1", "n2"]])
        await assertSent([])
        XCTAssertEqual(store.receipt?.receivedOnly, true)
    }

    func testArrowNavigationPreservesSeenNotesAcrossRoundTripAndClearsOnExit() async {
        let other = groupNote("other", at: 20, macId: mac, agentKey: "codex:other")
        await open([n2, q, other], hold: false)
        store.updateVisitNoteVisibility(for: store.noteVisit!.id, layout: layout([n2, q], top: 0), canMarkSeen: true)
        XCTAssertEqual(store.noteVisit?.seenNoteIDs, [n2.id])

        store.switchRequest(from: n2.id, direction: -1)
        XCTAssertEqual(store.noteVisit?.id, other.id)
        // An older note hydrates into the inactive row, changing its anchor from n2 to n1.
        await snapshot([n1, n2, q, other])
        store.switchRequest(from: other.id, direction: 1)
        XCTAssertEqual(store.noteVisit?.id, n1.id)
        XCTAssertEqual(store.noteVisit?.seenNoteIDs, [n2.id])

        store.inboxPath = []
        store.openFromList(n1.id)
        XCTAssertEqual(store.noteVisit?.seenNoteIDs, [])
    }

    func testPendingTrailingQuestionWebBodyDoesNotBlockSettledNotesAboveIt() async {
        await open(page, hold: false)
        store.updateVisitNoteVisibility(
            for: store.noteVisit!.id, layout: layout(page, top: 0), canMarkSeen: true, pendingWebIDs: [q.id]
        )
        XCTAssertEqual(store.noteVisit?.seenNoteIDs, [n1.id])

        await open(page, hold: false)
        store.updateVisitNoteVisibility(
            for: store.noteVisit!.id, layout: layout(page, top: 0), canMarkSeen: true, pendingWebIDs: [n1.id]
        )
        XCTAssertEqual(store.noteVisit?.seenNoteIDs, [])
    }

    func testZeroEligibleMixedCancelKeepsQuestionDiscardSummaryAndLeavesUnseenNotes() async throws {
        await open(page, hold: false)
        form(q).setText("Draft answer", question: 0)
        form(q).directive = .away
        store.bindProjectPicker(for: store.noteVisit!.id)
        let picker = try XCTUnwrap(store.projectPicker(for: store.noteVisit!.id))
        picker.beginAdd()
        picker.addText = "Pending todo"
        let batch = capture(.cancel)
        XCTAssertEqual(batch.ids, [q.id])
        let summary = store.discardSummary(for: batch)
        XCTAssertEqual(summary.questionCount, 1)
        XCTAssertEqual(summary.noteCount, 0)
        XCTAssertEqual(summary.counts, [.answerText: 1, .armedInstruction: 1, .addTodoDraft: 1])
        let result = await store.cancelPage(batch)
        XCTAssertTrue(result.failures.isEmpty)
        await assertSent(["q"])
        await assertNoteBatches([])
        XCTAssertEqual(store.state.inbox, [n1, n2])
        XCTAssertEqual(picker.addText, "")
        XCTAssertFalse(store.hasTodoDraft(for: n1.id))
    }
}
