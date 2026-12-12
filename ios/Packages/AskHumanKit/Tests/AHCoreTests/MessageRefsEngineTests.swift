import XCTest
@testable import AHProtocol
@testable import AHStore
@testable import AHTransport
@testable import AHCore

/// What the phone tells a Mac about todo links, and when it asks for them (docs/specs/todo-collaboration.md 6.3): it says
/// in its hello that it opens them, and asks for them only of a Mac that announced it keeps them.
final class MessageRefsEngineTests: XCTestCase {
    private let key = "claude:session-1"
    private let links = Caps(newTask: true, interject: true, watch: true, sessionHistory: true, historyPictures: true, messageRefs: true)
    private let plain = Caps(newTask: true, interject: true, watch: true, sessionHistory: true, historyPictures: true)

    private func pairedHarness(caps: Caps) async -> Harness {
        let h = Harness()
        h.mac.caps = caps
        h.mac.sessionHistories[key] = TestMac.exchanges(3)
        h.mac.historyExchanges["req-1"] = SessionExchange(id: "req-1", at: 1_800_000_000_000, channel: "popup", message: "hello", qs: [])
        await h.pair()
        return h
    }

    func testThePhoneSaysInItsHelloThatItOpensTodoLinks() async throws {
        let h = await pairedHarness(caps: links)
        XCTAssertEqual(h.mac.hello(of: h.phoneId)?.messageRefs, true)
    }

    func testAPageOfHistoryKeepsTheLinksOnlyForAMacThatKeepsThem() async throws {
        let capable = await pairedHarness(caps: links)
        _ = try await capable.engine.sessionHistory(macId: capable.mac.macId, agentKey: key, beforeMs: Int64.max, beforeId: nil, limit: 8)
        XCTAssertEqual(capable.mac.sessionHistoryGets.map(\.refs), [true])

        let older = await pairedHarness(caps: plain)
        _ = try await older.engine.sessionHistory(macId: older.mac.macId, agentKey: key, beforeMs: Int64.max, beforeId: nil, limit: 8)
        XCTAssertEqual(older.mac.sessionHistoryGets.map(\.refs), [false], "an older Mac is asked what it always was")
    }

    func testOneExchangeKeepsTheLinksOnlyForAMacThatKeepsThem() async throws {
        let capable = await pairedHarness(caps: links)
        _ = try await capable.engine.sessionExchange(macId: capable.mac.macId, id: "req-1")
        XCTAssertEqual(capable.mac.historyExchangeGets.map(\.refs), [true])

        let older = await pairedHarness(caps: plain)
        _ = try await older.engine.sessionExchange(macId: older.mac.macId, id: "req-1")
        XCTAssertEqual(older.mac.historyExchangeGets.map(\.refs), [false])
    }

    func testTheRefsOfAnExchangeComeThroughAsTheMacSentThem() async throws {
        let h = await pairedHarness(caps: links)
        let refs = [RefView(id: "t1", state: "waiting", project: "p1"), RefView(id: "t2", state: "gone")]
        h.mac.sessionHistories[key] = [
            SessionExchange(id: "e1", at: 1_800_000_000_000, channel: "popup", message: "see [x](askhuman://todo/t1)", qs: [], refs: refs),
        ]
        let page = try await h.engine.sessionHistory(macId: h.mac.macId, agentKey: key, beforeMs: Int64.max, beforeId: nil, limit: 8)
        XCTAssertEqual(page.items.first?.refs, refs)
        XCTAssertEqual(TodoRefs(macId: h.mac.macId, refs: page.items.first?.refs ?? []).words, ["t1": "waiting", "t2": "gone"])
    }
}
