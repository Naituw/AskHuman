import Foundation

/// Compact timestamp formatting for history list rows.
public enum HistoryTimestamp {
    /// Today shows only the time (`10:58`); earlier in the same calendar year shows month and day
    /// (`12月6日` / `Dec 6`); earlier years include the year (`2025年12月6日` / `Dec 6, 2025`).
    public static func format(
        _ date: Date,
        now: Date = Date(),
        calendar: Calendar = .current,
        locale: Locale = .current
    ) -> String {
        var style: Date.FormatStyle
        if calendar.isDate(date, inSameDayAs: now) {
            style = .dateTime.hour().minute().locale(locale)
        } else if calendar.isDate(date, equalTo: now, toGranularity: .year) {
            style = .dateTime.month().day().locale(locale)
        } else {
            style = .dateTime.year().month().day().locale(locale)
        }
        style.calendar = calendar
        style.timeZone = calendar.timeZone
        return date.formatted(style)
    }
}
