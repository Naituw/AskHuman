import AppIntents
import Foundation
import AHCore
import AHProtocol

/// Command-specific computer mode choices so localized command summaries use mode nouns
/// rather than combining state adjectives with command verbs.
enum ComputerModeOption: String, AppEnum, Sendable {
    case normal
    case away
    case paused

    static let typeDisplayRepresentation = TypeDisplayRepresentation(name: "Computer Mode")

    static let caseDisplayRepresentations: [ComputerModeOption: DisplayRepresentation] = [
        .normal: DisplayRepresentation(
            title: LocalizedStringResource("intent.mode.normal", defaultValue: "Normal"),
            image: .init(systemName: "checkmark.circle")
        ),
        .away: DisplayRepresentation(
            title: LocalizedStringResource("intent.mode.away", defaultValue: "Away"),
            image: .init(systemName: "moon.fill")
        ),
        .paused: DisplayRepresentation(
            title: LocalizedStringResource("intent.mode.paused", defaultValue: "Paused"),
            image: .init(systemName: "pause.circle.fill")
        ),
    ]

    var coreMode: ComputerMode {
        switch self {
        case .normal: .normal
        case .away: .away
        case .paused: .paused
        }
    }

    init(coreMode: ComputerMode) {
        switch coreMode {
        case .normal: self = .normal
        case .away: self = .away
        case .paused: self = .paused
        }
    }
}

/// Reported aggregate computer status, distinguishing mixed multi-device states and offline devices.
enum ComputerStatusModeOption: String, AppEnum, Sendable {
    case normal
    case away
    case paused
    case mixed
    case unavailable

    static let typeDisplayRepresentation = TypeDisplayRepresentation(name: "Computer Status Mode")

    static let caseDisplayRepresentations: [ComputerStatusModeOption: DisplayRepresentation] = [
        .normal: DisplayRepresentation(title: "Normal", image: .init(systemName: "checkmark.circle")),
        .away: DisplayRepresentation(title: "Away", image: .init(systemName: "moon.fill")),
        .paused: DisplayRepresentation(title: "Paused", image: .init(systemName: "pause.circle.fill")),
        .mixed: DisplayRepresentation(title: "Mixed", image: .init(systemName: "slider.horizontal.3")),
        .unavailable: DisplayRepresentation(title: "Offline", image: .init(systemName: "wifi.slash")),
    ]

    var coreStatusMode: ComputerStatusMode {
        switch self {
        case .normal: .normal
        case .away: .away
        case .paused: .paused
        case .mixed: .mixed
        case .unavailable: .unavailable
        }
    }

    init(coreStatusMode: ComputerStatusMode) {
        switch coreStatusMode {
        case .normal: self = .normal
        case .away: self = .away
        case .paused: self = .paused
        case .mixed: self = .mixed
        case .unavailable: self = .unavailable
        }
    }
}

enum AwayActionOption: String, AppEnum, Sendable {
    case on
    case off
    case toggle

    static let typeDisplayRepresentation = TypeDisplayRepresentation(name: "Away Action")

    static let caseDisplayRepresentations: [AwayActionOption: DisplayRepresentation] = [
        .on: DisplayRepresentation(title: "Turn On", image: .init(systemName: "moon.fill")),
        .off: DisplayRepresentation(title: "Turn Off", image: .init(systemName: "sun.max.fill")),
        .toggle: DisplayRepresentation(title: "Toggle", image: .init(systemName: "arrow.triangle.2.circlepath")),
    ]

    var toggleAction: ToggleAction {
        switch self {
        case .on: .on
        case .off: .off
        case .toggle: .toggle
        }
    }
}

enum FocusComputerModeOption: String, AppEnum, Sendable {
    case unchanged
    case away
    case paused
    case normal

    static let typeDisplayRepresentation = TypeDisplayRepresentation(name: "Computer Mode")

