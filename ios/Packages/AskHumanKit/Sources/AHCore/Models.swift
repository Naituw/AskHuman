import Foundation
import AHMarkdown
import AHProtocol
import AHStore

// MARK: connection

public enum ConnectionPhase: Sendable, Equatable {
    /// Nothing to do: the app is in the background, or no Mac is paired.
    case idle
    case connecting(via: String)
    case connected(via: String)
    /// Waiting before the next attempt.
    case backoff(retryAt: Date, reason: String)
    /// The broker refused the credentials or the subscriptions; retrying cannot help.
    case refused(String)
}

/// How reachable one Mac is right now.
public enum MacLink: Sendable, Equatable {
    /// The broker link is coming up, or the handshake with the Mac is in progress.
    case connecting
    /// Handshake and snapshots done: requests flow.
    case online
    /// The broker is reachable but the Mac is not.
    case macOffline
    /// The broker cannot be reached.
    case brokerDown
}

public struct MacState: Identifiable, Sendable, Equatable {
    public var update: String?
    public var isUpdating: Bool { update == "updating" || update == "recovering" }
    public var id: String
    /// Name shown to the user: the alias when set, else the Mac's own name.
    public var name: String
    public var macName: String
    public var alias: String?
    /// Hardware icon reported by the Mac itself.
    public var macIcon: String?
    /// Local override chosen on this phone for this Mac.
    public var iconOverride: String?
    public var effectiveIcon: DeviceIcon { DeviceIcon.effective(override: iconOverride, reported: macIcon, fallback: .imac) }
    public var link: MacLink
    public var isDirectMode: Bool = false
    public var directConnected: Bool = false
    public var caps: Caps
    public var slot: SlotInfo?
    public var pairedAt: Date
    public var lastSeenAt: Date?
    public var pendingCount: Int
    /// Push registration status the Mac reported (`ok`, `missing`, `gone`, `error`).
    public var pushStatus: String?
    /// The Mac's away state as of its last report; `nil` until it reported one this session (and for
    /// Macs without away mode).
    public var away: AwayState?

    public init(
        id: String, name: String, macName: String, alias: String?, macIcon: String? = nil, iconOverride: String? = nil,
        link: MacLink, caps: Caps, slot: SlotInfo?, pairedAt: Date, lastSeenAt: Date?, pendingCount: Int,
        pushStatus: String?, away: AwayState? = nil, update: String? = nil, directConnected: Bool = false, isDirectMode: Bool = false
    ) {
        self.update = update
        self.id = id
        self.name = name
        self.macName = macName
        self.alias = alias
        self.macIcon = macIcon
        self.iconOverride = iconOverride
        self.link = link
        self.directConnected = directConnected
        self.isDirectMode = isDirectMode
        self.caps = caps
        self.slot = slot
        self.pairedAt = pairedAt
        self.lastSeenAt = lastSeenAt
        self.pendingCount = pendingCount
        self.pushStatus = pushStatus
        self.away = away
    }
}

// MARK: freshness

/// What the phone is doing to bring its lists up to date: the UI shows a calm "Updating…" in the
/// title while it lasts, never a banner that pops in and out.
public enum SyncStatus: Sendable, Equatable {
    /// Every Mac that can be reached has answered: the lists are current.
    case upToDate
    /// The broker or a Mac has not answered yet, so what is shown may be a cached copy.
    case updating
    /// The broker cannot be reached; the app keeps trying.
    case reconnecting
    /// The broker refused the connection; waiting does not help.
    case refused
}

/// Whether an empty list can be trusted to be empty.
public enum ListReadiness: Sendable, Equatable {
    /// At least one Mac answered and none is still on its way.
    case ready
    /// A Mac has not answered yet: an empty list says nothing.
    case loading
    /// No Mac can be reached (the broker is down, or every Mac is offline).
    case unreachable
}

extension EngineState {
    public var syncStatus: SyncStatus {
        if macs.allSatisfy(\.isDirectMode) {
            return macs.contains { $0.link == .connecting } ? .updating : .upToDate
        }
        switch phase {
        case .refused: return .refused
        case .backoff: return .reconnecting
        case .idle, .connecting: return .updating
        case .connected: return macs.contains { $0.link == .connecting } ? .updating : .upToDate
        }
    }

