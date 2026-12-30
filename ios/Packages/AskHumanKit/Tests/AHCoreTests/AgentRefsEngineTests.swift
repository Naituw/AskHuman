import XCTest
@testable import AHProtocol
@testable import AHMarkdown
@testable import AHCore

/// Live merge and wire negotiation tests for inline Agent session references (`docs/specs/agent-refs.md`).
final class AgentRefsEngineTests: XCTestCase {
    private let key = "claude:session-1"
    private let withAgentRefs = Caps(
        newTask: true, interject: true, watch: true, sessionHistory: true, historyPictures: true,
        messageRefs: true, agentRefs: true
    )
    private let withoutAgentRefs = Caps(
        newTask: true, interject: true, watch: true, sessionHistory: true, historyPictures: true,
        messageRefs: true
    )

    private func pairedHarness(caps: Caps) async -> Harness {
        let h = Harness()
        h.mac.caps = caps
        h.mac.sessionHistories[key] = TestMac.exchanges(2)
        h.mac.historyExchanges["req-1"] = SessionExchange(id: "req-1", at: 1_800_000_000_000, channel: "popup", message: "hello", qs: [])
        await h.pair()
        return h
    }

    func testPhoneAdvertisesAgentRefsInHello() async throws {
        let h = await pairedHarness(caps: withAgentRefs)
        XCTAssertEqual(h.mac.hello(of: h.phoneId)?.agentRefs, true)
    }

    func testHistoryRequestsSetAgentRefsOnlyWhenMacSupportsIt() async throws {
        let capable = await pairedHarness(caps: withAgentRefs)
        _ = try await capable.engine.sessionHistory(macId: capable.mac.macId, agentKey: key, beforeMs: Int64.max, beforeId: nil, limit: 8)
        _ = try await capable.engine.sessionExchange(macId: capable.mac.macId, id: "req-1")
        XCTAssertEqual(capable.mac.sessionHistoryGets.map(\.agentRefs), [true])
        XCTAssertEqual(capable.mac.historyExchangeGets.map(\.agentRefs), [true])

        let legacy = await pairedHarness(caps: withoutAgentRefs)
        _ = try await legacy.engine.sessionHistory(macId: legacy.mac.macId, agentKey: key, beforeMs: Int64.max, beforeId: nil, limit: 8)
        _ = try await legacy.engine.sessionExchange(macId: legacy.mac.macId, id: "req-1")
        XCTAssertEqual(legacy.mac.sessionHistoryGets.map(\.agentRefs), [false])
        XCTAssertEqual(legacy.mac.historyExchangeGets.map(\.agentRefs), [false])
    }

    func testAgentRefsRoundTripThroughSessionHistory() async throws {
        let h = await pairedHarness(caps: withAgentRefs)
        let refs = [
            RefView(
                kind: "agent",
                id: "codex:0195a1b2-3c4d-7e8f",
                state: "working",
                resolvedId: "codex:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b",
                agentKind: "codex",
                title: "Fix login test"
            ),
            RefView(
                kind: "agent",
                id: "claude:abcd",
                state: "gone",
                agentKind: "claude",
                ambiguous: true
            ),
        ]
        h.mac.sessionHistories[key] = [
            SessionExchange(
                id: "e1",
                at: 1_800_000_000_000,
                channel: "popup",
                markdown: true,
                message: "See [old](askhuman://agent/codex:0195a1b2-3c4d-7e8f)",
                qs: [],
                refs: refs
            ),
        ]
        let page = try await h.engine.sessionHistory(macId: h.mac.macId, agentKey: key, beforeMs: Int64.max, beforeId: nil, limit: 8)
        XCTAssertEqual(page.items.first?.refs, refs)
    }

    // MARK: live merge model

    private func makeAgent(
        macId: String = "mac-a",
        kind: String,
        sessionId: String,
        title: String,
        state: String,
        spawnLabel: String? = nil
    ) -> AgentItem {
        var view = AgentView(
            key: "\(kind):\(sessionId)",
            kind: kind,
            kindLabel: kind.capitalized,
            sessionId: sessionId,
            title: title,
            project: ProjectRef(key: "p", name: "App"),
            state: state,
            startedAt: 1_000,
            lastActivityAt: 2_000,
            activeElapsedSecs: 10,
            turnSteps: 1,
            canInterject: CanInterject(ok: state == "working")
        )
        view.spawnLabel = spawnLabel
        return AgentItem(macId: macId, macName: "Mac", view: view)
    }

