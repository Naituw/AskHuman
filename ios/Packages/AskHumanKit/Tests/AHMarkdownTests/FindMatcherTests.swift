import XCTest
@testable import AHMarkdown

final class FindMatcherTests: XCTestCase {
    private func ranges(
        _ query: String, in text: String, caseSensitive: Bool = false, collapsing: Bool = true
    ) -> [Range<Int>] {
        FindMatcher.ranges(of: query, in: text, caseSensitive: caseSensitive, collapsesWhitespace: collapsing)
    }

    func testTheCaseIsIgnoredUnlessAskedFor() {
        XCTAssertEqual(ranges("fish", in: "A Fish and fish"), [2 ..< 6, 11 ..< 15])
        XCTAssertEqual(ranges("Fish", in: "A Fish and fish", caseSensitive: true), [2 ..< 6])
        XCTAssertEqual(ranges("FISH", in: "A Fish and fish", caseSensitive: true), [])
    }

    func testMatchesDoNotOverlap() {
        XCTAssertEqual(ranges("aa", in: "aaaaa"), [0 ..< 2, 2 ..< 4])
    }

    func testNothingIsFoundForAnEmptyQueryOrAnEmptyText() {
        XCTAssertEqual(ranges("", in: "abc"), [])
        XCTAssertEqual(ranges("a", in: ""), [])
        XCTAssertEqual(ranges("abcd", in: "abc"), [])
    }

    func testALineBreakOrARunOfSpacesIsOneSpaceInProse() {
        XCTAssertEqual(ranges("a b", in: "a\n  b"), [0 ..< 5])
        XCTAssertEqual(ranges("a    b", in: "a b"), [0 ..< 3], "the query's own run of spaces is one space too")
        XCTAssertEqual(ranges("a\u{00A0}b", in: "a b"), [0 ..< 3], "a no-break space is a space")
        XCTAssertEqual(ranges("a b", in: "x a \t b y"), [2 ..< 7])
    }

    func testAMatchThatEndsInASpaceTakesTheWholeRun() {
        XCTAssertEqual(ranges("a ", in: "a   b"), [0 ..< 4])
    }

    func testCodeKeepsItsLineBreaksAndSpaces() {
        XCTAssertEqual(ranges("a b", in: "a\nb", collapsing: false), [])
        XCTAssertEqual(ranges("a b", in: "a b", collapsing: false), [0 ..< 3])
        XCTAssertEqual(ranges("a  b", in: "a b", collapsing: false), [0 ..< 3], "the query's run of spaces is one space")
        XCTAssertEqual(ranges("a b", in: "a  b", collapsing: false), [], "the code has two spaces and the query one")
    }

    func testOffsetsCountCharactersNotUnitsOfTheString() {
        XCTAssertEqual(ranges("世界", in: "你好世界!"), [2 ..< 4])
        XCTAssertEqual(ranges("ok", in: "👍🏽 ok"), [2 ..< 4], "an emoji with a skin tone is one character")
        XCTAssertEqual(ranges("é", in: "cafe\u{301} é"), [3 ..< 4, 5 ..< 6], "a letter and its accent compare equal to the one letter")
    }

    func testALetterThatLowerCasesToSeveralKeepsItsPlace() {
        // "İ" lower-cases to two characters; it stays as it is, and what comes after it is still found where it is.
        XCTAssertEqual(ranges("x", in: "İx"), [1 ..< 2])
    }

    func testAHugeNumberOfHitsIsCutOff() {
        let text = String(repeating: "a", count: FindMatcher.limit + 100)
        XCTAssertEqual(ranges("a", in: text).count, FindMatcher.limit)
    }
}