    /// Mac by Mac, `.connecting` is the only state that says "not known yet": an offline Mac or a
    /// dead broker is an answer, and an empty list is then empty because nothing can be seen.
    public var listReadiness: ListReadiness {
        guard !macs.isEmpty else { return .ready }
        if macs.contains(where: { $0.link == .connecting }) { return .loading }
        if macs.contains(where: { $0.link == .online }) { return .ready }
        return .unreachable
    }
}

// MARK: requests

public enum RequestState: Sendable, Equatable {
    case pending
    /// Submitted, waiting for the Mac's acknowledgement.
    case sending(clientMsgId: String, since: Date)
    /// The last submission did not get through (timeout, rejected as invalid, …).
    case failed(clientMsgId: String, reason: String)

    package var submissionId: String? {
        switch self {
        case .pending: nil
        case .sending(let id, _), .failed(let id, _): id
        }
    }
}

public enum NoteReplyRejection: String, Sendable {
    case needsWake, unavailable

    public var mode: NoteReplyMode {
        switch self {
        case .needsWake: return .wake
        case .unavailable: return .off
        }
    }
}

public struct InboxItem: Identifiable, Sendable, Equatable {
    public var id: String
    public var macId: String
    public var macName: String
    public var requestId: String
    public var summary: RequestSummary
    /// Full content once it arrived; `nil` while only the summary is known.
    public var view: RequestView?
    /// When the phone first learned of the request, independently of when the Agent asked.
    public var receivedAt: Date
    public var unread: Bool
    public var state: RequestState
    /// The visible answer.submit envelope's action. Confirmations have no action field.
    public var submissionAction: String?

    public var noteReplyRejection: NoteReplyRejection? {
        guard view?.ask?.isNote == true, case .failed(_, let reason) = state else { return nil }
        return NoteReplyRejection(rawValue: reason)
    }

    /// When the Agent asked, also available before the full content has arrived.
    public var createdAt: Date { Date(timeIntervalSince1970: TimeInterval(summary.createdAt) / 1000) }

    /// Title of the Agent session that asks, when the Mac told one.
    public var sessionTitle: String? { SessionTitle.clean(view?.sessionTitle ?? summary.sessionTitle) }

    /// What names the request in lists and banners: its session's title, else the Agent.
    public var displayTitle: String { sessionTitle ?? summary.agent.label }

    /// The request names a project, so a todo can be added to it from the request page (the Mac skips a
    /// blank key the same way when it looks for the projects of the requests it is waiting on).
    public var hasProject: Bool { !summary.project.key.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

    public init(
        macId: String, macName: String, requestId: String, summary: RequestSummary, view: RequestView?,
        receivedAt: Date, unread: Bool, state: RequestState, submissionAction: String? = nil
    ) {
        self.id = CachedRequest.key(macId, requestId)
        self.macId = macId
        self.macName = macName
        self.requestId = requestId
        self.summary = summary
        self.view = view
        self.receivedAt = receivedAt
        self.unread = unread
        self.state = state
        self.submissionAction = submissionAction
    }
}

/// How a note identifies itself on a live request and in either history.
public protocol AgentNote {
    var awayReport: Bool { get }
}

extension AskView: AgentNote {}
extension SessionExchange: AgentNote {}

public extension AgentNote {
    var noteTitle: LocalizedStringResource { awayReport ? "Away report" : "Note" }
    var noteMessageTitle: LocalizedStringResource { awayReport ? "Away report · no reply needed" : "Note · no reply needed" }
}

extension RequestView {
    /// What an inbox row and a notification say about the request, worded as the Mac words it (`preview_of` in
    /// `src-tauri/src/ios/gateway/requests.rs`): an ask has its message, else the first question that says anything,
    /// and a confirmation its summary, else its title. Each is flattened to one plain line and cut (`PreviewLine`).
    public var previewLine: String {
        let sources: [String]
        if let ask {
            sources = [ask.message.text] + ask.questions.map(\.text)
        } else if let confirm {
            sources = [confirm.detail.summary, confirm.title]
        } else {
            sources = []
        }
        return sources.lazy.map { PreviewLine.make($0) }.first { !$0.isEmpty } ?? ""
    }
}

extension HistoryEntry {
    /// What a history row says about the entry: the start of its message, flattened to one line (`PreviewLine`).
    /// A confirmation has its title, and a note with no words has its first file or the Agent that left it.
    public var headline: String {
        guard let ask = request.ask else { return request.confirm?.title ?? "" }
        guard ask.isNote else { return request.previewLine }
        let words = PreviewLine.make(ask.message.text)
        return words.isEmpty ? (ask.message.files.first?.name ?? request.agent.label) : words
    }
}

// MARK: pairing

public enum PairingFailure: Sendable, Equatable {
    case invalidCode
    case expired
    /// The code belongs to another broker account than the Macs already paired.
    case differentBroker
    case brokerUnreachable(String)
    case authFailed
    /// The Mac user refused (`rejected`, `cancelled`, `unsupported`, `invalid`).
    case rejected(String)
    case timeout
    case failed(String)
}

public enum PairingStage: Sendable, Equatable {
    /// Connecting to the broker.
    case connecting
    /// The request is out; the Mac has not reacted yet.
    case waitingForMac
    /// The Mac shows its confirmation dialog.
    case macConfirming
    /// The Mac allowed it; finishing the handshake.
    case finishing
    case done(macId: String)
    case failed(PairingFailure)
}

public struct PairingState: Sendable, Equatable {
    public var stage: PairingStage
    public var macName: String
    /// Six-digit check code, to compare with the one on the Mac.
    public var sas: String?
    public var expiresAt: Date
    /// False while the irreversible pairing confirmation is being sent.
    public var canCancel: Bool

