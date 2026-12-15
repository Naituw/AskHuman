import Foundation
import AHProtocol
import AHCore

/// Sample marks for the `marks` scenario (docs/specs/session-marks.md).
extension MockData {
    /// Five sessions with a mark: a letter with a label, an icon alone, a letter and a label of Chinese characters, an
    /// icon with a label, and one on the Office iMac. The rest of the sessions have none.
    public static func marks(now: Date) -> MarkBook {
        let at = UInt64(ms(now))
        var book = MarkBook()
        book.set(macId: homeMacId, entries: [
            MarkEntry(key: workingAgentKey, glyph: "T", color: "green", label: "tests", updatedAtMs: at - 5_000),
            MarkEntry(key: waitingAgentKey, glyph: "i:rocket", color: "orange", updatedAtMs: at - 4_000),
            MarkEntry(key: idleAgentKey, glyph: "R", color: "teal", label: "发布", updatedAtMs: at - 3_000),
            MarkEntry(key: endedAgentKey, glyph: "i:bug", color: "red", label: "docs", updatedAtMs: at - 2_000),
        ])
        book.set(macId: officeMacId, entries: [
            MarkEntry(key: officeAgentKey, glyph: "M", color: "violet", label: "migration", updatedAtMs: at - 1_000),
        ])
        return book
    }
}