    static let caseDisplayRepresentations: [FocusComputerModeOption: DisplayRepresentation] = [
        .unchanged: DisplayRepresentation(title: "Unchanged"),
        .away: DisplayRepresentation(
            title: LocalizedStringResource("intent.mode.away", defaultValue: "Away"),
            image: .init(systemName: "moon.fill")
        ),
        .paused: DisplayRepresentation(
            title: LocalizedStringResource("intent.mode.paused", defaultValue: "Paused"),
            image: .init(systemName: "pause.circle.fill")
        ),
        .normal: DisplayRepresentation(
            title: LocalizedStringResource("intent.mode.normal", defaultValue: "Normal"),
            image: .init(systemName: "checkmark.circle")
        ),
    ]

    var coreChoice: FocusComputerModeChoice {
        switch self {
        case .unchanged: .unchanged
        case .away: .away
        case .paused: .paused
        case .normal: .normal
        }
    }
}

enum FocusUrgentOption: String, AppEnum, Sendable {
    case unchanged
    case on
    case off

    static let typeDisplayRepresentation = TypeDisplayRepresentation(name: "Urgent Notifications")

    static let caseDisplayRepresentations: [FocusUrgentOption: DisplayRepresentation] = [
        .unchanged: DisplayRepresentation(title: "Unchanged"),
        .on: DisplayRepresentation(title: "On", image: .init(systemName: "bell.badge.fill")),
        .off: DisplayRepresentation(title: "Off", image: .init(systemName: "bell.slash")),
    ]

    var coreChoice: FocusUrgentChoice {
        switch self {
        case .unchanged: .unchanged
        case .on: .on
        case .off: .off
        }
    }
}

enum UrgentNotificationsActionOption: String, AppEnum, Sendable {
    case on
    case off
    case toggle

    static let typeDisplayRepresentation = TypeDisplayRepresentation(name: "Urgent Notifications Action")

    static let caseDisplayRepresentations: [UrgentNotificationsActionOption: DisplayRepresentation] = [
        .on: DisplayRepresentation(title: "Turn On", image: .init(systemName: "bell.badge.fill")),
        .off: DisplayRepresentation(title: "Turn Off", image: .init(systemName: "bell.slash")),
        .toggle: DisplayRepresentation(title: "Toggle", image: .init(systemName: "arrow.triangle.2.circlepath")),
    ]

    var toggleAction: ToggleAction {
        switch self {
        case .on: .on
        case .off: .off
        case .toggle: .toggle
        }
    }
}

enum SessionAwayOption: String, AppEnum, Sendable {
    case follow
    case away
    case normal
    case mute

    static let typeDisplayRepresentation = TypeDisplayRepresentation(name: "Session Mode")

    static let caseDisplayRepresentations: [SessionAwayOption: DisplayRepresentation] = [
        .follow: DisplayRepresentation(title: "Follow Global Mode", image: .init(systemName: "arrow.uturn.backward")),
        .away: DisplayRepresentation(title: "Away Mode", image: .init(systemName: "moon.fill")),
        .normal: DisplayRepresentation(title: "Ask Normally During Away", image: .init(systemName: "checkmark.circle")),
        .mute: DisplayRepresentation(title: "Stop Using AskHuman", image: .init(systemName: "speaker.slash.fill")),
    ]

    var wireSetting: AwaySessionSetting {
        switch self {
        case .follow: .follow
        case .away: .away
        case .normal: .normal
        case .mute: .mute
        }
    }
}

enum AppSectionOption: String, AppEnum, Sendable {
    case inbox
    case agents
    case todos
    case history
    case macs

    static let typeDisplayRepresentation = TypeDisplayRepresentation(name: "Section")

    static let caseDisplayRepresentations: [AppSectionOption: DisplayRepresentation] = [
        .inbox: DisplayRepresentation(title: "Inbox", image: .init(systemName: "tray.full")),
        .agents: DisplayRepresentation(title: "Agents", image: .init(systemName: "person.2.wave.2")),
        .todos: DisplayRepresentation(title: "Todos", image: .init(systemName: "checklist")),
        .history: DisplayRepresentation(title: "History", image: .init(systemName: "clock.arrow.circlepath")),
        .macs: DisplayRepresentation(title: "Connect", image: .init(systemName: "desktopcomputer")),
    ]

    var appTab: AppTab {
        switch self {
        case .inbox: .inbox
        case .agents: .agents
        case .todos: .todos
        case .history: .history
        case .macs: .macs
        }
    }
}

