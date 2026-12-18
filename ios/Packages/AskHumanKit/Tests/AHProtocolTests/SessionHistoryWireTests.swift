import XCTest
@testable import AHProtocol

/// The earlier exchanges of a session on the wire (docs/specs/ios-session-history.md §5). Everything is additive:
/// a Mac and a phone of different ages exchange exactly what each of them knows.
final class SessionHistoryWireTests: XCTestCase {
    private func caps(sessionHistory: Bool) -> Caps {
        Caps(newTask: true, interject: true, watch: true, todos: true, answerTodos: true, away: true, sessionHistory: sessionHistory)
    }

    func testCapsLeaveTheHistoryBitOutWhenFalse() throws {
        XCTAssertNil(try AHJSON.tree(caps(sessionHistory: false))["sessionHistory"], "what predates it sees what it always saw")
        XCTAssertEqual(try AHJSON.tree(caps(sessionHistory: true))["sessionHistory"], .bool(true))
    }

    func testAMissingHistoryBitReadsAsNo() throws {
        let old = try AHJSON.decoder.decode(Caps.self, from: Data(#"{"newTask":true,"interject":true,"watch":true,"todos":true}"#.utf8))
        XCTAssertFalse(old.sessionHistory)
        let new = try AHJSON.decoder.decode(
            Caps.self, from: Data(#"{"newTask":true,"interject":true,"watch":true,"sessionHistory":true}"#.utf8)
        )
        XCTAssertTrue(new.sessionHistory)
        for flag in [false, true] {
            XCTAssertEqual(try AHJSON.value(Caps.self, from: try AHJSON.tree(caps(sessionHistory: flag))), caps(sessionHistory: flag))
        }
    }

    func testARequestCarriesTheSessionKeyOnlyWhenThereIsOne() throws {
        func view(_ key: String?) -> RequestView {
            RequestView(
                id: "r", kind: "ask", createdAt: 1, agent: AgentRef(kind: "claude", label: "Claude Code"),
                project: ProjectRef(key: "k", name: "p"), agentKey: key, source: "mcp", contentHash: "h"
            )
        }
        XCTAssertNil(try AHJSON.tree(view(nil))["agentKey"], "an older phone is not sent a field it never read")
        XCTAssertEqual(try AHJSON.tree(view("claude:s1"))["agentKey"], .string("claude:s1"))
        for key in [nil, "claude:s1"] {
            XCTAssertEqual(try AHJSON.value(RequestView.self, from: try AHJSON.tree(view(key))), view(key))
        }
        guard case .object(var fields) = try AHJSON.tree(view("claude:s1")) else { return XCTFail("an object") }
        fields["agentKey"] = nil
        XCTAssertNil(try AHJSON.value(RequestView.self, from: .object(fields)).agentKey, "a request from an older Mac has none")
    }

    func testTheAskLeavesOutWhatIsNotThere() throws {
        let get = SessionHistoryGet(reqId: "h1", agentKey: "claude:s1", beforeMs: 5, limit: 8)
        XCTAssertEqual(
            try AHJSON.tree(get),
            .object(["reqId": .string("h1"), "agentKey": .string("claude:s1"), "beforeMs": .int(5), "limit": .int(8)])
        )
        let again = SessionHistoryGet(reqId: "h2", agentKey: "claude:s1", beforeMs: 5, beforeId: "req-8", limit: 20)
        XCTAssertEqual(try AHJSON.tree(again)["beforeId"], .string("req-8"))
        XCTAssertEqual(try AHJSON.value(SessionHistoryGet.self, from: try AHJSON.tree(again)), again)
    }

    func testAnExchangeLeavesOutCountsAndFlagsThatAreZero() throws {
        let bare = SessionExchange(
            id: "r", at: 1, channel: "away", message: "", qs: [SessionQuestion(text: "ok?")]
        )
        XCTAssertEqual(
            try AHJSON.tree(bare),
            .object([
                "id": .string("r"), "at": .int(1), "channel": .string("away"), "message": .string(""),
                "qs": .array([.object(["text": .string("ok?")])]),
            ])
        )
        let full = SessionExchange(
            id: "r2", at: 2, askedAt: 1, channel: "popup", markdown: true, message: "m", attachments: 1,
            qs: [SessionQuestion(text: "q", selected: ["a"], input: "words", images: 1, files: 2)], notes: 3
        )
        let tree = try AHJSON.tree(full)
        XCTAssertEqual(tree["askedAt"], .int(1))
        XCTAssertEqual(tree["markdown"], .bool(true))
        XCTAssertEqual(tree["attachments"], .int(1))
        XCTAssertEqual(tree["notes"], .int(3))
        XCTAssertEqual(try AHJSON.value(SessionExchange.self, from: tree), full)
        // A reader sees the defaults when the Mac left them out.
        let decoded = try AHJSON.value(SessionExchange.self, from: try AHJSON.tree(bare))
        XCTAssertNil(decoded.askedAt)
        XCTAssertFalse(decoded.markdown)
        XCTAssertEqual(decoded.attachments, 0)
        XCTAssertEqual(decoded.notes, 0)
        XCTAssertEqual(decoded.qs.first?.selected, [])
        XCTAssertNil(decoded.qs.first?.input)
    }

    func testThePageKeepsItsOrderAndSaysWhetherThereIsMore() throws {
        let page = SessionHistory(
            reqId: "h2", agentKey: "claude:s1",
            items: [
                SessionExchange(id: "new", at: 20, channel: "ios", message: "b", qs: []),
                SessionExchange(id: "old", at: 10, channel: "popup", message: "a", qs: []),
            ],
            more: true
        )
        let back = try AHJSON.value(SessionHistory.self, from: try AHJSON.tree(page))
        XCTAssertEqual(back.items.map(\.id), ["new", "old"], "newest first, as the Mac sent it")
        XCTAssertTrue(back.more)
        XCTAssertEqual(try AHJSON.tree(SessionHistory(reqId: "h", agentKey: "k"))["more"], .bool(false), "always sent")
    }

    func testOrdinaryHistoryFixtureKeepsTheSameBytesWithoutNoteFields() throws {
        let samples = try XCTUnwrap(Fixtures.json("messages.json")["samples"] as? [[String: Any]])
        let sample = try XCTUnwrap(samples.first { $0["type"] as? String == SessionHistory.type && $0["name"] as? String == "page" })
        let fixture = try XCTUnwrap(sample["body"])
        let bytes = try JSONSerialization.data(withJSONObject: fixture, options: [.sortedKeys, .withoutEscapingSlashes])
        let page = try AHJSON.decoder.decode(SessionHistory.self, from: bytes)
        XCTAssertTrue(page.items.allSatisfy { !$0.isNote && $0.noteReply == nil })
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        XCTAssertEqual(try encoder.encode(page), bytes)
    }

    func testAwayReportAndOrdinaryNoteRoundTripInOneHistoryPage() throws {
        let samples = try XCTUnwrap(Fixtures.json("messages.json")["samples"] as? [[String: Any]])
        let sample = try XCTUnwrap(samples.first { $0["type"] as? String == SessionHistory.type && $0["name"] as? String == "away-report" })
        let data = try JSONSerialization.data(withJSONObject: XCTUnwrap(sample["body"]))
        let page = try AHJSON.decoder.decode(SessionHistory.self, from: data)
        XCTAssertEqual(page.items.map(\.isNote), [true, true])
        XCTAssertEqual(page.items.map(\.awayReport), [true, false])
        XCTAssertEqual(try AHJSON.tree(page), try AHJSON.decoder.decode(JSONValue.self, from: data))
    }

    func testNoteExchangesRoundTripWithOrWithoutReplyContent() throws {
        let data = Data("""
            [
              {"id":"a","at":1,"channel":"ios","message":"Report","qs":[{"text":"","selected":["Received"]}],"async":true},
              {"id":"b","at":2,"channel":"ios","message":"Report","qs":[{"text":""}],"async":true,
               "noteReply":{"delivery":"interject","text":"Follow-up","attachments":2,"notes":1}},
              {"id":"c","at":3,"channel":"ios","message":"Report","qs":[{"text":""}],"async":true,
               "noteReply":{"delivery":"wake","text":"Try again"}}
            ]
            """.utf8)
        let notes = try AHJSON.decoder.decode([SessionExchange].self, from: data)
        XCTAssertTrue(notes.allSatisfy(\.isNote))
        XCTAssertNil(notes[0].noteReply)
        XCTAssertEqual(notes[1].noteReply, SessionNoteReply(delivery: .interject, text: "Follow-up", attachments: 2, notes: 1))
        XCTAssertEqual(notes[2].noteReply, SessionNoteReply(delivery: .wake, text: "Try again"))
        XCTAssertEqual(try AHJSON.tree(notes), try AHJSON.decoder.decode(JSONValue.self, from: data))
    }

    func testUnknownNoteDeliveryIsKeptAsTheOriginalWireString() throws {
        let json = Data(#"{"delivery":"future-route","text":""}"#.utf8)
        let reply = try AHJSON.decoder.decode(SessionNoteReply.self, from: json)
        XCTAssertEqual(reply.delivery, .unknown("future-route"))
        XCTAssertEqual(try AHJSON.tree(reply), try AHJSON.decoder.decode(JSONValue.self, from: json))
    }

    func testTheLimitsAreTheMacs() {
        // `SESSION_HISTORY_*` and `HISTORY_*` in `src-tauri/src/ios/wire.rs`.
        XCTAssertEqual(Wire.sessionHistoryPage, 8)
        XCTAssertEqual(Wire.sessionHistoryPageMax, 20)
        XCTAssertEqual(Wire.sessionHistoryBytes, 256 * 1024)
        XCTAssertEqual(Wire.historyMessageMaxChars, 4000)
        XCTAssertEqual(Wire.historyQuestionMaxChars, 1000)
        XCTAssertEqual(Wire.historyOptionMaxChars, 500)
        XCTAssertEqual(Wire.historyInputMaxChars, 2000)
        // `SESSION_TITLE_HISTORY_MAX` and `SESSION_TITLE_MAX_CHARS`.
        XCTAssertEqual(Wire.sessionTitleHistoryMax, 50)
        XCTAssertEqual(Wire.sessionTitleMaxChars, 120)
    }

    // MARK: the titles a session has had (docs/specs/session-title-sync.md §7.5)

    func testThePageCarriesTheTitlesOnlyWhenThereAreSome() throws {
        XCTAssertNil(try AHJSON.tree(SessionHistory(reqId: "h", agentKey: "k"))["titleHistory"], "an older phone is sent nothing new")
        let titled = SessionHistory(
            reqId: "h", agentKey: "k",
            titleHistory: [SessionTitleChange(t: 1, title: "First", src: "agent"), SessionTitleChange(t: 2, title: "Second", src: "manual")]
        )
        let tree = try AHJSON.tree(titled)
        XCTAssertEqual(
            tree["titleHistory"],
            .array([
                .object(["t": .int(1), "title": .string("First"), "src": .string("agent")]),
                .object(["t": .int(2), "title": .string("Second"), "src": .string("manual")]),
            ])
        )
        XCTAssertEqual(try AHJSON.value(SessionHistory.self, from: tree), titled)
    }

    func testAPageFromAnOlderMacReadsAsHavingNoTitles() throws {
        let page = try AHJSON.decoder.decode(
            SessionHistory.self, from: Data(#"{"reqId":"h","agentKey":"claude:s1","items":[],"more":false}"#.utf8)
        )
        XCTAssertTrue(page.titleHistory.isEmpty)
    }

    func testTheTitlesFixtureCarriesTheTitlesOfAPageWithNoExchanges() throws {
        let samples = try XCTUnwrap(Fixtures.json("messages.json")["samples"] as? [[String: Any]])
        let sample = try XCTUnwrap(samples.first { $0["type"] as? String == SessionHistory.type && $0["name"] as? String == "titles" })
        let data = try JSONSerialization.data(withJSONObject: XCTUnwrap(sample["body"]))
        let page = try AHJSON.decoder.decode(SessionHistory.self, from: data)
        XCTAssertTrue(page.items.isEmpty)
        XCTAssertEqual(page.titleHistory.map(\.title), ["Fix the popup", "Ship the fix", "Release notes"])
        XCTAssertEqual(page.titleHistory.map(\.src), ["backfill", "agent", "manual"])
        XCTAssertEqual(try AHJSON.tree(page), try AHJSON.decoder.decode(JSONValue.self, from: data))
    }

    func testThePhoneKeepsTheTitlesTheWayTheMacWordsThem() {
        func change(_ t: Int64, _ title: String) -> SessionTitleChange { SessionTitleChange(t: t, title: title, src: "agent") }
        // Out of order, spaced oddly, repeated, and empty: oldest first, one line each, no repeat, nothing blank.
        let cleaned = SessionTitleChange.clean([
            change(30, "  Third \n title "), change(10, "First"), change(20, "First"), change(25, "   "), change(40, "Fourth"),
        ])
        XCTAssertEqual(cleaned.map(\.title), ["First", "Third title", "Fourth"])
        XCTAssertEqual(cleaned.map(\.t), [10, 30, 40])

        let long = String(repeating: "a", count: Wire.sessionTitleMaxChars + 30)
        XCTAssertEqual(
            SessionTitleChange.clean([change(1, long)])[0].title,
            String(repeating: "a", count: Wire.sessionTitleMaxChars) + "…"
        )

        let many = (0..<(Wire.sessionTitleHistoryMax + 5)).map { change(Int64($0), "title \($0)") }
        let kept = SessionTitleChange.clean(many)
        XCTAssertEqual(kept.count, Wire.sessionTitleHistoryMax)
        XCTAssertEqual(kept.first?.title, "title 5", "the latest ones stay")
    }
}
