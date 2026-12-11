import XCTest
@testable import AHMarkdown

final class FindLeavesTests: XCTestCase {
    private func leaves(_ markdown: String) -> [FindLeaf] {
        MarkdownBlock.findLeaves(of: MarkdownParser.parse(markdown))
    }

    func testTheBlocksOfADocumentAreLeavesInReadingOrder() {
        let found = leaves("""
        # Title

        First paragraph with `code` in it.

        ```swift
        let x = 1
        ```

        Last one.
        """)
        XCTAssertEqual(found.map(\.path), [[0], [1], [2], [3]])
        XCTAssertEqual(found.map(\.text), ["Title", "First paragraph with code in it.", "let x = 1", "Last one."])
        XCTAssertEqual(found.map(\.collapsesWhitespace), [true, true, false, true], "code is searched as it is written")
    }

    func testAListItemsBlocksAreBelowTheListAndTheItem() {
        let found = leaves("""
        - one
        - two
          - nested
        """)
        XCTAssertEqual(found.map(\.text), ["one", "two", "nested"])
        // [list, item, block] and, for the list inside the second item, [list, item, block, item, block].
        XCTAssertEqual(found.map(\.path), [[0, 0, 0], [0, 1, 0], [0, 1, 1, 0, 0]])
    }

    func testAQuotesBlocksAreBelowTheQuote() {
        let found = leaves("""
        > quoted

        after
        """)
        XCTAssertEqual(found.map(\.path), [[0, 0], [1]])
        XCTAssertEqual(found.map(\.text), ["quoted", "after"])
    }

    func testATableHasALeafForEveryCell() {
        let found = leaves("""
        | name | size |
        |:--|--:|
        | a | 1 |
        | b | 2 |
        """)
        XCTAssertEqual(found.map(\.text), ["name", "size", "a", "1", "b", "2"])
        XCTAssertEqual(found.map(\.path), [[0, 0, 0], [0, 0, 1], [0, 1, 0], [0, 1, 1], [0, 2, 0], [0, 2, 1]])
    }

    func testAPictureIsItsDescriptionAndARuleIsNothing() {
        let found = leaves("""
        ![the chart](chart.png)

        ---

        end
        """)
        XCTAssertEqual(found.map(\.text), ["the chart", "end"])
        XCTAssertEqual(found.map(\.path), [[0], [2]])
    }

    func testAnEmptyDocumentHasNoLeaves() {
        XCTAssertEqual(leaves(""), [])
    }
}
