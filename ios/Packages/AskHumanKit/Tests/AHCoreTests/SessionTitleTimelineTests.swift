import XCTest
@testable import AHProtocol
@testable import AHCore

/// The titles of a session as the phone reads them (docs/specs/session-title-sync.md §7.5).
final class SessionTitleTimelineTests: XCTestCase {
    private func change(_ t: Int64, _ title: String, _ src: String = "agent") -> SessionTitleChange {
        SessionTitleChange(t: t, title: title, src: src)
    }

    private var timeline: SessionTitleTimeline {
        SessionTitleTimeline([
            change(1_000, "Look into the timeouts", "backfill"),
            change(2_000, "Fix the pairing timeout"),
            change(3_000, "Cache notes", "manual"),
            change(4_000, "Plan the cache migration"),
        ])
    }

    func testAHistoryBeginsAtTheSecondTitle() {
        XCTAssertFalse(SessionTitleTimeline([]).hasHistory)
        XCTAssertFalse(SessionTitleTimeline([change(1, "Only")]).hasHistory)
        XCTAssertTrue(timeline.hasHistory)
        XCTAssertEqual(timeline.current, "Plan the cache migration")
    }

    func testTheTitleInForceAtAMomentIsTheLastChangeBeforeIt() {
        XCTAssertNil(timeline.title(at: 999), "nothing is known before the first title")
        XCTAssertEqual(timeline.title(at: 1_000), "Look into the timeouts")
        XCTAssertEqual(timeline.title(at: 2_999), "Fix the pairing timeout")
        XCTAssertEqual(timeline.title(at: 3_000), "Cache notes")
        XCTAssertEqual(timeline.title(at: 9_999_999), "Plan the cache migration")
    }

    func testTheFormerTitlesAreTheDistinctOnesBeforeTheCurrentNewestFirst() {
        XCTAssertEqual(timeline.formerTitles, ["Cache notes", "Fix the pairing timeout", "Look into the timeouts"])
        // A title that came back, or differs only in case and spacing, is not a former name of itself.
        let back = SessionTitleTimeline([change(1, "Plan"), change(2, "Other"), change(3, "Plan"), change(4, "  other "), change(5, "PLAN")])
        XCTAssertEqual(back.formerTitles, ["other"], "the repeats collapse, the current is not its own former name")
        XCTAssertEqual(SessionTitleTimeline([change(1, "Only")]).formerTitles, [])
    }

    func testTheRowsListTheNewestFirstAndMarkTheCurrentOne() {
        let rows = timeline.rows
        XCTAssertEqual(rows.map(\.title), ["Plan the cache migration", "Cache notes", "Fix the pairing timeout", "Look into the timeouts"])
        XCTAssertEqual(rows.map(\.isCurrent), [true, false, false, false])
        XCTAssertEqual(rows.map(\.source), [.agent, .manual, .agent, nil], "a title rebuilt from records has no known giver")
        XCTAssertEqual(rows[0].startedAt, Date(timeIntervalSince1970: 4))
    }

    func testASourceANewerMacAddsIsNoSourceAtAll() {
        let rows = SessionTitleTimeline([change(1, "A", "future-source"), change(2, "B", "auto")]).rows
        XCTAssertEqual(rows.map(\.source), [.auto, nil])
    }

    func testTheFormerNameThatMatchesIsTheTitleOfTheTimeTheRequestWasAsked() {
        // Asked at 1_500: the session was called "Look into the timeouts", and the request carried that as its snapshot
        // only when the Mac sent one.
        XCTAssertEqual(timeline.formerTitle(at: 1_500, snapshot: nil, matching: "timeouts"), "Look into the timeouts")
        XCTAssertEqual(timeline.formerTitle(at: 1_500, snapshot: "Something else", matching: "LOOK"), "Look into the timeouts")
        XCTAssertNil(
            timeline.formerTitle(at: 1_500, snapshot: " look  into the TIMEOUTS ", matching: "timeouts"),
            "the request carries that title itself: it is found the ordinary way"
        )
        XCTAssertNil(timeline.formerTitle(at: 1_500, snapshot: nil, matching: "cache"), "the title of that time lacks the words")
        XCTAssertNil(timeline.formerTitle(at: 500, snapshot: nil, matching: "timeouts"), "no title was known yet")
    }
}