    public init(stage: PairingStage, macName: String, sas: String?, expiresAt: Date, canCancel: Bool = true) {
        self.stage = stage
        self.macName = macName
        self.sas = sas
        self.expiresAt = expiresAt
        self.canCancel = canCancel
    }
}

// MARK: push

public enum PushStatus: Sendable, Equatable {
    /// No device token yet (permission not asked or denied).
    case noToken
    /// The Mac pairing code did not carry a relay address.
    case noRelay
    case registering
    case registered(expiresAt: Date)
    case failed(String)
}

// MARK: engine state

/// Everything the UI shows, as one value. The engine publishes a fresh snapshot after every change.
public struct EngineState: Sendable, Equatable {
    public var phase: ConnectionPhase
    public var foreground: Bool
    public var macs: [MacState]
    /// Pending requests of every Mac, newest first.
    public var inbox: [InboxItem]
    /// Ids of the requests taken off the lists with "Remove for now" (docs/specs/ios-offline-remove.md). They are not in
    /// `inbox`, but they are still there: their drafts are kept, and the next snapshot of their Mac brings them back.
    public var removedForNowIds: Set<String>
    public var pairing: PairingState?
    /// A message was dropped because the clocks of the phone and a Mac disagree by too much.
    public var clockSkew: Bool
    public var push: PushStatus
    /// Bumps whenever the local history changed.
    public var historyRevision: Int
    public var traffic: TrafficStats?
    public var brokerTraffic: BrokerTraffic?
    public var trafficStorageIssue: Bool
    /// `host` of the broker (for the Mac screen); `nil` before the first pairing.
    public var brokerHost: String?
    /// Agent sessions of every Mac that is online (active ones first).
    public var agents: [AgentItem]
    /// Live watches that are open, by `AgentItem.id`.
    public var watches: [String: WatchState]
    /// What a new task may choose from, by Mac id.
    public var taskOptions: [String: TaskOptionsState]
    public var refreshingTaskOptions: Set<String> = []
    public var taskSkills: [TaskSkillsKey: TaskSkillsState]
    /// TODOs offered per workspace, by `macId|workspaceId`.
    public var taskTodos: [String: [TodoOption]]
    /// Tasks created from this phone, newest first.
    public var tasks: [TaskProgress]
    /// The marks the Macs put on their sessions (docs/specs/session-marks.md).
    public var marks: MarkBook

