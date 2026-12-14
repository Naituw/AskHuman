import XCTest
import AHMarkdown

final class WideBlockHeuristicTests: XCTestCase {
    func testLanguageUsesOnlyTheFirstToken() {
        for language in [nil, "", "  ", "Text", "TXT", "plain", "plaintext", "MARKDOWN linenos", "md", "log",
                         " output\tstuff", "prompt", "quote", "note", "doc"] {
            XCTAssertTrue(WideBlockHeuristic.shouldDefaultWrap(language: language, text: "A paragraph."), "\(language ?? "nil")")
        }
        for language in ["swift", "rs", "JSON", "yaml", "sh", "sql", "diff", "javascript text", "ascii"] {
            XCTAssertFalse(WideBlockHeuristic.shouldDefaultWrap(language: language, text: "hi"))
        }
    }

    func testEntireBoxDrawingRangeIncludingTreeBranches() {
        for value in 0x2500...0x257F {
            XCTAssertFalse(wrap("before\(UnicodeScalar(value)!)after"))
        }
        XCTAssertFalse(wrap("Sources\n└── main.swift"))
        XCTAssertTrue(wrap("An arrow → and a block ▀."))
    }

    func testBordersNeedTwoCompleteLines() {
        XCTAssertFalse(wrap("  +---+===+  \r\ntext\r\n +===+ "))
        XCTAssertTrue(wrap("+---+\n| x |"))
        XCTAssertFalse(wrap("| a |\n\n| b |"))
        XCTAssertTrue(wrap("+---+\nsee | x | here"))
    }

    func testAlignmentNeedsInternalGapsOnThreeDistinctLines() {
        XCTAssertFalse(wrap("AAAAA   one\nAAA   two\nAAAAAAA   three"))
        XCTAssertFalse(wrap("NAME   AGE\na      123\nlong   4"))
        XCTAssertFalse(wrap("🍎a   x\nabc   y\nabc   z"))
        XCTAssertTrue(wrap("A   one\nAAAAAA   two\nAAAAAAAAAAA   three"))
        XCTAssertTrue(wrap("a   b   c   d\na   b\nnormal"))
        XCTAssertTrue(wrap("   indented   \n   indented   \n   indented   "))
        XCTAssertTrue(wrap("a  x\na  y\na  z"))
        XCTAssertTrue(wrap("word\t   word\nword\t   word\nword\t   word"))
        XCTAssertTrue(wrap(""))
    }

    func testAlignmentUsesTerminalColumnsForCJKHangulAndFullwidthForms() {
        // The second field starts at display column 19 on every line.
        XCTAssertFalse(wrap("ID                 x\n服务名称           y\n后台任务部署名称   z"))
        XCTAssertFalse(wrap("ＩＤ               x\n서비스명           y\n后台任务部署名称   z"))
        // Equal UTF-16 offsets alone do not imply aligned fields.
        XCTAssertTrue(wrap("ID         x\n服务名称       y\n后台任务部署名称    z"))
    }

    func testClipboardMarkdownPreservesLiteralEntities() {
        let source = "| Value |\n| --- |\n| &amp;copy; &amp; &amp;#65; |"
        guard case .table(let table) = MarkdownParser.parse(source).first else { return XCTFail("table") }
        let markdown = WideBlockHeuristic.markdownTable(from: table)
        XCTAssertTrue(markdown.contains("| &amp;copy; & &amp;#65; |"))
        XCTAssertEqual(MarkdownParser.parse(markdown), [.table(table)])
    }

    func testMarkdownTablePreservesStructureAndInlineMarkup() {
        let source = "| A | B | C |\n| --- | :---: | ---: |\n| **bold** | `x` | [site](https://example.org) |"
        guard case .table(var table) = MarkdownParser.parse(source).first else { return XCTFail("table") }
        table.rows.append([AttributedString("a|b\\c\nd"), AttributedString("*literal*")])
        let result = WideBlockHeuristic.markdownTable(from: table)
        XCTAssertEqual(result, """
        | A | B | C |
        | --- | :---: | ---: |
        | **bold** | `x` | [site](<https://example.org>) |
        | a\\|b\\\\c<br>d | \\*literal\\* |  |
        """)
        XCTAssertEqual(WideBlockHeuristic.markdownTable(from: MarkdownTable(header: [], rows: [], alignments: [])), "")
    }

    func testHeaderOnlyTableAndCodeContainingBackticksRoundTrip() {
        var code = AttributedString("`a|b`")
        code[AttributeScopes.FoundationAttributes.InlinePresentationIntentAttribute.self] = .code
        let table = MarkdownTable(header: [code], rows: [], alignments: [])
        let markdown = WideBlockHeuristic.markdownTable(from: table)
        XCTAssertEqual(markdown, "| `` `a\\|b` `` |\n| --- |")
        guard case .table(let parsed) = MarkdownParser.parse(markdown).first else { return XCTFail("table") }
        XCTAssertEqual(parsed.header, table.header)
    }

    private func wrap(_ text: String) -> Bool {
        WideBlockHeuristic.shouldDefaultWrap(language: "text", text: text)
    }
}
