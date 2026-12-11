import XCTest
import AHProtocol
import AHStore
import AHMock
@testable import AHCore

/// The phone's side of a session's title history (docs/specs/session-title-sync.md §7.5) against the mock Macs: the
/// session info sheet asks for the titles and keeps them, and the History search finds a request by a former name.
@MainActor
final class SessionTitleHistoryStoreTests: XCTestCase {
    private var backend: MockBackend!
    private var app: AppStore!
    private let now = Date()

    private func make() async {
        backend = MockBackend(scenario: .sessionHistory, latency: 0)
        let defaults = UserDefaults(suiteName: "ah-titlehistory-test-" + UUID().uuidString)!
        app = AppStore(backend: backend, drafts: MemoryDraftStore(), defaults: defaults)
        await app.start()
        await eventually("the Macs and the inbox") {
            self.app.state.foreground && self.app.state.macs.count == 2 && self.app.state.inbox.count == 7
        }
    }

    private let key = MockData.longSessionKey
    private let home = MockData.homeMacId

    func testTheStoreAsksForTheTitlesAndHoldsThem() async throws {
        await make()
        XCTAssertNil(app.titleTimeline(macId: home, agentKey: key), "nothing is known before the sheet asks")

        let timeline = await app.refreshTitleTimeline(macId: home, agentKey: key)
        XCTAssertEqual(timeline?.current, "Plan the cache migration")
        XCTAssertEqual(app.titleTimeline(macId: home, agentKey: key)?.changes.count, 4)
        XCTAssertEqual(timeline?.rows.map(\.source), [.agent, .manual, .agent, nil])

        let calls = await backend.sessionHistoryCalls
        XCTAssertEqual(calls.count, 1)
        XCTAssertEqual(calls.last?.beforeMs, 1, "a cursor below every exchange asks for the titles alone")
        XCTAssertEqual(calls.last?.limit, 1)
    }

    func testTheTitlesComeBackWithTheHistoryAfterTheMacToldThem() async throws {
        await make()
        await app.refreshTitleTimeline(macId: home, agentKey: key)
        // The backend keeps what it was told, and the store reloads it when the history changes.
        let kept = await backend.titleTimelines()
        XCTAssertEqual(kept[LocalStore.titleTimelineKey(macId: home, agentKey: key)]?.count, 4)
        await backend.clearHistory()
        await eventually("the titles to go with the history") { self.app.titleTimelines.isEmpty }
    }

    func testAMacThatCannotReadHistoryBackIsNotAsked() async throws {
        await make()
        let timeline = await app.refreshTitleTimeline(macId: MockData.officeMacId, agentKey: key)
        XCTAssertNil(timeline)
        let calls = await backend.sessionHistoryCalls
        XCTAssertTrue(calls.isEmpty)
    }

    func testASessionWithNoKeyOrOneTitleHasNoTimeline() async throws {
        await make()
        let none = await app.refreshTitleTimeline(macId: home, agentKey: nil)
        XCTAssertNil(none)
        // The short session has had no titles at all on the Mac.
        let short = await app.refreshTitleTimeline(macId: home, agentKey: MockData.shortSessionKey)
        XCTAssertNil(short)
        XCTAssertNil(app.titleTimeline(macId: home, agentKey: MockData.shortSessionKey))
    }

    func testARequestIsFoundByTheNameItsSessionHadWhenItWasAsked() async throws {
        await make()
        // The times are the ones the mock Mac told, not recomputed here: the mock reads its own clock.
        let told = await app.refreshTitleTimeline(macId: home, agentKey: key)
        let titles = try XCTUnwrap(told).changes
        XCTAssertEqual(titles.count, 4)
        func entry(askedAt ms: Int64, snapshot: String?) -> HistoryEntry {
            var request = MockData.sessionHistoryAsk(id: "r-\(ms)", key: key, title: snapshot ?? "", now: now)
            request.createdAt = ms
            request.sessionTitle = snapshot
            return HistoryEntry(
                id: request.id, macId: home, macName: "Home MacBook Pro", request: request, outcome: .answered,
                receivedAt: now, finishedAt: now
            )
        }

        // Asked while the session was "Fix the pairing timeout"; the snapshot is that same title: the request is
        // found by what it carries, so the former name adds nothing.
        let during = titles[1].t + 1_000
        XCTAssertNil(app.formerTitle(of: entry(askedAt: during, snapshot: "Fix the pairing timeout"), matching: "pairing"))
        // The Mac sent no snapshot with it (or an older one): the timeline is why a search finds it.
        XCTAssertEqual(app.formerTitle(of: entry(askedAt: during, snapshot: nil), matching: "PAIRING"), "Fix the pairing timeout")
        // Words of another period's title do not find a request of this one.
        XCTAssertNil(app.formerTitle(of: entry(askedAt: during, snapshot: nil), matching: "cache"))
        // Before the first known title there is nothing to find it by.
        XCTAssertNil(app.formerTitle(of: entry(askedAt: titles[0].t - 1, snapshot: nil), matching: "timeouts"))
    }

    func testASessionTheStoreWasNeverToldAboutHasNoFormerName() async throws {
        await make()
        var request = MockData.sessionHistoryAsk(id: "r", key: key, title: "Plan the cache migration", now: now)
        request.createdAt = 1
        let entry = HistoryEntry(
            id: "r", macId: home, macName: "Home MacBook Pro", request: request, outcome: .answered, receivedAt: now, finishedAt: now
        )
        XCTAssertNil(app.formerTitle(of: entry, matching: "pairing"))
    }
}
