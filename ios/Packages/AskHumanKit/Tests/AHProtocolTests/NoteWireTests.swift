import XCTest
import AHProtocol

final class NoteWireTests: XCTestCase {
    private let legacyAsk = """
        {"isMarkdown":true,"message":{"text":"The report","files":[]},"questions":[{"text":"",
        "options":[{"text":"Received","recommended":false}]}],"selectOnly":true,"single":true}
        """

    func testOldMacDefaultsAndTheSingleOptionFallback() throws {
        let caps = try AHJSON.decoder.decode(Caps.self, from: Data(#"{"newTask":true,"interject":true,"watch":true}"#.utf8))
        let ask = try AHJSON.decoder.decode(AskView.self, from: Data(legacyAsk.utf8))
        XCTAssertFalse(caps.notes)
        XCTAssertFalse(ask.isNote)
        XCTAssertNil(ask.replyMode)
        XCTAssertEqual(ask.noteReplyMode, .off)
        XCTAssertTrue(ask.selectOnly && ask.single)
        XCTAssertEqual(ask.questions, [QuestionView(text: "", options: [OptionView(text: "Received", recommended: false)])])
        XCTAssertNil(try AHJSON.tree(caps)["notes"])
        XCTAssertNil(try AHJSON.tree(ask)["async"])
    }

    func testNoteDecodesMacCapabilityAndReplyModes() throws {
        let caps = try AHJSON.decoder.decode(Caps.self, from: Data(#"{"newTask":true,"interject":true,"watch":true,"notes":true}"#.utf8))
        XCTAssertTrue(caps.notes)
        XCTAssertEqual(try AHJSON.tree(caps)["notes"], .bool(true))
        let modes: [(String, NoteReplyMode)] = [
            ("", .off), (#","replyMode":"unknown""#, .off), (#","replyMode":"off""#, .off),
            (#","replyMode":"interject""#, .interject), (#","replyMode":"wake""#, .wake),
        ]
        for (field, expected) in modes {
            let json = legacyAsk.dropLast() + #","async":true"# + field + "}"
            let ask = try AHJSON.decoder.decode(AskView.self, from: Data(json.utf8))
            XCTAssertTrue(ask.isNote)
            XCTAssertEqual(ask.noteReplyMode, expected)
            XCTAssertEqual(try AHJSON.tree(ask)["async"], .bool(true))
        }
    }

    func testOnlyMarkedNotesEncodeTheAwayReportBit() throws {
        let note = legacyAsk.dropLast() + #","async":true"#
        for (field, marked) in [("", false), (#","awayReport":true"#, true)] {
            let ask = try AHJSON.decoder.decode(AskView.self, from: Data((note + field + "}").utf8))
            XCTAssertTrue(ask.isNote)
            XCTAssertEqual(ask.awayReport, marked)
            XCTAssertEqual(try AHJSON.tree(ask)["awayReport"], marked ? .bool(true) : nil)
        }
    }

    func testWakeIsOnlyEncodedWhenConfirmed() throws {
        var submit = try AHJSON.decoder.decode(
            AnswerSubmit.self, from: Data(#"{"clientMsgId":"c","requestId":"r","action":"send","answers":[]}"#.utf8)
        )
        XCTAssertFalse(submit.wake)
        XCTAssertNil(try AHJSON.tree(submit)["wake"])
        submit.wake = true
        let wire = try AHJSON.tree(submit)
        XCTAssertEqual(wire["wake"], .bool(true))
        XCTAssertTrue(try AHJSON.value(AnswerSubmit.self, from: wire).wake)
    }
}
