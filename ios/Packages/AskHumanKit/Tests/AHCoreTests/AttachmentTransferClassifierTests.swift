import Foundation
import UniformTypeIdentifiers
import XCTest
@testable import AHCore

final class AttachmentTransferClassifierTests: XCTestCase {
    func testScreenshotDragAndPasteClassifyAsImage() {
        let descriptor = AttachmentTransferDescriptor(
            typeIdentifiers: [UTType.png.identifier],
            suggestedName: nil,
            canLoadUIImage: true
        )
        XCTAssertEqual(
            AttachmentTransferClassifier.classify(descriptor, source: .drop),
            .image(typeIdentifier: UTType.png.identifier)
        )
        XCTAssertEqual(
            AttachmentTransferClassifier.classify(descriptor, source: .paste),
            .image(typeIdentifier: UTType.png.identifier)
        )
    }

    func testConcreteImagePreferredOverGenericImage() {
        let descriptor = AttachmentTransferDescriptor(
            typeIdentifiers: [UTType.image.identifier, "com.apple.uikit.image", UTType.heic.identifier],
            suggestedName: "IMG_0042"
        )
        XCTAssertEqual(
            AttachmentTransferClassifier.classify(descriptor, source: .drop),
            .image(typeIdentifier: UTType.heic.identifier)
        )
    }

    func testVideoDragClassifiesAsVideo() {
        let descriptor = AttachmentTransferDescriptor(
            typeIdentifiers: [UTType.movie.identifier, UTType.quickTimeMovie.identifier],
            suggestedName: "Clip"
        )
        XCTAssertEqual(
            AttachmentTransferClassifier.classify(descriptor, source: .drop),
            .video(typeIdentifier: UTType.quickTimeMovie.identifier)
        )
    }

    func testSafariLinkedImageDragAndCopyImagePasteClassifyAsImage() {
        let dragWithLink = AttachmentTransferDescriptor(
            typeIdentifiers: [UTType.png.identifier, UTType.url.identifier, UTType.utf8PlainText.identifier],
            suggestedName: "diagram.png"
        )
        XCTAssertEqual(
            AttachmentTransferClassifier.classify(dragWithLink, source: .drop),
            .image(typeIdentifier: UTType.png.identifier)
        )

        let copyImageFromSafari = AttachmentTransferDescriptor(
            typeIdentifiers: [UTType.jpeg.identifier, UTType.url.identifier],
            suggestedName: nil
        )
        XCTAssertEqual(
            AttachmentTransferClassifier.classify(copyImageFromSafari, source: .paste),
            .image(typeIdentifier: UTType.jpeg.identifier)
        )
    }

    func testRichTextSelectionWithImagePasteStaysText() {
        let richSelection = AttachmentTransferDescriptor(
            typeIdentifiers: [UTType.html.identifier, UTType.utf8PlainText.identifier, UTType.png.identifier],
            suggestedName: nil
        )
        XCTAssertEqual(
            AttachmentTransferClassifier.classify(richSelection, source: .paste),
            .text
        )

        let multiItemBatch = [
            AttachmentTransferDescriptor(typeIdentifiers: [UTType.utf8PlainText.identifier]),
            AttachmentTransferDescriptor(typeIdentifiers: [UTType.png.identifier]),
        ]
        XCTAssertEqual(
            AttachmentTransferClassifier.classifyBatch(multiItemBatch, source: .paste),
            .text
        )
    }

    func testPlainTextAndWebURLStayText() {
        let plainText = AttachmentTransferDescriptor(
            typeIdentifiers: [UTType.utf8PlainText.identifier],
            suggestedName: nil
        )
        XCTAssertEqual(AttachmentTransferClassifier.classify(plainText, source: .drop), .text)
        XCTAssertEqual(AttachmentTransferClassifier.classify(plainText, source: .paste), .text)

        let webLinkWithDotInTitle = AttachmentTransferDescriptor(
            typeIdentifiers: [UTType.url.identifier, UTType.utf8PlainText.identifier],
            suggestedName: "Release v2.0"
        )
        XCTAssertEqual(AttachmentTransferClassifier.classify(webLinkWithDotInTitle, source: .drop), .text)
        XCTAssertEqual(AttachmentTransferClassifier.classify(webLinkWithDotInTitle, source: .paste), .text)
    }