/// Agent families matching `AgentStyle.knownKinds`.
enum AgentKindOption: String, AppEnum, Sendable {
    case claude
    case cursor
    case codex
    case grok
    case pi
    case antigravity
    case dsh

    static let typeDisplayRepresentation = TypeDisplayRepresentation(name: "Agent Type")

    static let caseDisplayRepresentations: [AgentKindOption: DisplayRepresentation] = [
        .claude: DisplayRepresentation(title: "Claude Code"),
        .cursor: DisplayRepresentation(title: "Cursor"),
        .codex: DisplayRepresentation(title: "Codex"),
        .grok: DisplayRepresentation(title: "Grok"),
        .pi: DisplayRepresentation(title: "Pi"),
        .antigravity: DisplayRepresentation(title: "Antigravity"),
        .dsh: DisplayRepresentation(title: "DeepSeek Harness"),
    ]
}

enum AgentStateFilterOption: String, AppEnum, Sendable {
    case active
    case waiting
    case working
    case idle
    case ended
    case all

    static let typeDisplayRepresentation = TypeDisplayRepresentation(name: "Agent State")

    static let caseDisplayRepresentations: [AgentStateFilterOption: DisplayRepresentation] = [
        .active: DisplayRepresentation(title: "Active"),
        .waiting: DisplayRepresentation(title: "Waiting for You"),
        .working: DisplayRepresentation(title: "Working"),
        .idle: DisplayRepresentation(title: "Idle"),
        .ended: DisplayRepresentation(title: "Ended"),
        .all: DisplayRepresentation(title: "All"),
    ]

    var queryFilter: AgentStateQueryFilter {
        switch self {
        case .active: .active
        case .waiting: .waiting
        case .working: .working
        case .idle: .idle
        case .ended: .ended
        case .all: .all
        }
    }
}

/// Localized live Agent session state matching `Design/AgentState.swift` vocabulary while keeping
/// stable raw machine values.
enum AgentSessionStateOption: String, AppEnum, Sendable {
    case waiting
    case working
    case waitingChildren
    case parkedOnBackground
    case idle
    case ended

    static let typeDisplayRepresentation = TypeDisplayRepresentation(name: "Agent Session State")

    static let caseDisplayRepresentations: [AgentSessionStateOption: DisplayRepresentation] = [
        .waiting: DisplayRepresentation(title: "Waiting for You", image: .init(systemName: "questionmark.bubble.fill")),
        .working: DisplayRepresentation(title: "Working", image: .init(systemName: "bolt.fill")),
        .waitingChildren: DisplayRepresentation(title: "Waiting for sub-agents", image: .init(systemName: "person.2")),
        .parkedOnBackground: DisplayRepresentation(title: "Waiting for background tasks", image: .init(systemName: "clock")),
        .idle: DisplayRepresentation(title: "Idle", image: .init(systemName: "circle")),
        .ended: DisplayRepresentation(title: "Ended", image: .init(systemName: "checkmark.circle")),
    ]

    init(snapshot: AgentSessionSnapshot) {
        switch snapshot.state {
        case "waiting":
            self = .waiting
        case "ended":
            self = .ended
        case "working":
            if snapshot.isWaitingChildren {
                self = .waitingChildren
            } else if snapshot.isParkedOnBackground {
                self = .parkedOnBackground
            } else {
                self = .working
            }
        default:
            self = .idle
        }
    }

    var localizedTitle: String {
        switch self {
        case .waiting: String(localized: "Waiting for You")
        case .working: String(localized: "Working")
        case .waitingChildren: String(localized: "Waiting for sub-agents")
        case .parkedOnBackground: String(localized: "Waiting for background tasks")
        case .idle: String(localized: "Idle")
        case .ended: String(localized: "Ended")
        }
    }

    var symbol: String {
        switch self {
        case .waiting: "questionmark.bubble.fill"
        case .working: "bolt.fill"
        case .waitingChildren: "person.2"
        case .parkedOnBackground: "clock"
        case .ended: "checkmark.circle"
        case .idle: "circle"
        }
    }
}
