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

    func testLocalAndMacHistoryUseTheSameNoteTitle() throws {
        var request = sampleAsk(text: "Finished", options: ["Received"])
        request.ask!.isNote = true
        for marked in [false, true] {
            request.ask!.awayReport = marked
            let stored = try AHJSON.value(HistoryEntry.self, from: AHJSON.tree(entry(request)))
            let exchange = SessionExchange(id: "r", at: 1, channel: "away", message: "Finished", qs: [], isNote: true, awayReport: marked)
            let title = marked ? "Away report" : "Note"
            XCTAssertEqual(stored.request.ask?.noteTitle.key, title)
            XCTAssertEqual(exchange.noteTitle.key, title)
        }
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
