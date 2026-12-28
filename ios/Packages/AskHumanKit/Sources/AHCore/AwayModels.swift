import Foundation
import AHProtocol

// What the phone makes of the away state the Macs report (docs/specs/special-replies.md D31–D34, N9):
// every Mac keeps its own state, the phone only adds the Macs up.

/// What one session does on its own, as the user sees it.
public enum AwaySessionMode: String, Sendable, Equatable {
    /// Follows the global setting.
    case follow
    case away
    case mute
    /// Asks normally even while away mode is on.
    case normal
}

/// The directive the user attaches to an answer from the bar menu (docs/specs/special-replies.md D30): armed in the
/// panel above the bar, and applied by the Mac only when that answer is the one that wins.
public struct AnswerDirectiveChoice: Sendable, Equatable {
    public enum Kind: String, Sendable {
        /// Answer, then turn away mode on.
        case away
        /// Answer, then stop using AskHuman in this session.
        case mute
    }

    public var kind: Kind
    /// For away: only the asking session instead of every Agent. Mute is always about the asking session.
    public var sessionOnly: Bool
    /// For away: what the Agents are told with every automatic reply.
    public var note: String

    public init(kind: Kind, sessionOnly: Bool = false, note: String = "") {
        self.kind = kind
        self.sessionOnly = sessionOnly
        self.note = note
    }

    public static let away = AnswerDirectiveChoice(kind: .away)
    public static let mute = AnswerDirectiveChoice(kind: .mute, sessionOnly: true)

    /// The wire form.
    public var wire: AnswerDirective {
        switch kind {
        case .away:
            return AnswerDirective(kind: "away", scope: sessionOnly ? "session" : "global", note: AwayNote.clean(note))
        case .mute:
            return AnswerDirective(kind: "mute", scope: "session")
        }
    }
}

public enum ComputerMode: Sendable, Hashable {
    case normal, away, paused
}

/// The Macs' away states added up, for the strip above the tab bar and the start sheet.
public struct AwayOverview: Equatable, Sendable {
    public struct Entry: Equatable, Sendable, Identifiable {
        public var id: String
        public var name: String
        /// The Mac answers right now.
        public var online: Bool
        /// The Mac has away mode at all (older Macs do not).
        public var supported: Bool
        public var global: AwayGlobal?
        public var muteAll: Bool?
        public var pausedSinceMs: Int64?
        public var mode: ComputerMode {
            if muteAll == true { return .paused }
            return global == nil ? .normal : .away
        }

        public func canSet(_ mode: ComputerMode) -> Bool {
            online && supported && (mode != .paused || muteAll != nil)
        }
        /// Sessions of this Mac that are away on their own / stopped using AskHuman.
        public var awaySessions: Int
        public var muteSessions: Int
        public var escalatedWaiting: Int
    }

    // A sole target has no checkbox. Keep its identity across reconnects and gate submission on canSet.
    public static func initialSelection(_ targets: [Entry], for mode: ComputerMode) -> Set<String> {
        if targets.count == 1 { return [targets[0].id] }
        return Set(targets.filter { mode == .away && $0.mode == .normal && $0.canSet(mode) }.map(\.id))
    }

    public var macs: [Entry]

    public init(macs: [MacState]) {
        self.macs = macs.map { mac in
            let sessions = mac.away?.sessions ?? []
            return Entry(
                id: mac.id, name: mac.name, online: mac.link == .online, supported: mac.caps.away,
                global: mac.away?.global, muteAll: mac.away?.muteAll, pausedSinceMs: mac.away?.pausedSinceMs,
                awaySessions: sessions.filter { $0.mode == "away" }.count,
                muteSessions: sessions.filter { $0.mode == "mute" }.count,
                escalatedWaiting: mac.away?.escalatedWaiting ?? 0
            )
        }
    }

    /// Macs whose global switch is on.
    public var globalMacs: [Entry] { macs.filter { $0.mode == .away } }
    public var active: [Entry] { macs.filter { $0.mode != .normal } }
    public var paused: [Entry] { macs.filter { $0.mode == .paused } }
    public var singleActive: Entry? { active.count == 1 ? active.first : nil }

    /// A computer is automatically replying. A pause has its own strip action.
    public var isGlobal: Bool { !globalMacs.isEmpty }

    /// Sessions away on their own, over all Macs.
    public var sessionAway: Int { macs.reduce(0) { $0 + $1.awaySessions } }

    /// The earliest start among the global switches.
    public var since: Date? {
        globalMacs.compactMap(\.global?.sinceMs).min().map { Date(timeIntervalSince1970: Double($0) / 1000) }
    }

    /// Automatic replies handed out by the global switches.
    public var replies: Int { globalMacs.reduce(0) { $0 + ($1.global?.replies ?? 0) } }

    /// Escalated questions that still wait, over all Macs.
    public var escalatedWaiting: Int { macs.reduce(0) { $0 + $1.escalatedWaiting } }

    /// Macs a new global switch can go to: online and with away mode.
    public var startable: [Entry] { macs.filter { $0.online && $0.supported } }

    /// Whether the start control is worth showing at all: some Mac has away mode.
    public var canStart: Bool { macs.contains { $0.supported } }

    /// The note of the global switch; with several Macs, the first one that has a note.
    public var note: String? { globalMacs.compactMap(\.global?.note).first }

    /// What the session of an Agent does on its own, as its Mac last reported it.
    public static func mode(of agent: AgentView, on mac: MacState?) -> AwaySessionMode {
        guard let session = mac?.away?.sessions.first(where: { $0.sessionId == agent.sessionId }) else { return .follow }
        return AwaySessionMode(rawValue: session.mode) ?? .follow
    }

    /// Whether the Agent's session is away right now: its own setting, else the Mac's global switch.
    public static func isAway(agent: AgentView, on mac: MacState?) -> Bool {
        if mac?.away?.muteAll == true { return false }
        switch mode(of: agent, on: mac) {
        case .away: return true
        case .mute, .normal: return false
        case .follow: return mac?.away?.global != nil
        }
    }
}
