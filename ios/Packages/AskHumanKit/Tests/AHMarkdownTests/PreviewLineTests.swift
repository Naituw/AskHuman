import XCTest

@testable import AHMarkdown

/// The Rust side (`src-tauri/src/preview_line.rs`) and the TypeScript side (`src/lib/previewLine.test.ts`) run the
/// same fixture, so the three languages cannot drift apart.
final class PreviewLineTests: XCTestCase {
    private struct Fixture: Decodable {
        struct Case: Decodable {
            let name: String
            let text: String
            let max: Int
            let expected: String
        }

        let maxChars: Int
        let cases: [Case]
    }

    private static func fixture() throws -> Fixture {
        var url = URL(fileURLWithPath: #filePath)
        for _ in 0..<5 { url.deleteLastPathComponent() }  // AHMarkdownTests, Tests, AskHumanKit, Packages, ios
        url.appendPathComponent("Fixtures/preview-line/cases.json")
        return try JSONDecoder().decode(Fixture.self, from: Data(contentsOf: url))
    }

    func testTheLimitIsTheOneOfTheSharedFixture() throws {
        XCTAssertEqual(PreviewLine.maxChars, try Self.fixture().maxChars)
    }

    func testEveryCaseOfTheSharedFixtureGivesItsPreview() throws {
        let fixture = try Self.fixture()
        XCTAssertFalse(fixture.cases.isEmpty)
        for entry in fixture.cases {
            XCTAssertEqual(PreviewLine.make(entry.text, max: entry.max), entry.expected, entry.name)
        }
    }

    /// Reading less of a long text must not change the preview, only the work it takes.
    func testStoppingEarlyGivesThePreviewOfTheWholeText() throws {
        let report = (["## Summary"] + (0..<400).map { "- step \($0) finished and **checked**" }).joined(separator: "\n")
        let texts = [report] + (try Self.fixture().cases.map(\.text))
        for text in texts {
            for max in [1, 5, 20, 100] {
                XCTAssertEqual(
                    PreviewLine.make(text, max: max),
                    PreviewLine.clip(PreviewLine.flatten(text), max: max),
                    "max \(max) for \(text.debugDescription)"
                )
            }
        }
    }

    func testALongTextIsReadOnlyAsFarAsThePreviewNeeds() {
        let lines = (0..<5_000).map { "line \($0)" }.joined(separator: "\n")
        let read = PreviewLine.flatten(lines, stopAfter: 10).unicodeScalars.count
        XCTAssertTrue(read > 10 && read < 40, "\(read)")
        XCTAssertGreaterThan(PreviewLine.flatten(lines).unicodeScalars.count, 40_000)
    }

    /// A character is a Unicode scalar value, as in the other two languages, not a `Character` of Swift.
    func testACharacterIsAScalarValueNotAGraphemeCluster() {
        XCTAssertEqual(PreviewLine.make("你好，世界！再见", max: 5), "你好，世界…")
        XCTAssertEqual(PreviewLine.make("😀😀😀😀", max: 3), "😀😀😀…")
        XCTAssertEqual(PreviewLine.make("😀😀😀", max: 3), "😀😀😀")
        // A flag is two scalars (and one `Character`): it counts as two.
        XCTAssertEqual(PreviewLine.make("🇨🇳🇨🇳", max: 2), "🇨🇳…")
    }

    /// `\r\n` is one `Character` in Swift and two scalars in the others: it must still end one line, not none.
    func testAWindowsLineBreakEndsALine() {
        XCTAssertEqual(PreviewLine.make("## Title\r\nthe body\r\n\r\n- an item"), "Title the body an item")
        XCTAssertEqual(PreviewLine.make("one\rtwo"), "one two")
    }
}
