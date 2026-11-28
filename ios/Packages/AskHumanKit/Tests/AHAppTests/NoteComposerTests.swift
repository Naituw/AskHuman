import XCTest
import AHCore
import AHProtocol
import AHStore

@MainActor
final class NoteComposerTests: XCTestCase {
    private func form(mode: NoteReplyMode, drafts: MemoryDraftStore = MemoryDraftStore()) -> AnswerComposer {
        AnswerComposer(
            key: "mac/note",
            ask: AskView(
                isMarkdown: true, message: MessageView(text: "The report", files: []),
                questions: [question("", "已收到")], selectOnly: true, single: true,
                annotatable: mode != .off, isNote: true, replyMode: mode.rawValue
            ),
            drafts: drafts
        )
    }

    func testAcknowledgeUsesTheOptionAndDropsAllReplyContent() throws {
        let drafts = MemoryDraftStore()
        let composer = form(mode: .interject, drafts: drafts)
        composer.setText("  \n  ", question: 0)
        XCTAssertEqual(composer.noteAction(mode: .wake, allowsAnnotations: true), .received)
        composer.setText("Keep this draft", question: 0)
        let attachment = try composer.addAttachment(name: "reply.txt", mime: "text/plain", data: Data("x".utf8), isImage: false, question: 0)
        XCTAssertNotNil(composer.addAnnotation(start: 0, end: 3, quote: "The", note: "Why?"))
        composer.flush()

        let off = form(mode: .off, drafts: drafts)
        XCTAssertEqual(off.answers[0].text, "Keep this draft")
        XCTAssertEqual(off.answers[0].attachments, [attachment])
        XCTAssertEqual(off.annotations.count, 1)
        let action = off.noteAction(mode: .off, allowsAnnotations: false)
        let submission = off.noteSubmission(action: action, uploads: [attachment.id: "file"], allowsAnnotations: false)
        XCTAssertEqual(action, .received)
        XCTAssertEqual(submission.answers, [AnswerItem(q: 0, sel: [0])])
        XCTAssertTrue(submission.annotations.isEmpty)
        XCTAssertFalse(submission.wake)
    }

    func testInterjectAndWakeUseNoSelection() throws {
        let composer = form(mode: .interject)
        let photo = try composer.addAttachment(name: "reply.png", mime: "image/png", data: Data([0]), isImage: true, question: 0)
        let file = try composer.addAttachment(name: "reply.txt", mime: "text/plain", data: Data([1]), isImage: false, question: 0)
        XCTAssertEqual(composer.noteAction(mode: .interject, allowsAnnotations: true), .interject)
        composer.setText("  Follow-up  ", question: 0)
        XCTAssertNotNil(composer.addAnnotation(start: 0, end: 3, quote: "The", note: "Why?"))

        for (mode, expectedAction, wake) in [(NoteReplyMode.interject, AnswerComposer.NoteAction.interject, false), (.wake, .wake, true)] {
            let action = composer.noteAction(mode: mode, allowsAnnotations: true)
            let submission = composer.noteSubmission(
                action: action, uploads: [photo.id: "image-upload", file.id: "file-upload"], allowsAnnotations: true
            )
            XCTAssertEqual(action, expectedAction)
            XCTAssertEqual(submission.answers, [AnswerItem(q: 0, text: "Follow-up", images: ["image-upload"], files: ["file-upload"])])
            XCTAssertEqual(submission.annotations, [AnnotationItem(quote: "The", note: "Why?")])
            XCTAssertEqual(submission.wake, wake)
        }
    }

    func testAnAnnotationByItselfIsAReplyWhenAnnotationsAreOffered() {
        let composer = form(mode: .interject)
        XCTAssertNotNil(composer.addAnnotation(start: 0, end: 3, quote: "The", note: "Why?"))
        XCTAssertEqual(composer.noteAction(mode: .interject, allowsAnnotations: false), .received)
        let action = composer.noteAction(mode: .interject, allowsAnnotations: true)
        let submission = composer.noteSubmission(action: action, uploads: [:], allowsAnnotations: true)
        XCTAssertEqual(action, .interject)
        XCTAssertTrue(submission.answers.isEmpty)
        XCTAssertEqual(submission.annotations, [AnnotationItem(quote: "The", note: "Why?")])
    }
}