    public init(
        phase: ConnectionPhase = .idle, foreground: Bool = false, macs: [MacState] = [], inbox: [InboxItem] = [],
        removedForNowIds: Set<String> = [],
        pairing: PairingState? = nil, clockSkew: Bool = false, push: PushStatus = .noToken, historyRevision: Int = 0,
        traffic: TrafficStats? = nil, brokerTraffic: BrokerTraffic? = nil, trafficStorageIssue: Bool = false, brokerHost: String? = nil, agents: [AgentItem] = [], watches: [String: WatchState] = [:],
        taskOptions: [String: TaskOptionsState] = [:], refreshingTaskOptions: Set<String> = [],
        taskSkills: [TaskSkillsKey: TaskSkillsState] = [:],
        taskTodos: [String: [TodoOption]] = [:], tasks: [TaskProgress] = [], marks: MarkBook = MarkBook()
    ) {
        self.phase = phase
        self.foreground = foreground
        self.macs = macs
        self.inbox = inbox
        self.removedForNowIds = removedForNowIds
        self.pairing = pairing
        self.clockSkew = clockSkew
        self.push = push
        self.historyRevision = historyRevision
        self.traffic = traffic
        self.brokerTraffic = brokerTraffic
        self.trafficStorageIssue = trafficStorageIssue
        self.brokerHost = brokerHost
        self.agents = agents
        self.watches = watches
        self.taskOptions = taskOptions
        self.refreshingTaskOptions = refreshingTaskOptions
        self.taskSkills = taskSkills
        self.taskTodos = taskTodos
        self.tasks = tasks
        self.marks = marks
    }
}

public struct RequestFinishedEvent: Equatable, Sendable {
    public var macId: String
    public var requestId: String
    public var outcome: HistoryOutcome
    public var by: String?
    public var receivedOnly: Bool

    public init(macId: String, requestId: String, outcome: HistoryOutcome, by: String?, receivedOnly: Bool = false) {
        self.macId = macId
        self.requestId = requestId
        self.outcome = outcome
        self.by = by
        self.receivedOnly = receivedOnly
    }
}

/// One-off happenings the UI reacts to (notifications to clear, toasts, haptics).
public enum EngineEvent: Sendable, Equatable {
    /// A foreground delivery. Quiet notes only light the unread indicator. Snapshots never alert.
    /// The phone's monotonic receipt time lets the UI discard events queued before reactivation.
    case requestArrived(macId: String, requestId: String, glowOnly: Bool = false, observedAt: ContinuousClock.Instant = .now)
    case requestFinished(macId: String, requestId: String, outcome: HistoryOutcome, by: String?, receivedOnly: Bool = false)
    case requestsFinished([RequestFinishedEvent])
    case submissionFailed(macId: String, requestId: String, reason: String)
    case macUnpaired(macId: String, macName: String)
    case pairingFinished(macId: String)
    /// A followed Agent finished or failed (a Mac older than `docs/specs/ios-follow-narrowing.md` also
    /// reports one that waits for an answer somewhere else).
    case followEvent(macId: String, event: FollowEvent)
    /// The Mac refused to follow one more Agent (the limit is reached).
    case followRefused(macId: String, agentKey: String)
    /// The Agent picked up the messages queued for it.
    case interjectConsumed(macId: String, agentKey: String)
    /// The todos of a Mac changed (`todo.changed`); `rev` is the signature of its todo store.
    case todoChanged(macId: String, rev: UInt64)
}

public enum BackendError: Error, Sendable, Equatable, LocalizedError {
    /// The Mac is not reachable, so the message cannot be sent (nothing is queued).
    case macOffline
    case unknownRequest
    case unknownMac
    case tooLarge
    case invalid(String)
    case timedOut
    case cancelled
    case unavailable(String)
    /// The Mac refused the message; the reason is a short code (`notWorking`, `unsupported`, `empty`, …).
    case rejected(String)

    public var errorDescription: String? {
        switch self {
        case .macOffline: return "The Mac is offline."
        case .unknownRequest: return "The request is no longer available."
        case .unknownMac: return "Unknown Mac."
        case .tooLarge: return "The file is too large."
        case .invalid(let reason): return reason
        case .timedOut: return "Timed out."
        case .cancelled: return "Cancelled."
        case .unavailable(let reason): return reason
        case .rejected(let reason): return reason
        }
    }
}

/// A file the user attached to a reply (read from the photo library, camera or files app).
public struct UploadSource: Sendable, Equatable {
    /// A note attachment keeps its draft identity when the same submission is retried.
    public var draftAttachmentId: String?
    public var name: String
    public var mime: String
    public var data: Data
    public var isImage: Bool

    public init(name: String, mime: String, data: Data, isImage: Bool, draftAttachmentId: String? = nil) {
        self.draftAttachmentId = draftAttachmentId
        self.name = name
        self.mime = mime
        self.data = data
        self.isImage = isImage
    }
}
