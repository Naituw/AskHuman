import XCTest

@testable import AHProtocol

/// The Rust side (`attachment_preview/limits.rs`) runs the same fixture, so the two platforms
/// cannot drift apart.
final class PreviewLimitsTests: XCTestCase {
    private static func table() throws -> [String: Any] {
        var url = URL(fileURLWithPath: #filePath)
        for _ in 0..<5 { url.deleteLastPathComponent() }  // AHProtocolTests, Tests, AskHumanKit, Packages, ios
        url.appendPathComponent("Fixtures/preview-limits/cases.json")
        return try JSONSerialization.jsonObject(with: Data(contentsOf: url)) as! [String: Any]
    }

    func testConstantsMatchTheSharedTable() throws {
        let limits = try XCTUnwrap(Self.table()["limits"] as? [String: Int])
        XCTAssertEqual(PreviewLimits.sourceBytes, limits["sourceBytes"])
        XCTAssertEqual(PreviewLimits.sourceLines, limits["sourceLines"])
        XCTAssertEqual(PreviewLimits.renderBytes, limits["renderBytes"])
        XCTAssertEqual(PreviewLimits.renderLines, limits["renderLines"])
        XCTAssertEqual(PreviewLimits.diffLineBytes, limits["diffLineBytes"])
        XCTAssertEqual(PreviewLimits.htmlElements, limits["htmlElements"])
    }

    func testAnythingDeliverableIsViewableInTheApp() {
        XCTAssertEqual(PreviewLimits.sourceBytes, Wire.maxAssetBytes, "a file that reaches this device must be readable here")
    }

    func testDecisionsMatchTheSharedCases() throws {
        let cases = try XCTUnwrap(Self.table()["decide"] as? [[String: Any]])
        XCTAssertFalse(cases.isEmpty)
        for entry in cases {
            let name = entry["name"] as! String
            let kind = try XCTUnwrap(PreviewLimits.Kind(rawValue: entry["kind"] as! String), name)
            let measure = PreviewLimits.Measure(
                bytes: entry["bytes"] as! Int, lines: entry["lines"] as! Int,
                elements: entry["elements"] as! Int, longestLine: entry["longestLine"] as! Int
            )
            XCTAssertEqual(PreviewLimits.decide(kind, measure).rawValue, entry["tier"] as? String, name)
        }
    }

    func testMeasurementsMatchTheSharedCases() throws {
        let cases = try XCTUnwrap(Self.table()["measure"] as? [[String: Any]])
        XCTAssertFalse(cases.isEmpty)
        for entry in cases {
            let name = entry["name"] as! String
            let data = Data((entry["text"] as! String).utf8)
            XCTAssertEqual(PreviewLimits.countLines(in: data), entry["lines"] as? Int, "\(name) lines")
            XCTAssertEqual(PreviewLimits.countElements(in: data), entry["elements"] as? Int, "\(name) elements")
            XCTAssertEqual(PreviewLimits.longestLine(in: data), entry["longestLine"] as? Int, "\(name) longest line")
        }
    }

    func testOnlyTheGatedMeasurementsAreTaken() {
        let html = Data("<p>a</p>\n".utf8)
        XCTAssertEqual(PreviewLimits.Measure(kind: .html, utf8: html).elements, 1)
        XCTAssertEqual(PreviewLimits.Measure(kind: .markdown, utf8: html).elements, 0)
        let diff = Data("ab\ncde".utf8)
        XCTAssertEqual(PreviewLimits.Measure(kind: .diff, utf8: diff).longestLine, 3)
        XCTAssertEqual(PreviewLimits.Measure(kind: .text, utf8: diff).longestLine, 0)
    }

    func testLineCountAgreesWithSplittingBytesOnNewlines() {
        // Split bytes, not characters: Swift treats "\r\n" as one character.
        for text in ["", "a", "a\n", "a\n\n", "\n", "a\r\nb", "a\nb\n", "\n\n\n", "a\r\n"] {
            let parts = Array(text.utf8).split(separator: 0x0A, omittingEmptySubsequences: false).count
            let expected = text.isEmpty ? 0 : parts - (text.utf8.last == 0x0A ? 1 : 0)
            XCTAssertEqual(PreviewLimits.countLines(in: Data(text.utf8)), expected, text.debugDescription)
        }
    }
}

final class PreviewTextTests: XCTestCase {
    private func text(_ outcome: PreviewText.Outcome) -> (String, PreviewLimits.Tier)? {
        if case let .text(text, tier) = outcome { return (text, tier) }
        return nil
    }

