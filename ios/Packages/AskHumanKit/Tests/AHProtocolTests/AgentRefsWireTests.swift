import XCTest
@testable import AHProtocol

/// Wire contract tests for inline agent session references (`docs/specs/agent-refs.md` §4):
/// additive capability bits and `RefView` agent fields.
final class AgentRefsWireTests: XCTestCase {
    private func decode<M: Decodable>(_ type: M.Type, _ json: String) throws -> M {
        try AHJSON.decoder.decode(M.self, from: Data(json.utf8))
    }

    func testAgentRefsCapabilitiesAreOmittedWhenFalseAndDefaultFalseWhenAbsent() throws {
        let plainCaps = Caps(newTask: true, interject: true, watch: true)
        XCTAssertNil(try AHJSON.tree(plainCaps)["agentRefs"])
        let onCaps = Caps(newTask: true, interject: true, watch: true, agentRefs: true)
        XCTAssertEqual(try AHJSON.tree(onCaps)["agentRefs"], .bool(true))
        XCTAssertEqual(try AHJSON.value(Caps.self, from: try AHJSON.tree(onCaps)), onCaps)
        let legacyCaps = try decode(Caps.self, #"{"newTask":true,"interject":true,"watch":true}"#)
        XCTAssertFalse(legacyCaps.agentRefs)

        let plainHello = Hello(nonce: "n", appVer: "1.0", deviceName: "iPhone")
        XCTAssertNil(try AHJSON.tree(plainHello)["agentRefs"])
        let onHello = Hello(nonce: "n", appVer: "1.0", deviceName: "iPhone", agentRefs: true)
        XCTAssertEqual(try AHJSON.tree(onHello)["agentRefs"], .bool(true))
        XCTAssertEqual(try AHJSON.value(Hello.self, from: try AHJSON.tree(onHello)), onHello)

        let plainSessionGet = SessionHistoryGet(reqId: "h1", agentKey: "codex:s1", beforeMs: 1, limit: 8)
        XCTAssertNil(try AHJSON.tree(plainSessionGet)["agentRefs"])
        let onSessionGet = SessionHistoryGet(reqId: "h1", agentKey: "codex:s1", beforeMs: 1, limit: 8, agentRefs: true)
        XCTAssertEqual(try AHJSON.tree(onSessionGet)["agentRefs"], .bool(true))
        XCTAssertEqual(try AHJSON.value(SessionHistoryGet.self, from: try AHJSON.tree(onSessionGet)), onSessionGet)

        let plainExchangeGet = HistoryExchangeGet(reqId: "x1", id: "req-1")
        XCTAssertNil(try AHJSON.tree(plainExchangeGet)["agentRefs"])
        let onExchangeGet = HistoryExchangeGet(reqId: "x1", id: "req-1", agentRefs: true)
        XCTAssertEqual(try AHJSON.tree(onExchangeGet)["agentRefs"], .bool(true))
        XCTAssertEqual(try AHJSON.value(HistoryExchangeGet.self, from: try AHJSON.tree(onExchangeGet)), onExchangeGet)
    }

    func testRefViewEncodesAndDecodesAgentEntriesIncludingAmbiguousAndOmittedFields() throws {
        let resolved = RefView(
            kind: "agent",
            id: "codex:0195a1b2-3c4d-7e8f",
            state: "working",
            resolvedId: "codex:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b",
            agentKind: "codex",
            title: "Fix login test"
        )
        let resolvedTree = try AHJSON.tree(resolved)
        XCTAssertEqual(
            resolvedTree,
            .object([
                "kind": .string("agent"),
                "id": .string("codex:0195a1b2-3c4d-7e8f"),
                "state": .string("working"),
                "resolvedId": .string("codex:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b"),
                "agentKind": .string("codex"),
                "title": .string("Fix login test"),
            ])
        )
        XCTAssertEqual(try AHJSON.value(RefView.self, from: resolvedTree), resolved)

        let ambiguous = RefView(
            kind: "agent",
            id: "claude:abcd",
            state: "gone",
            agentKind: "claude",
            ambiguous: true
        )
        let ambiguousTree = try AHJSON.tree(ambiguous)
        XCTAssertEqual(
            ambiguousTree,
            .object([
                "kind": .string("agent"),
                "id": .string("claude:abcd"),
                "state": .string("gone"),
                "agentKind": .string("claude"),
                "ambiguous": .bool(true),
            ])
        )
        XCTAssertEqual(try AHJSON.value(RefView.self, from: ambiguousTree), ambiguous)

        // Legacy todo ref decodes identically with agent fields nil/false and omits them on encode.
        let legacyTodo = try decode(RefView.self, #"{"kind":"todo","id":"t1","state":"claimed","project":"p1"}"#)
        XCTAssertEqual(legacyTodo, RefView(id: "t1", state: "claimed", project: "p1"))
        XCTAssertNil(legacyTodo.resolvedId)
        XCTAssertNil(legacyTodo.agentKind)
        XCTAssertNil(legacyTodo.title)
        XCTAssertFalse(legacyTodo.ambiguous)
        let todoTree = try AHJSON.tree(legacyTodo)
        XCTAssertNil(todoTree["resolvedId"])
        XCTAssertNil(todoTree["agentKind"])
        XCTAssertNil(todoTree["title"])
        XCTAssertNil(todoTree["ambiguous"])
    }
}
