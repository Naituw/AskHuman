import XCTest
import AHCore
import AHProtocol
import AHStore

final class HistoryHeadlineTests: XCTestCase {
    private func entry(_ request: RequestView) -> HistoryEntry {
        let now = Date()
        return HistoryEntry(
            id: request.id, macId: "mac", macName: "Mac", request: request, outcome: .answered,
            receivedAt: now, finishedAt: now
        )
    }

    func testANoteHeadlineComesFromItsFirstMarkdownLine() {
        var request = sampleAsk(text: " \n\n## Retry **reads**\nKeep writes as they are.", options: ["Received"])
        request.ask?.isNote = true
        request.ask?.questions[0].text = ""
        XCTAssertEqual(entry(request).headline, "Retry reads")
    }

    func testAnAttachmentOnlyNoteUsesTheFileName() {
        var request = sampleAsk(text: "", options: ["Received"])
        request.ask?.isNote = true
        request.ask?.questions[0].text = ""
        request.ask?.message.files = [AssetRef(assetId: "logs", name: "logs.txt", size: 20, mime: "text/plain", isImage: false)]
        XCTAssertEqual(entry(request).headline, "logs.txt")
    }

    func testAnOrdinaryRequestWithoutAMessageStillUsesItsQuestion() {
        XCTAssertEqual(entry(sampleAsk(text: "")).headline, "Pick one")
    }
}