    func testAnOrdinaryDocumentIsRendered() throws {
        let result = try XCTUnwrap(text(PreviewText.outcome(for: Data("# Title\n".utf8), kind: .markdown)))
        XCTAssertEqual(result.0, "# Title\n")
        XCTAssertEqual(result.1, .rich)
    }

    func testAnOversizedDocumentIsShownAsItsCompleteSourceNeverAPrefix() throws {
        let source = String(repeating: "word ", count: PreviewLimits.renderBytes / 5 + 1)
        let result = try XCTUnwrap(text(PreviewText.outcome(for: Data(source.utf8), kind: .markdown)))
        XCTAssertEqual(result.1, .source)
        XCTAssertEqual(result.0, source)
    }

    func testHtmlRendersFarBeyondTheOldOneMegabyteCut() throws {
        let source = String(repeating: "<p>" + String(repeating: "x", count: 100) + "</p>\n", count: 48_000)
        XCTAssertGreaterThan(source.utf8.count, 4 * 1024 * 1024)
        let result = try XCTUnwrap(text(PreviewText.outcome(for: Data(source.utf8), kind: .html)))
        XCTAssertEqual(result.1, .rich)
        XCTAssertEqual(result.0, source)
    }

    func testHtmlWithTooManyElementsFallsBackToItsCompleteSource() throws {
        let source = String(repeating: "<i>a</i>", count: PreviewLimits.htmlElements + 1)
        let result = try XCTUnwrap(text(PreviewText.outcome(for: Data(source.utf8), kind: .html)))
        XCTAssertEqual(result.1, .source)
        XCTAssertEqual(result.0, source)
    }

    func testAWideDiffFallsBackToItsCompleteSource() throws {
        let source = "--- a/x\n+++ b/x\n@@ -1 +1 @@\n+" + String(repeating: "x", count: PreviewLimits.diffLineBytes + 1) + "\n"
        let result = try XCTUnwrap(text(PreviewText.outcome(for: Data(source.utf8), kind: .diff)))
        XCTAssertEqual(result.1, .source)
        XCTAssertEqual(result.0, source)
    }

    func testPlainTextIsCompleteUpToTheDeliveryLimit() throws {
        let line = String(repeating: "x", count: 99) + "\n"
        let source = String(repeating: line, count: PreviewLimits.sourceBytes / line.utf8.count - 1)
        let result = try XCTUnwrap(text(PreviewText.outcome(for: Data(source.utf8), kind: .text)))
        XCTAssertEqual(result.1, .source)
        XCTAssertEqual(result.0.utf8.count, source.utf8.count)
    }

    func testTooLargeOrTooLongGoesToTheSystemViewerInsteadOfBeingCut() {
        XCTAssertEqual(PreviewText.outcome(for: Data(count: PreviewLimits.sourceBytes + 1), kind: .text), .external)
        let lines = Data(String(repeating: "a\n", count: PreviewLimits.sourceLines + 1).utf8)
        XCTAssertEqual(PreviewText.outcome(for: lines, kind: .text), .external)
        XCTAssertNotEqual(PreviewText.outcome(for: Data(String(repeating: "a\n", count: PreviewLimits.sourceLines).utf8), kind: .text), .external)
    }

    func testByteOrderMarkIsNotPartOfTheText() throws {
        let result = try XCTUnwrap(text(PreviewText.outcome(for: Data([0xEF, 0xBB, 0xBF] + Array("hi".utf8)), kind: .text)))
        XCTAssertEqual(result.0, "hi")
    }

