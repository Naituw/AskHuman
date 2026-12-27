import XCTest
import AHCore
import AHProtocol

final class HistoryAttachmentLayoutTests: XCTestCase {
    private let heic = AssetRef(assetId: "a", name: "a.heic", size: 10, mime: "image/heic", isImage: false)
    private let png = AssetRef(assetId: "b", name: "b.png", size: 20, mime: "image/png", isImage: true)
    private let text = AssetRef(assetId: "c", name: "notes.txt", size: 30, mime: "text/plain", isImage: false)

    private func exchange(_ pictures: [AssetRef]) -> SessionExchange {
        SessionExchange(id: "request", at: 0, channel: "ios", message: "", pictures: pictures, qs: [])
    }

    func testHistorySlotLeavesUnrelatedHEICInPlace() {
        var slot = png
        slot.assetId = "hp:1"
        let layout = HistoryAttachmentLayout.resolve(requestFiles: [heic, png], exchange: exchange([slot]))
        XCTAssertEqual(layout.messagePictures, [slot])
        XCTAssertEqual(layout.remainingFiles, [heic])
        XCTAssertFalse(layout.usesSavedFallback)
    }

    func testHistorySlotConsumesOnlyTheFirstMatchingName() {
        var first = png
        first.name = "shot.png"
        var second = first
        second.assetId = "second"
        var slot = first
        slot.assetId = "hp:1"
        let layout = HistoryAttachmentLayout.resolve(requestFiles: [first, heic, second], exchange: exchange([slot]))
        XCTAssertEqual(layout.remainingFiles, [heic, second])
    }

    func testHistorySlotPrefersAnImageWithTheSameNameThenAnyMatchingFile() {
        var other = text
        other.name = png.name
        var slot = png
        slot.assetId = "hp:1"
        var heicSlot = heic
        heicSlot.assetId = "hp:2"
        let layout = HistoryAttachmentLayout.resolve(requestFiles: [other, png, heic], exchange: exchange([slot, heicSlot]))
        XCTAssertEqual(layout.remainingFiles, [other])
    }

    func testSavedThumbnailUsesTheExactAssetEvenWithDuplicateNames() {
        var saved = png
        saved.assetId = "saved"
        saved.thumb = "AQID"
        let layout = HistoryAttachmentLayout.resolve(
            requestFiles: [png, text, saved, heic], exchange: nil, cachedAssetIds: [text.assetId]
        )
        XCTAssertTrue(layout.usesSavedFallback)
        XCTAssertEqual(layout.messagePictures, [saved])
        XCTAssertEqual(layout.remainingFiles, [png, text, heic])
    }

    func testCachedHEICNeedsNoSavedThumbnail() {
        let layout = HistoryAttachmentLayout.resolve(requestFiles: [heic, png], exchange: nil, cachedAssetIds: [heic.assetId])
        XCTAssertTrue(layout.usesSavedFallback)
        XCTAssertEqual(layout.messagePictures, [heic])
        XCTAssertEqual(layout.remainingFiles, [png])
    }

    func testWithoutPicturesOrCacheAllFilesStayNames() {
        let files = [png, text, heic]
        let layout = HistoryAttachmentLayout.resolve(requestFiles: files, exchange: nil)
        XCTAssertFalse(layout.usesSavedFallback)
        XCTAssertTrue(layout.messagePictures.isEmpty)
        XCTAssertEqual(layout.remainingFiles, files)
    }

    func testEmptyExchangeOverridesSavedAndCachedPictures() {
        var saved = png
        saved.thumb = "AQID"
        let layout = HistoryAttachmentLayout.resolve(
            requestFiles: [saved, heic], exchange: exchange([]), cachedAssetIds: [heic.assetId]
        )
        XCTAssertFalse(layout.usesSavedFallback)
        XCTAssertTrue(layout.messagePictures.isEmpty)
        XCTAssertEqual(layout.remainingFiles, [saved, heic])
    }
}
