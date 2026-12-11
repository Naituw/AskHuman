import XCTest
@testable import AHProtocol
@testable import AHStore
@testable import AHTransport
@testable import AHCore

/// What the engine does with the titles a page of session history tells (docs/specs/session-title-sync.md §7.5): it keeps
/// them with the history, so the History search can find a request by a name its session once had.
final class SessionTitleHistoryEngineTests: XCTestCase {
    private let key = "claude:session-1"
    private let capable = Caps(newTask: true, interject: true, watch: true, sessionHistory: true)
    private let titles = [
        SessionTitleChange(t: 1_000, title: "Look into the timeouts", src: "backfill"),
        SessionTitleChange(t: 2_000, title: "Fix the pairing timeout", src: "agent"),
        SessionTitleChange(t: 3_000, title: "Plan the cache migration", src: "manual"),
    ]

    private func pairedHarness(titles: [SessionTitleChange]? = nil) async -> Harness {
        let h = Harness()
        h.mac.caps = capable
        h.mac.sessionHistories[key] = TestMac.exchanges(3)
        h.mac.sessionTitleHistories[key] = titles ?? self.titles
        await h.pair()
        return h
    }

    private func storeKey(_ h: Harness) -> String { LocalStore.titleTimelineKey(macId: h.mac.macId, agentKey: key) }

    func testThePhoneKeepsTheTitlesAPageTells() async throws {
        let h = await pairedHarness()
        let page = try await h.engine.sessionHistory(macId: h.mac.macId, agentKey: key, beforeMs: Int64.max, beforeId: nil, limit: 8)
        XCTAssertEqual(page.titleHistory, titles, "the page is handed over as it came")
        let kept = await h.engine.titleTimelines()
        XCTAssertEqual(kept[storeKey(h)], titles)
        XCTAssertEqual(h.store.titleTimelines()[storeKey(h)], titles, "on disk, not only in memory")
    }

    func testAskingForTheTitlesAloneGetsAPageWithNoExchanges() async throws {
        let h = await pairedHarness()
        let page = try await h.engine.sessionHistory(macId: h.mac.macId, agentKey: key, beforeMs: 1, beforeId: nil, limit: 1)
        XCTAssertTrue(page.items.isEmpty, "a cursor of 1 ms is below every exchange")
        XCTAssertEqual(page.titleHistory, titles)
        let kept = await h.engine.titleTimelines()
        XCTAssertEqual(kept[storeKey(h)], titles)
    }

    func testWhatIsKeptIsCleanedWhateverTheMacSent() async throws {
        let h = await pairedHarness(titles: [
            SessionTitleChange(t: 30, title: "  Third \n one ", src: "agent"),
            SessionTitleChange(t: 10, title: "First", src: "agent"),
            SessionTitleChange(t: 20, title: "First", src: "agent"),
        ])
        _ = try await h.engine.sessionHistory(macId: h.mac.macId, agentKey: key, beforeMs: 1, beforeId: nil, limit: 1)
        let kept = await h.engine.titleTimelines()
        XCTAssertEqual(kept[storeKey(h)]?.map(\.title), ["First", "Third one"])
    }

    func testASessionWithASingleTitleOrNoneKeepsNothingAndLeavesWhatWasKept() async throws {
        let h = await pairedHarness()
        _ = try await h.engine.sessionHistory(macId: h.mac.macId, agentKey: key, beforeMs: 1, beforeId: nil, limit: 1)

        // A Mac that has nothing to say (an older one, or a session that has had one title) does not erase the list.
        h.mac.sessionTitleHistories[key] = [SessionTitleChange(t: 5_000, title: "Only", src: "agent")]
        _ = try await h.engine.sessionHistory(macId: h.mac.macId, agentKey: key, beforeMs: 1, beforeId: nil, limit: 1)
        h.mac.sessionTitleHistories[key] = []
        _ = try await h.engine.sessionHistory(macId: h.mac.macId, agentKey: key, beforeMs: 1, beforeId: nil, limit: 1)
        let kept = await h.engine.titleTimelines()
        XCTAssertEqual(kept[storeKey(h)], titles)

        // And a session that never had a list has none.
        let other = "codex:other"
        _ = try await h.engine.sessionHistory(macId: h.mac.macId, agentKey: other, beforeMs: 1, beforeId: nil, limit: 1)
        let after = await h.engine.titleTimelines()
        XCTAssertEqual(Array(after.keys), [storeKey(h)])
    }

    func testANewerListReplacesTheOlderOne() async throws {
        let h = await pairedHarness()
        _ = try await h.engine.sessionHistory(macId: h.mac.macId, agentKey: key, beforeMs: 1, beforeId: nil, limit: 1)
        let newer = titles + [SessionTitleChange(t: 4_000, title: "Release notes", src: "agent")]
        h.mac.sessionTitleHistories[key] = newer
        _ = try await h.engine.sessionHistory(macId: h.mac.macId, agentKey: key, beforeMs: 1, beforeId: nil, limit: 1)
        let kept = await h.engine.titleTimelines()
        XCTAssertEqual(kept[storeKey(h)], newer)
    }

    func testClearingTheHistoryClearsTheTitles() async throws {
        let h = await pairedHarness()
        _ = try await h.engine.sessionHistory(macId: h.mac.macId, agentKey: key, beforeMs: 1, beforeId: nil, limit: 1)
        var kept = await h.engine.titleTimelines()
        XCTAssertFalse(kept.isEmpty)
        await h.engine.clearHistory()
        kept = await h.engine.titleTimelines()
        XCTAssertTrue(kept.isEmpty)
        XCTAssertTrue(h.store.titleTimelines().isEmpty)
    }
}
