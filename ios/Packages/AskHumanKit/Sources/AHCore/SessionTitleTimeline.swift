import Foundation
import AHProtocol

/// The titles one Agent session has had, oldest first, as a Mac last said them (docs/specs/session-title-sync.md §7.5).
/// The phone keeps a timeline for the sessions it asked a Mac about, so the session info sheet can list them and the
/// History search can find a request by the title its session had when it was asked.
public struct SessionTitleTimeline: Equatable, Sendable {
    /// Cleaned (`SessionTitleChange.clean`): oldest first, none empty or repeated.
    public let changes: [SessionTitleChange]

    public init(_ changes: [SessionTitleChange]) {
        self.changes = SessionTitleChange.clean(changes)
    }

    /// A session has a history to show from its second title on.
    public var hasHistory: Bool { changes.count >= 2 }

    /// The title in force now: the last one.
    public var current: String? { changes.last?.title }

    /// The title in force at `ms`: the last change at or before it, none before the first one the Mac knew.
    public func title(at ms: Int64) -> String? {
        changes.last { $0.t <= ms }?.title
    }

    /// Words as the history compares them: ignoring case and runs of whitespace.
    static func flat(_ title: String) -> String {
        title.split(whereSeparator: \.isWhitespace).joined(separator: " ").lowercased()
    }

    /// The distinct titles the session had before the one in force, newest first.
    public var formerTitles: [String] {
        guard let current else { return [] }
        var seen: [String] = []
        var found: [String] = []
        for change in changes.dropLast().reversed() {
            let key = Self.flat(change.title)
            if key == Self.flat(current) || seen.contains(key) { continue }
            seen.append(key)
            found.append(change.title)
        }
        return found
    }

    /// Who gave a title, when that is known: a title rebuilt from older records was seen, but nothing says who set it.
    public enum Source: Equatable, Sendable {
        case agent, manual, auto
    }

    /// One title of the list the session info sheet shows.
    public struct Row: Identifiable, Equatable, Sendable {
        public var id: Int64 { startedMs }
        public let title: String
        public let startedMs: Int64
        public let source: Source?
        /// The title in force now.
        public let isCurrent: Bool

        public var startedAt: Date { Date(timeIntervalSince1970: TimeInterval(startedMs) / 1000) }
    }

    /// The titles newest first, the way the sheet lists them.
    public var rows: [Row] {
        changes.enumerated().reversed().map { index, change in
            Row(
                title: change.title,
                startedMs: change.t,
                source: Self.source(of: change.src),
                isCurrent: index == changes.count - 1
            )
        }
    }

    static func source(of text: String) -> Source? {
        switch text {
        case "agent": .agent
        case "manual": .manual
        case "auto": .auto
        default: nil
        }
    }

    /// The title this session had when a request of it was asked, when it differs from `snapshot` (what the Mac sent
    /// along with the request) and holds `query`: the former name a History search found the request by. `nil` when the
    /// request matches by what it carries itself, or no title of the session had the words.
    public func formerTitle(at ms: Int64, snapshot: String?, matching query: String) -> String? {
        guard let title = title(at: ms), title.localizedCaseInsensitiveContains(query) else { return nil }
        if let snapshot, Self.flat(snapshot) == Self.flat(title) { return nil }
        return title
    }
}
