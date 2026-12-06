import XCTest
@testable import AHCore

final class HistoryTimestampTests: XCTestCase {
    private var utcCalendar: Calendar {
        var cal = Calendar(identifier: .gregorian)
        cal.timeZone = TimeZone(secondsFromGMT: 0)!
        return cal
    }

    private func date(_ year: Int, _ month: Int, _ day: Int, _ hour: Int, _ minute: Int) -> Date {
        utcCalendar.date(from: DateComponents(year: year, month: month, day: day, hour: hour, minute: minute))!
    }

    func testSameDayShowsTimeOnly() {
        let now = date(2026, 12, 6, 15, 30)
        let target = date(2026, 12, 6, 10, 58)
        let zh = HistoryTimestamp.format(target, now: now, calendar: utcCalendar, locale: Locale(identifier: "zh_Hans_CN"))
        XCTAssertTrue(zh.contains("10:58"), zh)
        XCTAssertFalse(zh.contains("12月"), zh)
        XCTAssertFalse(zh.contains("2026"), zh)

        let en = HistoryTimestamp.format(target, now: now, calendar: utcCalendar, locale: Locale(identifier: "en_US"))
        XCTAssertTrue(en.contains("10:58"), en)
        XCTAssertFalse(en.contains("Dec"), en)
        XCTAssertFalse(en.contains("2026"), en)
    }

    func testEarlierThisYearShowsMonthAndDayOnly() {
        let now = date(2026, 12, 6, 15, 30)
        let target = date(2026, 12, 5, 10, 58)
        let zh = HistoryTimestamp.format(target, now: now, calendar: utcCalendar, locale: Locale(identifier: "zh_Hans_CN"))
        XCTAssertEqual(zh, "12月5日")

        let en = HistoryTimestamp.format(target, now: now, calendar: utcCalendar, locale: Locale(identifier: "en_US"))
        XCTAssertEqual(en, "Dec 5")
    }

    func testEarlierYearIncludesYearMonthAndDay() {
        let now = date(2026, 12, 6, 15, 30)
        let target = date(2025, 12, 5, 10, 58)
        let zh = HistoryTimestamp.format(target, now: now, calendar: utcCalendar, locale: Locale(identifier: "zh_Hans_CN"))
        XCTAssertTrue(zh.contains("2025"), zh)
        XCTAssertTrue(zh.contains("12"), zh)
        XCTAssertTrue(zh.contains("5"), zh)
        XCTAssertFalse(zh.contains("10:58"), zh)

        let en = HistoryTimestamp.format(target, now: now, calendar: utcCalendar, locale: Locale(identifier: "en_US"))
        XCTAssertTrue(en.contains("2025"), en)
        XCTAssertTrue(en.contains("Dec"), en)
        XCTAssertFalse(en.contains("10:58"), en)
    }

    func testDifferentErasWithSameEraYearIncludeYear() {
        var japanese = Calendar(identifier: .japanese)
        japanese.timeZone = TimeZone(secondsFromGMT: 0)!
        let heisei1 = date(1989, 6, 1, 10, 0)
        let reiwa1 = date(2019, 6, 1, 15, 0)
        let formatted = HistoryTimestamp.format(heisei1, now: reiwa1, calendar: japanese, locale: Locale(identifier: "ja_JP"))
        XCTAssertTrue(formatted.contains("平成") || formatted.contains("1989"), formatted)
    }
}