    func testTextFileFromFilesAppAndFilePromiseClassifyAsFile() {
        let filesAppTextDrop = AttachmentTransferDescriptor(
            typeIdentifiers: [UTType.plainText.identifier],
            suggestedName: "notes.txt",
            hasOpenInPlaceFile: true
        )
        XCTAssertEqual(
            AttachmentTransferClassifier.classify(filesAppTextDrop, source: .drop),
            .file(typeIdentifier: UTType.plainText.identifier)
        )

        let filesAppTextPaste = AttachmentTransferDescriptor(
            typeIdentifiers: [UTType.fileURL.identifier, UTType.plainText.identifier],
            suggestedName: "notes.txt",
            hasFileURL: true
        )
        XCTAssertEqual(
            AttachmentTransferClassifier.classify(filesAppTextPaste, source: .paste),
            .file(typeIdentifier: UTType.plainText.identifier)
        )

        let promisedMarkdown = AttachmentTransferDescriptor(
            typeIdentifiers: ["net.daringfireball.markdown", UTType.data.identifier],
            suggestedName: "README.md"
        )
        XCTAssertEqual(
            AttachmentTransferClassifier.classify(promisedMarkdown, source: .drop),
            .file(typeIdentifier: "net.daringfireball.markdown")
        )
    }

    func testBinaryDocumentsClassifyAsFile() {
        let pdf = AttachmentTransferDescriptor(typeIdentifiers: [UTType.pdf.identifier])
        XCTAssertEqual(
            AttachmentTransferClassifier.classify(pdf, source: .drop),
            .file(typeIdentifier: UTType.pdf.identifier)
        )
        XCTAssertEqual(
            AttachmentTransferClassifier.classify(pdf, source: .paste),
            .file(typeIdentifier: UTType.pdf.identifier)
        )
    }

    func testMultiImagePasteBatchPreservesAllImages() {
        let batch = [
            AttachmentTransferDescriptor(typeIdentifiers: [UTType.png.identifier]),
            AttachmentTransferDescriptor(typeIdentifiers: [UTType.jpeg.identifier]),
        ]
        XCTAssertEqual(
            AttachmentTransferClassifier.classifyBatch(batch, source: .paste),
            .attachments([
                AttachmentTransferItem(index: 0, kind: .image(typeIdentifier: UTType.png.identifier)),
                AttachmentTransferItem(index: 1, kind: .image(typeIdentifier: UTType.jpeg.identifier)),
            ])
        )
    }

    func testPasteboardTypePreflightCheck() {
        XCTAssertTrue(AttachmentTransferClassifier.pasteboardContainsAttachmentTypes([[UTType.png.identifier]]))
        XCTAssertTrue(AttachmentTransferClassifier.pasteboardContainsAttachmentTypes([[UTType.pdf.identifier]]))
        XCTAssertTrue(AttachmentTransferClassifier.pasteboardContainsAttachmentTypes([[UTType.fileURL.identifier, UTType.plainText.identifier]]))
        XCTAssertFalse(AttachmentTransferClassifier.pasteboardContainsAttachmentTypes([[UTType.utf8PlainText.identifier]]))
        XCTAssertFalse(AttachmentTransferClassifier.pasteboardContainsAttachmentTypes([[UTType.url.identifier, UTType.utf8PlainText.identifier]]))
        XCTAssertFalse(AttachmentTransferClassifier.pasteboardContainsAttachmentTypes(nil))
    }

    func testFilenameResolution() {
        XCTAssertEqual(AttachmentTransferClassifier.resolvedImageFilename(suggestedName: nil), "Photo.jpg")
        XCTAssertEqual(AttachmentTransferClassifier.resolvedImageFilename(suggestedName: "Screenshot 1.png"), "Screenshot 1.jpg")
        XCTAssertEqual(AttachmentTransferClassifier.resolvedImageFilename(suggestedName: "IMG_1234"), "IMG_1234.jpg")
        XCTAssertEqual(
            AttachmentTransferClassifier.resolvedFileFilename(url: URL(fileURLWithPath: "/tmp/report.pdf"), suggestedName: "ignored", typeIdentifier: UTType.pdf.identifier),
            "report.pdf"
        )
        XCTAssertEqual(
            AttachmentTransferClassifier.resolvedFileFilename(url: nil, suggestedName: "report", typeIdentifier: UTType.pdf.identifier),
            "report.pdf"
        )
        XCTAssertEqual(
            AttachmentTransferClassifier.resolvedFileFilename(url: nil, suggestedName: nil, typeIdentifier: UTType.pdf.identifier),
            "Attachment.pdf"
        )
    }
}
