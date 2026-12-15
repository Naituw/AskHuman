import XCTest
@testable import AHProtocol

/// The messages of session marks (docs/specs/session-marks.md §4) on the wire: what is omitted, what is defaulted.
final class SessionMarksMessageTests: XCTestCase {
    func testAnEmptyLabelIsLeftOutOfTheWireAndComesBackEmpty() throws {
        let mark = MarkView(glyph: "F", color: "blue")
        XCTAssertEqual(try AHJSON.tree(mark), .object(["glyph": .string("F"), "color": .string("blue")]))
        let decoded = try AHJSON.decoder.decode(MarkView.self, from: Data(#"{"glyph":"F","color":"blue"}"#.utf8))
        XCTAssertEqual(decoded.label, "")
        XCTAssertEqual(decoded, mark)

        let labelled = MarkEntry(key: "claude:s1", glyph: "F", color: "blue", label: "前端", updatedAtMs: 7)
        XCTAssertEqual(
            try AHJSON.tree(labelled),
            .object([
                "key": .string("claude:s1"), "glyph": .string("F"), "color": .string("blue"), "label": .string("前端"),
                "updatedAtMs": .int(7),
            ])
        )
        XCTAssertEqual(labelled.mark, MarkView(glyph: "F", color: "blue", label: "前端"))
    }

    func testTheCapabilityIsLeftOutOfHelloAndTheAckWhenFalse() throws {
        let hello = Hello(nonce: "n", appVer: "1", deviceName: "Phone")
        XCTAssertNil(try AHJSON.tree(hello)["sessionMarks"])
        let marked = Hello(nonce: "n", appVer: "1", deviceName: "Phone", sessionMarks: true)
        XCTAssertEqual(try AHJSON.tree(marked)["sessionMarks"], .bool(true))
        XCTAssertFalse(try AHJSON.decoder.decode(Hello.self, from: Data(#"{"nonce":"n","proto":1,"appVer":"1","deviceName":"P"}"#.utf8)).sessionMarks)

        let caps = Caps(newTask: true, interject: true, watch: true)
        XCTAssertNil(try AHJSON.tree(caps)["sessionMarks"])
        XCTAssertEqual(try AHJSON.tree(Caps(newTask: true, interject: true, watch: true, sessionMarks: true))["sessionMarks"], .bool(true))
        let old = try AHJSON.decoder.decode(Caps.self, from: Data(#"{"newTask":true,"interject":true,"watch":true}"#.utf8))
        XCTAssertFalse(old.sessionMarks, "a Mac from before marks announces none")
    }

    func testAnEditCarriesOnlyWhatItsOperationNeeds() throws {
        let clear = SessionEdit(clientMsgId: "m", agentKey: "claude:s1", op: .setMark)
        XCTAssertEqual(
            try AHJSON.tree(clear),
            .object(["clientMsgId": .string("m"), "agentKey": .string("claude:s1"), "op": .string("setMark")])
        )
        let title = SessionEdit(clientMsgId: "m", agentKey: "claude:s1", op: .setTitle, title: "Plan")
        XCTAssertEqual(try AHJSON.tree(title)["title"], .string("Plan"))
        XCTAssertNil(try AHJSON.tree(title)["mark"])
    }

    func testAnUnknownOperationIsNotAnEdit() {
        let body = Data(#"{"clientMsgId":"m","agentKey":"a:b","op":"explode"}"#.utf8)
        XCTAssertThrowsError(try AHJSON.decoder.decode(SessionEdit.self, from: body))
    }
}