    func testFilesAreReadWhole() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let url = directory.appendingPathComponent("big.txt")
        let source = String(repeating: "x", count: PreviewLimits.sourceBytes)
        try Data(source.utf8).write(to: url)
        XCTAssertEqual(PreviewText.load(url: url, kind: .text), .text(source, tier: .source))
        try Data(count: PreviewLimits.sourceBytes + 1).write(to: url)
        XCTAssertEqual(PreviewText.load(url: url, kind: .text), .external)
        XCTAssertEqual(PreviewText.load(url: directory.appendingPathComponent("missing.txt"), kind: .text), .external)
    }

    func testPreviewHighlightsOnlyTheRequestedLinesAndEscapesAllText() {
        let text = "a&b\r\n中文 <script>\r\né\r\n</mark>"
        XCTAssertEqual(
            PreviewText.escapedForPre(text, highlighting: LineRange(start: 2, end: 3)),
            "a&amp;b\r\n<mark>中文 &lt;script>\r\né</mark>\r\n&lt;/mark>"
        )
        XCTAssertEqual(PreviewText.escapedForPre("one", highlighting: LineRange(start: 1, end: 8)), "<mark>one</mark>")
        XCTAssertEqual(PreviewText.escapedForPre("one", highlighting: LineRange(start: 2, end: 2)), "one")
    }

    func testEscapingKeepsTextInertInsidePre() {
        XCTAssertEqual(PreviewText.escapedForPre("a < b && c</pre><script>"), "a &lt; b &amp;&amp; c&lt;/pre>&lt;script>")
        XCTAssertEqual(PreviewText.escapedForPre("中文\n\t<é>"), "中文\n\t&lt;é>")
        XCTAssertEqual(PreviewText.escapedForPre(""), "")
    }
}

final class HtmlOpenTagTests: XCTestCase {
    private func head(_ html: String, _ name: String = "head") -> String? {
        HtmlOpenTag.end(of: name, in: html).map { String(html[..<$0]) }
    }

    func testFindsTheEndOfTheFirstMatchingTag() {
        XCTAssertEqual(head("<html><head><title>x</title></head>"), "<html><head>")
        XCTAssertEqual(head("<HTML><HEAD lang=\"en\" data-x='a'>rest", "head"), "<HTML><HEAD lang=\"en\" data-x='a'>")
        XCTAssertEqual(head("<!doctype html>\n<html lang=en>\n<body>", "html"), "<!doctype html>\n<html lang=en>")
    }

    func testSkipsOpeningTagsInsideComments() {
        XCTAssertEqual(head("<!-- <head> --><head>"), "<!-- <head> --><head>")
        XCTAssertNil(head("<!-- <head> --><p>x</p>"))
        XCTAssertNil(head("<!-- <head>"))
        XCTAssertEqual(head("<!--<html>--><html lang=en>", "html"), "<!--<html>--><html lang=en>")
    }

    func testAMatchIsAWholeWord() {
        XCTAssertNil(head("<header>x</header>"))
        XCTAssertNil(head("<headless>"))
        XCTAssertEqual(head("<header></header><head>"), "<header></header><head>")
        XCTAssertEqual(head("<head\n>"), "<head\n>")
        XCTAssertEqual(head("<head-x>"), "<head-x>", "a hyphen ends the word, as in the JavaScript pattern")
    }

    func testNoClosingBracketMeansNoMatch() {
        XCTAssertNil(head("<head class=\"a\""))
        XCTAssertNil(head("<head"))
        XCTAssertNil(head(""))
        XCTAssertNil(head("<p>no document tags</p>"))
    }

    func testTheIndexIsUsableOnNonAsciiDocuments() {
        let html = "<!-- 中文 --><head>é</head>"
        let end = HtmlOpenTag.end(of: "head", in: html)
        XCTAssertEqual(end.map { String(html[$0...]) }, "é</head>")
    }
}