    func testLiveAgentOverridesPinnedStateAndTitleByResolvedId() {
        let pinned = [
            RefView(
                kind: "agent",
                id: "codex:0195a1b2-3c4d-7e8f",
                state: "working",
                resolvedId: "codex:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b",
                agentKind: "codex",
                title: "Old title"
            ),
        ]
        let live = [
            // Another Mac with the same key must never match.
            makeAgent(macId: "mac-b", kind: "codex", sessionId: "0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b", title: "Wrong Mac", state: "ended"),
            makeAgent(macId: "mac-a", kind: "codex", sessionId: "0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b", title: "Live renamed title", state: "waiting"),
        ]
        let merged = AgentRefs(macId: "mac-a", refs: pinned, liveAgents: live)
        let entry = merged.entries["codex:0195a1b2-3c4d-7e8f"]
        XCTAssertEqual(
            entry,
            AgentRefEntry(
                agentKind: "codex",
                title: "Live renamed title",
                state: .waiting,
                resolvedId: "codex:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b",
                ambiguous: false
            )
        )
        XCTAssertTrue(entry?.isTappable == true)
    }

    func testEvictedOrOfflineSessionFallsBackToPinnedTitleAndGoneState() {
        let pinned = [
            RefView(
                kind: "agent",
                id: "antigravity:a1b2c3d4",
                state: "working",
                resolvedId: "antigravity:a1b2c3d4-0000-4000-8000-000000000001",
                agentKind: "antigravity",
                title: "Pinned historical title"
            ),
        ]
        // Another session sharing the same prefix exists, but pinned resolvedId differs: must NOT hijack!
        let live = [
            makeAgent(macId: "mac-a", kind: "antigravity", sessionId: "a1b2c3d4-9999-4000-8000-000000000002", title: "Other session", state: "working"),
        ]
        let merged = AgentRefs(macId: "mac-a", refs: pinned, liveAgents: live)
        let entry = merged.entries["antigravity:a1b2c3d4"]
        XCTAssertEqual(
            entry,
            AgentRefEntry(
                agentKind: "antigravity",
                title: "Pinned historical title",
                state: .gone,
                resolvedId: "antigravity:a1b2c3d4-0000-4000-8000-000000000001",
                ambiguous: false
            )
        )
        XCTAssertFalse(entry?.isTappable == true)
    }

    func testPrefixResolutionMatchesUniqueLiveAgentAndFailsClosedOnCollision() {
        let live = [
            makeAgent(macId: "mac-a", kind: "claude", sessionId: "abcd1111", title: "First", state: "working"),
            makeAgent(macId: "mac-a", kind: "claude", sessionId: "abcd2222", title: "Second", state: "idle"),
            makeAgent(macId: "mac-a", kind: "codex", sessionId: "efgh1111", title: "", state: "ended", spawnLabel: "Worker A"),
        ]
        let refs = AgentRefs(macId: "mac-a", refs: [], liveAgents: live)

        // Ambiguous prefix fails closed.
        let ambig = refs.resolve(AgentRefLink.Target(kind: .claude, id: "abcd"))
        XCTAssertTrue(ambig.ambiguous)
        XCTAssertEqual(ambig.state, .gone)
        XCTAssertNil(ambig.resolvedId)
        XCTAssertNil(ambig.title)
        XCTAssertFalse(ambig.isTappable)

        // Unique prefix resolves live with spawnLabel fallback when title is blank, ended remains tappable.
        let unique = refs.resolve(AgentRefLink.Target(kind: .codex, id: "efgh"))
        XCTAssertEqual(
            unique,
            AgentRefEntry(agentKind: "codex", title: "Worker A", state: .ended, resolvedId: "codex:efgh1111", ambiguous: false)
        )
        XCTAssertTrue(unique.isTappable)

        // Inline links in text not pre-listed in refs are included in webEntries(for:).
        let web = refs.webEntries(for: "check [a](askhuman://agent/claude:abcd) and [b](askhuman://agent/codex:efgh)")
        XCTAssertEqual(web["claude:abcd"], ambig)
        XCTAssertEqual(web["codex:efgh"], unique)
    }

    func testPinnedAmbiguousStaysFailClosedAndTodoRefsAreIgnored() {
        let pinned = [
            RefView(id: "t1", state: "waiting", project: "p1"),
            RefView(kind: "agent", id: "claude:abcd", state: "gone", agentKind: "claude", ambiguous: true),
        ]
        let live = [
            makeAgent(macId: "mac-a", kind: "claude", sessionId: "abcd1111", title: "Only remaining", state: "working"),
        ]
        let merged = AgentRefs(macId: "mac-a", refs: pinned, liveAgents: live)
        XCTAssertNil(merged.entries["t1"])
        let entry = merged.entries["claude:abcd"]
        XCTAssertEqual(entry?.ambiguous, true)
        XCTAssertEqual(entry?.state, .gone)
        XCTAssertNil(entry?.resolvedId)
        XCTAssertNil(entry?.title)
    }
}
