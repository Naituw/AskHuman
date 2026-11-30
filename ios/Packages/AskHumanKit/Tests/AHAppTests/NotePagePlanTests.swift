import XCTest
import AHCore
import AHProtocol

@MainActor
final class NotePagePlanTests: XCTestCase {
    func testBarAndStepsUseEachCardsCurrentModeAndAnnotationAllowance() throws {
        var reply = groupNote("one", at: 1), wake = groupNote("two", at: 2)
        var forbidden = groupNote("three", at: 3), off = groupNote("four", at: 4)
        reply.view?.ask?.replyMode = "interject"
        wake.view?.ask?.replyMode = "interject"
        wake.state = .failed(clientMsgId: "rejected", reason: "needsWake")
        forbidden.view?.ask?.replyMode = "wake"
        off.view?.ask?.replyMode = "off"
        let items = [off, forbidden, wake, reply]
        let drafts = MemoryDraftStore()
        var forms: [String: AnswerComposer] = [:]
        for item in items {
            let form = AnswerComposer(key: item.id, ask: try XCTUnwrap(item.view?.ask), drafts: drafts)
            form.addAnnotation(start: 0, end: 1, quote: "M", note: "On this card")
            forms[item.id] = form
        }
        func plan(_ items: [InboxItem]) -> NotePagePlan {
            NotePagePlan(members: items, composer: { forms[$0.id] }, allowsAnnotations: { $0.id != forbidden.id })
        }
        let page = plan(items)
        XCTAssertEqual(page.steps.map(\.id), [reply.id, wake.id, forbidden.id, off.id])
        XCTAssertEqual(page.steps.map(\.action), [.interject, .wake, .received, .received])
        XCTAssertEqual(page.action, .wake)
        XCTAssertTrue(page.isAll)
        XCTAssertTrue(page.needsWakeConsent)
        XCTAssertEqual(page.annotationCount, 2)
        XCTAssertFalse(page.isPreparingAttachments)
        XCTAssertNil(page.uploadProgress)
        XCTAssertEqual(plan([reply, off]).action, .interject)
        XCTAssertEqual(plan([off, forbidden]).action, .received)

        let uploading = try XCTUnwrap(forms[wake.id])
        uploading.isSending = true
        uploading.uploadProgress = 0.75
        forbidden.state = .sending(clientMsgId: "received", since: forbidden.receivedAt)
        forms[off.id]?.setAttachmentPreparation(UUID(), active: true)
        let busy = plan([wake, forbidden, reply, off])
        XCTAssertEqual(busy.steps.map(\.id), [reply.id, off.id])
        XCTAssertEqual(busy.action, .interject)
        XCTAssertFalse(busy.needsWakeConsent)
        XCTAssertEqual(busy.annotationCount, 2)
        XCTAssertTrue(busy.isPreparingAttachments)
        XCTAssertEqual(busy.uploadProgress, 0.75)
        let single = plan([wake])
        XCTAssertTrue(single.steps.isEmpty)
        XCTAssertFalse(single.isAll)
        XCTAssertEqual(single.action, uploading.noteAction(mode: .wake, allowsAnnotations: true))
    }
}
