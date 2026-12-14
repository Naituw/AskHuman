import XCTest
import AHCore
import AHMarkdown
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

    func testANoteHeadlineIsTheStartOfItsMessageOnOneLine() {
        var request = sampleAsk(text: " \n\n## Retry **reads**\nKeep writes as they are.", options: ["Received"])
        request.ask?.isNote = true
        request.ask?.questions[0].text = ""
        XCTAssertEqual(entry(request).headline, "Retry reads Keep writes as they are.")
    }

    func testHistoryAndInboxKeepTheSameLiteralBreak() {
        let request = sampleAsk(text: "首页<br>Home `甲<br>乙` List<T>")
        XCTAssertEqual(request.previewLine, "首页 Home 甲<br>乙 List<T>")
        XCTAssertEqual(entry(request).headline, request.previewLine)
    }

    /// A report that opens with a title of two words is headlined by what it says, not by that title.
    func testAReportIsNotHeadlinedByItsTitleAlone() {
        let request = sampleAsk(text: "## 结论\n1. 标注过（已在 dev）：\n   在 SampleApp 的 dev 分支新增了入口")
        XCTAssertEqual(entry(request).headline, "结论 1. 标注过（已在 dev）： 在 SampleApp 的 dev 分支新增了入口")
    }

    func testALongReportIsHeadlinedByItsFirstWordsOnly() {
        let report = "## Summary\n" + (0..<300).map { "- step \($0) finished" }.joined(separator: "\n")
        for note in [false, true] {
            var request = sampleAsk(text: report)
            request.ask?.isNote = note
            let headline = entry(request).headline
            XCTAssertEqual(headline.unicodeScalars.count, PreviewLine.maxChars + 1, "note: \(note)")
            XCTAssertTrue(headline.hasPrefix("Summary step 0 finished step 1 finished"), headline)
            XCTAssertTrue(headline.hasSuffix("…"), headline)
        }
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

    func testAConfirmationIsHeadlinedByItsTitle() {
        XCTAssertEqual(entry(sampleConfirm()).headline, "Run rm -rf build?")
    }
}

/// What an inbox row and a push notification carry: the same words the Mac puts in `RequestSummary.preview`.
final class RequestPreviewLineTests: XCTestCase {
    func testAMessageIsPreviewedByWhatItSaysNotByItsFirstLine() {
        let request = sampleAsk(text: "## 结论\n1. 标注过（已在 dev）：\n   在 SampleApp 的 dev 分支新增了入口")
        XCTAssertEqual(request.previewLine, "结论 1. 标注过（已在 dev）： 在 SampleApp 的 dev 分支新增了入口")
    }

    func testAMessageWithoutWordsIsPreviewedByTheFirstQuestionThatHasSome() {
        var request = sampleAsk(text: "---\n```\n```\n<br/>")
        request.ask?.questions = [
            QuestionView(text: "  ", options: []),
            QuestionView(text: "**Which** one?", options: []),
            QuestionView(text: "Another?", options: []),
        ]
        XCTAssertEqual(request.previewLine, "Which one?")
        request.ask?.questions = []
        XCTAssertEqual(request.previewLine, "")
    }

    func testAConfirmationIsPreviewedByItsSummaryAndElseByItsTitle() {
        var request = sampleConfirm()
        request.confirm?.detail.summary = "## Run\n`rm -rf build` in `/tmp/proj`"
        XCTAssertEqual(request.previewLine, "Run rm -rf build in /tmp/proj")
        request.confirm?.detail.summary = "  "
        XCTAssertEqual(request.previewLine, "Run rm -rf build?")
    }
}
