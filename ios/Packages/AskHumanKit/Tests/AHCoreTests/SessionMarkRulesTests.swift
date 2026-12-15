import XCTest
@testable import AHCore
@testable import AHProtocol

/// What a mark may be (docs/specs/session-marks.md §2). The vocabulary and the cases are the ones the daemon and the
/// desktop windows read (`src/lib/sessionMarkVocab.json`, `src/lib/sessionMarkCases.json`), so the phone refuses and
/// accepts the same marks.
final class SessionMarkRulesTests: XCTestCase {
    private static func shared(_ name: String) throws -> [String: Any] {
        var url = URL(fileURLWithPath: #filePath)
        for _ in 0..<6 { url.deleteLastPathComponent() }  // AHCoreTests, Tests, AskHumanKit, Packages, ios, the repository
        url.appendPathComponent("src/lib/\(name)")
        return try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any])
    }

    func testTheGlyphCasesAreAnsweredAsTheDaemonAnswersThem() throws {
        let cases = try XCTUnwrap(Self.shared("sessionMarkCases.json")["glyph"] as? [[String: Any]])
        XCTAssertGreaterThanOrEqual(cases.count, 20)
        for entry in cases {
            let input = try XCTUnwrap(entry["input"] as? String)
            XCTAssertEqual(SessionMarkRules.normalizeGlyph(input), entry["expect"] as? String, "glyph \(input.debugDescription)")
        }
    }

    func testTheLabelCasesAreAnsweredAsTheDaemonAnswersThem() throws {
        let cases = try XCTUnwrap(Self.shared("sessionMarkCases.json")["label"] as? [[String: Any]])
        XCTAssertGreaterThanOrEqual(cases.count, 8)
        for entry in cases {
            let input = try XCTUnwrap(entry["input"] as? String)
            XCTAssertEqual(SessionMarkRules.normalizeLabel(input), entry["expect"] as? String, "label \(input.debugDescription)")
        }
    }

    func testTheVocabularyIsTheSharedOne() throws {
        let vocab = try Self.shared("sessionMarkVocab.json")
        XCTAssertEqual(SessionMarkVocab.colors, vocab["colors"] as? [String])
        XCTAssertEqual(SessionMarkVocab.icons, vocab["icons"] as? [String])
        XCTAssertEqual(SessionMarkVocab.maxLabelChars, vocab["maxLabelChars"] as? Int)
        XCTAssertEqual(SessionMarkVocab.maxEntries, vocab["maxEntries"] as? Int)
        let hex = try XCTUnwrap(vocab["colorHex"] as? [String: String])
        XCTAssertEqual(Set(SessionMarkVocab.colorHex.keys), Set(SessionMarkVocab.colors))
        for (id, value) in hex {
            XCTAssertEqual(SessionMarkVocab.colorHex[id].map { String(format: "#%06X", $0) }, value.uppercased(), id)
        }
    }

    func testAnIconIsNamedInTheGlyphAndAnUnknownOneIsNotAGlyph() {
        XCTAssertEqual(SessionMarkRules.normalizeGlyph("i:rocket"), "i:rocket")
        XCTAssertNil(SessionMarkRules.normalizeGlyph("i:nope"))
        XCTAssertTrue(SessionMarkRules.isIcon("i:star"))
        XCTAssertEqual(SessionMarkRules.iconName(of: "i:star"), "star")
        XCTAssertEqual(SessionMarkRules.iconGlyph("star"), "i:star")
        XCTAssertTrue(SessionMarkRules.isColor("blue"))
        XCTAssertFalse(SessionMarkRules.isColor("chartreuse"))
    }

    // MARK: drafts

    private let blue = "blue"

    func testADraftWithNothingTypedOrPickedIsNoMark() {
        XCTAssertNil(MarkDraft(of: nil, suggested: blue).mark)
        XCTAssertNil(MarkDraft(glyph: "", color: blue, colorTouched: false, label: "   ").mark)
    }

    func testAColourAloneIsAMarkWithThePlainDot() {
        let draft = MarkDraft(glyph: "", color: "teal", colorTouched: true, label: "")
        XCTAssertEqual(draft.mark, MarkView(glyph: "i:circle", color: "teal"))
    }

    func testTheLabelsFirstCharacterIsTheGlyphWhenNoneWasTyped() {
        let draft = MarkDraft(glyph: "", color: blue, colorTouched: false, label: "  前端 ")
        XCTAssertEqual(draft.mark, MarkView(glyph: "前", color: blue, label: "前端"))
        let typed = MarkDraft(glyph: "f", color: blue, colorTouched: true, label: "web")
        XCTAssertEqual(typed.mark, MarkView(glyph: "F", color: blue, label: "web"))
    }

    func testTheDraftOfAnExistingMarkStartsFromIt() {
        let mark = MarkView(glyph: "i:bug", color: "red", label: "docs")
        let draft = MarkDraft(of: mark, suggested: blue)
        XCTAssertEqual(draft.glyph, "i:bug")
        XCTAssertEqual(draft.color, "red")
        XCTAssertTrue(draft.colorTouched)
        XCTAssertEqual(draft.mark, mark)
    }

    func testTheEditorKnowsWhatTheMacWouldRefuse() {
        XCTAssertTrue(MarkDraft(glyph: "", color: blue, label: "okay").labelIsValid)
        XCTAssertFalse(MarkDraft(glyph: "", color: blue, label: "much too long").labelIsValid)
        XCTAssertFalse(MarkDraft(glyph: "", color: blue, label: "🚀").labelIsValid, "a colour emoji is never part of a label")
        XCTAssertTrue(MarkDraft(glyph: "", color: blue).glyphIsValid)
        XCTAssertTrue(MarkDraft(glyph: "a", color: blue).glyphIsValid)
        XCTAssertFalse(MarkDraft(glyph: "ab", color: blue).glyphIsValid)
        XCTAssertFalse(MarkDraft(glyph: "🚀", color: blue).glyphIsValid)
    }

    // MARK: the book

    private func entry(_ key: String, _ glyph: String, _ color: String, _ label: String = "", at: UInt64) -> MarkEntry {
        MarkEntry(key: key, glyph: glyph, color: color, label: label, updatedAtMs: at)
    }

    func testTheBookAnswersByMacAndKey() {
        var book = MarkBook()
        XCTAssertTrue(book.isEmpty)
        book.set(macId: "m1", entries: [entry("claude:s1", "F", "blue", "web", at: 1)])
        book.set(macId: "m2", entries: [entry("claude:s1", "G", "red", at: 2)])
        XCTAssertEqual(book.mark(macId: "m1", agentKey: "claude:s1"), MarkView(glyph: "F", color: "blue", label: "web"))
        XCTAssertEqual(book.mark(macId: "m2", agentKey: "claude:s1")?.glyph, "G", "the same key on another Mac is another session")
        XCTAssertNil(book.mark(macId: "m1", agentKey: "claude:other"))
        XCTAssertNil(book.mark(macId: "m1", agentKey: nil))
        XCTAssertNil(book.mark(macId: "m1", agentKey: ""))
        book.set(macId: "m1", entries: [])
        XCTAssertNil(book.mark(macId: "m1", agentKey: "claude:s1"), "an empty table takes the Mac's marks away")
        book.remove(macId: "m2")
        XCTAssertTrue(book.isEmpty)
    }

    func testTheCommonMarksAreTheMostUsedThenTheNewest() {
        var book = MarkBook()
        book.set(macId: "m", entries: [
            entry("a:1", "A", "red", at: 10), entry("a:2", "A", "red", at: 20),
            entry("a:3", "B", "blue", at: 50),
            entry("a:4", "C", "teal", "x", at: 30),
            entry("a:5", "C", "teal", "x", at: 40),
            entry("a:6", "D", "gold", at: 5),
        ])
        let common = book.commonMarks(macId: "m")
        XCTAssertEqual(common.map(\.glyph), ["C", "A", "B", "D"], "two uses first, the newer pair before the older; then by recency")
        XCTAssertEqual(book.commonMarks(macId: "m", skip: MarkView(glyph: "A", color: "red")).map(\.glyph), ["C", "B", "D"])
        XCTAssertEqual(book.commonMarks(macId: "m", limit: 2).map(\.glyph), ["C", "A"])
        XCTAssertEqual(book.commonMarks(macId: "other"), [])
    }

    func testTheNextFreeColourIsOneNoSessionUsesAndTheLeastUsedWhenAllAre() {
        var book = MarkBook()
        XCTAssertEqual(book.nextFreeColor(macId: "m"), SessionMarkVocab.colors[0])
        book.set(macId: "m", entries: [entry("a:1", "A", "red", at: 1), entry("a:2", "A", "red", at: 2)])
        XCTAssertEqual(book.nextFreeColor(macId: "m"), "orange")
        book.set(macId: "m", entries: SessionMarkVocab.colors.enumerated().map { entry("a:\($0.offset)", "A", $0.element, at: UInt64($0.offset)) }
            + [entry("a:x", "A", "red", at: 99)])
        XCTAssertEqual(book.nextFreeColor(macId: "m"), "orange", "every colour is used: the first of the least used")
    }
}
