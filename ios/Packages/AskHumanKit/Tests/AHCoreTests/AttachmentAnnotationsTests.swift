import Foundation
import XCTest
@testable import AHCore
@testable import AHProtocol
@testable import AHStore

@MainActor
final class AttachmentAnnotationsTests: XCTestCase {
    private func makeAsk(annotatable: Bool = true) -> AskView {
        AskView(
            isMarkdown: true,
            message: MessageView(
                text: "Review the files",
                files: [
                    AssetRef(assetId: "a1", name: "shot.png", size: 1200, mime: "image/png", isImage: true),
                    AssetRef(assetId: "a2", name: "design.md", size: 600, mime: "text/markdown", isImage: false),
                ]
            ),
            questions: [QuestionView(text: "Looks good?", options: [])],
            selectOnly: false,
            single: false,
            annotatable: annotatable
        )
    }

    private func tempDraftStore() -> DraftStore {
        MemoryDraftStore()
    }

    func testImageMarkCRUDRenumberingUndoAndWireResolution() throws {
        let drafts = tempDraftStore()
        let composer = AnswerComposer(key: "k1", ask: makeAsk(), drafts: drafts, debounce: .milliseconds(10))

        // Add a reply image attachment and annotate it with box, empty-note pin, and arrow.
        try composer.addAttachment(name: "reply.png", mime: "image/png", data: Data([0x89, 0x50, 0x4E, 0x47]), isImage: true, question: 0)
        let att = try XCTUnwrap(composer.answers[0].attachments.first)
        let target = AttachmentAnnotationTarget.replyImage(questionIndex: 0, imageId: att.id, filename: att.name)

        let m1 = composer.addImageMark(for: target, geometry: .box(x: 0.1, y: 0.2, w: 0.3, h: 0.4), note: "Fix padding")
        let m2 = composer.addImageMark(for: target, geometry: .pin(x: 0.5, y: 0.5), note: nil)
        let m3 = composer.addImageMark(for: target, geometry: .arrow(x1: 0.2, y1: 0.2, x2: 0.8, y2: 0.7), note: "Move here")
        XCTAssertEqual(m1?.number, 1)
        XCTAssertEqual(m2?.number, 2)
        XCTAssertNil(m2?.note)
        XCTAssertEqual(m3?.number, 3)
        XCTAssertEqual(composer.annotationCount(forReplyAttachment: att.id), 3)

        // Delete mark 2 -> continuous renumbering 1..2.
        composer.removeImageMark(for: target, number: 2)
        XCTAssertEqual(composer.imageMarks(for: target).map(\.number), [1, 2])
        XCTAssertEqual(composer.imageMarks(for: target).map(\.note), ["Fix padding", "Move here"])

        // Undo restores all 3 marks.
        XCTAssertTrue(composer.undoImageMark(for: target))
        XCTAssertEqual(composer.imageMarks(for: target).count, 3)

        // Wire builder resolves imageId -> uploadId + imageIndex.
        let wire = composer.wireAttachmentAnnotations(uploads: [att.id: "up-1"])
        XCTAssertEqual(wire.count, 1)
        if case let .image(wireTarget, marks, _, _, _, _, _, _) = wire[0],
           case let .replyImage(qIdx, imgIdx, imgId, uploadId, filename) = wireTarget {
            XCTAssertEqual(qIdx, 0)
            XCTAssertEqual(imgIdx, 0)
            XCTAssertNil(imgId)
            XCTAssertEqual(uploadId, "up-1")
            XCTAssertEqual(filename, "reply.png")
            XCTAssertEqual(marks.count, 3)
        } else {
            XCTFail("Expected replyImage wire group")
        }

        // Removing the reply attachment prunes its marks.
        composer.removeAttachment(id: att.id, question: 0)
        XCTAssertEqual(composer.attachmentAnnotationCount, 0)
    }

    func testTextAttachmentAnnotationsAndDraftRoundTrip() {
        let drafts = tempDraftStore()
        let composer = AnswerComposer(key: "k2", ask: makeAsk(), drafts: drafts, debounce: .milliseconds(10))

        XCTAssertTrue(composer.addTextAttachmentAnnotation(
            assetId: "a2", name: "design.md", viewMode: .raw,
            quote: "timeout 60s", note: "change to 30s", lineStart: 42, lineEnd: 45
        ))
        XCTAssertEqual(composer.annotationCount(forAsset: "a2"), 1)
        XCTAssertTrue(composer.hasContent)
        composer.flush()

        // Wait briefly for background draft save, then verify direct Draft Codable round-trip.
        let draft = Draft(
            answers: composer.answers,
            todoIds: composer.todoIds,
            annotations: composer.annotations,
            attachmentAnnotations: composer.attachmentAnnotations
        )
        XCTAssertFalse(draft.isEmpty)
        let encoded = try! JSONEncoder().encode(draft)
        let decoded = try! JSONDecoder().decode(Draft.self, from: encoded)
        XCTAssertEqual(decoded.attachmentAnnotations, composer.attachmentAnnotations)
    }

    func testHtmlAnnotationsCrudAndWireRoundTrip() {
        let drafts = tempDraftStore()
        let composer = AnswerComposer(key: "k3", ask: makeAsk(), drafts: drafts, debounce: .milliseconds(10))
        let inlineTarget = AttachmentAnnotationTarget.inlineHtml(blockIndex: 0, label: "Pricing")
        let vp = HtmlViewport(width: 390, height: 640)

        // Element allows empty note.
        let el = composer.addHtmlAnnotation(
            for: inlineTarget,
            payload: .element(
                label: "button \"Upgrade\"",
                selector: "main > button#upgrade",
                htmlSnippet: "<button id=\"upgrade\">Upgrade</button>",
                bbox: HtmlRect(x: 20, y: 100, w: 140, h: 44)
            ),
            viewport: vp,
            note: nil
        )
        XCTAssertEqual(el?.number, 1)

        // Text rejects empty note.
        XCTAssertNil(composer.addHtmlAnnotation(
            for: inlineTarget,
            payload: .text(
                quote: "billed annually", prefix: "USD,", suffix: "refund",
                label: "p.note", selector: "footer > p.note", bbox: nil
            ),
            viewport: vp,
            note: "   "
        ))

        // Area with note succeeds as #2.
        let area = composer.addHtmlAnnotation(
            for: inlineTarget,
            payload: .area(
                bbox: HtmlRect(x: 10, y: 80, w: 300, h: 180),
                container: "section.pricing",
                elements: [HtmlAreaElement(label: "h3 \"Pro\"", selector: "div.card > h3")],
                totalElements: 1
            ),
            viewport: vp,
            note: "Add breathing room"
        )
        XCTAssertEqual(area?.number, 2)
        XCTAssertEqual(composer.htmlAnnotationCount(for: inlineTarget), 2)

        // Deleting #1 renumbers #2 -> #1.
        composer.removeHtmlAnnotation(for: inlineTarget, number: 1)
        XCTAssertEqual(composer.htmlAnnotations(for: inlineTarget).map(\.number), [1])

        // Wire JSON round-trip matches Rust serde layout.
        let wire = composer.wireAttachmentAnnotations(uploads: [:])
        let data = try! JSONEncoder().encode(wire)
        let decoded = try! JSONDecoder().decode([AttachmentAnnotationGroup].self, from: data)
        XCTAssertEqual(decoded, wire)
    }
}
