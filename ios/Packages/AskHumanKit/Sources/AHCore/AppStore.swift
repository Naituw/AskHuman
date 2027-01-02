import Foundation
import Observation
import AHProtocol
import AHStore

public enum AppTab: String, Hashable, Sendable, CaseIterable {
    case inbox, agents, todos, history, macs
}

public enum InboxFilter: Hashable, Sendable {
    case all
    case mac(String)
    case asks
    case confirms
}

/// A group of pending requests of one project on one Mac.
public struct InboxSection: Identifiable, Equatable, Sendable {
    public var id: String
    public var projectName: String
    public var macId: String
    public var macName: String
    public var items: [InboxItem]
    public var latest: Date
}

/// What became of a request that disappeared from the inbox while the user had it open.
public struct FinishedRequest: Equatable, Sendable {
    public var outcome: HistoryOutcome
    public var by: String?
    public var at: Date
}

/// A request of ours that the Mac has just accepted. Its page shows the receipt for a moment before
/// the app moves on, so that the end of one request and the start of the next cannot be mistaken
/// for each other.
public struct SentReceipt: Equatable, Sendable {
    public var id = UUID()
    /// The request that was sent (`macId/requestId`).
    public var from: String
    public var outcome: HistoryOutcome
    public var receivedOnly: Bool = false
    /// Who asked, as it was when the request was sent. The receipt outlives the request (it is shown
    /// again on the next page as that one slides in, when the request is closed and its details are
    /// forgotten), so it has to bring its own copy.
    public var summary: RequestSummary?
    /// The request the app moved on to, once it has: that page slides in over the receipt. A page that
    /// is opened any other way (a tap on the list, a notification) has nothing to do with it.
    public var next: String?
}

/// The pill over the request the app moved on to: what was sent and how many requests wait.
public struct SentNote: Identifiable, Equatable, Sendable {
    public var id = UUID()
    /// Inbox rows still waiting, the one on screen included.
    public var remaining: Int
    public var receivedOnly: Bool = false
}

/// How long the steps of moving on last; tests shorten them.
public struct AdvanceTiming: Equatable, Sendable {
    /// The receipt stays on the sent page this long before the next request slides in.
    public var hold: Duration
    /// The receipt stays set this long after the move. The next page takes it over (it slides in over a
    /// copy of it) and a page that goes back to the list is being popped with it on: neither may find it
    /// gone before the movement has come to rest.
    public var settle: Duration
    /// The pill over the next request stays this long.
    public var note: Duration

    public static let standard = AdvanceTiming(hold: .milliseconds(700), settle: .milliseconds(800), note: .milliseconds(2500))
    public static let immediate = AdvanceTiming(hold: .zero, settle: .zero, note: .milliseconds(200))
}

/// What a tapped notification said about its request. The page shows it while the request itself is
/// still on its way: a request that came by push is not on the phone until the Macs have answered.
public struct NotificationHint: Equatable, Sendable {
    public var title: String
    public var subtitle: String
    public var body: String

    public init(title: String, subtitle: String = "", body: String = "") {
        self.title = title
        self.subtitle = subtitle
        self.body = body
    }
}

/// What a page can say about a request it has no content for.
public enum MissingRequest: Equatable, Sendable {
    /// Nothing is known yet: the app is still starting, or the request's Mac has not answered. The
    /// request may be on its way.
    case loading
    /// The Mac cannot be reached, so nothing can be said about the request either way.
    case unreachable
    /// The Mac answered and does not have it: it was answered or cancelled elsewhere.
    case gone
}

/// A short message over the app: a new request, a failure, a notice.
public struct Banner: Identifiable, Equatable, Sendable {
    public enum Kind: Sendable, Equatable {
        case request(macId: String, requestId: String)
        /// A followed Agent finished (`done`) or failed (`failed`); a Mac older than
        /// `docs/specs/ios-follow-narrowing.md` also reports `waiting` (it asks something).
        case agent(macId: String, agentKey: String, event: String)
        case info
        case warning
    }

    public var id = UUID()
    public var kind: Kind
    public var title: String
    public var subtitle: String?

    public init(kind: Kind, title: String, subtitle: String? = nil) {
        self.kind = kind
        self.title = title
        self.subtitle = subtitle
    }
}

/// Everything the screens observe. It follows a `RemoteBackend` (the real engine or the mock),
/// derives the lists the UI needs and carries the user's actions back.
@MainActor
@Observable
public final class AppStore {
    public private(set) var state = EngineState()
    // Fine-grained @Observable slices updated only on actual diffs so per-packet traffic updates
    // never invalidate unrelated SwiftUI screens (InboxList, RequestScreen, AgentsList, MacsScreen).
    var macsSlice: [MacState] = []
    var inboxSlice: [InboxItem] = []
    var agentsSlice: [AgentItem] = []
    var watchesSlice: [String: WatchState] = [:]
    var marksSlice = MarkBook()
    var syncStatusSlice: SyncStatus = EngineState().syncStatus
    var listReadinessSlice: ListReadiness = EngineState().listReadiness
    var foregroundSlice = false
    var phaseSlice: ConnectionPhase = .idle
    public private(set) var pairingSlice: PairingState?
    var requestConnectionsSlice: [String: RequestConnection] = [:]
    public private(set) var history: [HistoryEntry] = []
    private var cachedAssets: [String: ViewableAsset] = [:]
    /// The titles of the sessions this phone asked a Mac about, by `LocalStore.titleTimelineKey` (docs/specs/
    /// session-title-sync.md §7.5): what the session info sheet lists and the History search looks through.
    public internal(set) var titleTimelines: [String: SessionTitleTimeline] = [:]
    /// Requests that ended while open, by inbox item id.
    public private(set) var finished: [String: FinishedRequest] = [:]
    /// Bumps for foreground alerts that play a haptic. Quiet unread glows do not count.
    public internal(set) var arrivalTick = 0
    /// Bumps when the Inbox sidebar should be revealed to show incoming requests while idle on Inbox.
    public private(set) var inboxSidebarRevealTick = 0
    /// Every live arrival owns an independent animation, including simultaneous arrivals.
    public private(set) var requestArrivals: [RequestArrival] = []
    /// Bumps when the Mac accepted a submission of ours (the UI plays a haptic).
    public internal(set) var sentTick = 0
    /// Set while the page of a request we just sent shows its receipt.
    public private(set) var receipt: SentReceipt?
    /// Set for a moment over the request the app moved on to.
    public private(set) var sentNote: SentNote?
    public private(set) var started = false
    /// Whether the engine has published a state yet: before that, `state` is the empty placeholder.
    public private(set) var hasState = false

    public var tab: AppTab = .inbox {
        didSet {
            if oldValue != tab { Diagnostics.note("nav", "tab \(oldValue.rawValue) → \(tab.rawValue)") }
            // The countdown is for a reader who is on the page: elsewhere it would move them on from nowhere.
            if tab != .inbox {
                stopEndedCountdown()
                pendingInboxSidebarReveal = false
                pendingOpenTopRequest = false
            }
        }
    }
    public var filter: InboxFilter = .all
    public internal(set) var noteVisit: NoteVisit?
    var pageSubmission: PageSubmission?
    public var notePageBusy: Bool { pageSubmission != nil }

    /// Ids (`macId/requestId`) of the requests pushed on the inbox stack. A request that leaves the
    /// stack is closed: its draft is saved, or dropped when the request is over.
    public var inboxPath: [String] = [] {
        didSet {
            if oldValue != inboxPath { Diagnostics.note("nav", "inbox stack \(oldValue.count) → \(inboxPath.count)") }
            if !inboxPath.isEmpty {
                pendingInboxSidebarReveal = false
                pendingOpenTopRequest = false
            }
            if oldValue.last != inboxPath.last { requestNavigationEpoch &+= 1 }
            // Another page, or none: the countdown was for the page that left.
            if (endedCountdown?.id ?? pendingEndedCountdownId) != inboxPath.last { stopEndedCountdown() }
            for id in Set(oldValue).subtracting(inboxPath) { closed(id: id) }
            if let open = inboxPath.last {
                if requestNavigation == nil { beginRequestNavigation(filter: filter, current: open) }
                finishRequestArrival(id: open)
            } else {
                requestNavigation = nil
                requestReadPositions.removeAll()
                navigationSeenNoteIDs.removeAll()
            }
            syncNoteVisit()
            refreshRequestNavigation()
            if let visit = noteVisit {
                for arrival in requestArrivals where visit.members.contains(where: { $0.id == arrival.id }) {
                    finishRequestArrival(id: arrival.id)
                }
            }
        }
    }
    public private(set) var requestNavigation: RequestNavigation?
    @ObservationIgnored private var requestReadPositions: [String: RequestReadPosition] = [:]
    @ObservationIgnored private var navigationSeenNoteIDs: Set<String> = []
    @ObservationIgnored private(set) var requestNavigationEpoch: UInt64 = 0
    @ObservationIgnored var lateBatchGroups: [String: UUID] = [:]
    @ObservationIgnored var hapticFiredBatchGroups: Set<UUID> = []
    @ObservationIgnored var submissionNavigationEpochs: [String: UInt64] = [:]
    public private(set) var requestErrors: [String: String] = [:]
    /// The request whose "Remove for now" waits for the user's confirmation (docs/specs/ios-offline-remove.md). The action on
    /// the bar of the page and the menu item set it, and the page of that request shows the dialog.
    public var removalPrompt: String?
    public var banner: Banner?
    /// Ids (`macId|agentKey`) of the Agents pushed on the Agents stack. The live frames of an Agent
    /// are asked for while its page is on the stack.
    public var agentPath: [String] = [] {
        didSet {
            if oldValue != agentPath { Diagnostics.note("nav", "agents stack \(oldValue.count) → \(agentPath.count)") }
            for id in Set(agentPath).subtracting(oldValue) { setWatch(id, open: true) }
            for id in Set(oldValue).subtracting(agentPath) { setWatch(id, open: false) }
        }
    }
    public var agentFilter: AgentFilter = .all
    public var expandedAgentFolds: Set<String> = []
    /// When the Agent of an Agent page last picked up the messages sent to it (by `AgentItem.id`).
    public private(set) var consumed: [String: Date] = [:]
    /// The session whose mark and title the editor is open on (docs/specs/session-marks.md §6), or `nil`.
    public var markEditor: SessionMarkTarget?
    /// The new task form while its sheet is open.
    public var taskComposer: TaskComposer? {
        didSet { lastTaskSkillsKey = nil }
    }
    /// Deferred New Task prefill queued when an AppIntent launches cold before Macs finish syncing.
    public internal(set) var pendingNewTaskPrefill: PendingNewTaskPrefill?
    /// Deferred top-request open queued when `OpenPendingQuestionIntent(request: nil)` launches cold before initial inbox arrives.
    public internal(set) var pendingOpenTopRequest = false
    @ObservationIgnored var lastTaskSkillsKey: TaskSkillsKey?
    /// The task whose progress the sheet shows (after sending it, or when opened from the list).
    public var viewingTask: String?
    /// Jump to the next pending request after a submission, and, a few seconds after the request being read ended
    /// elsewhere, off the page that says so (`endedCountdown`).
    public var autoAdvance: Bool {
        didSet {
            defaults.set(autoAdvance, forKey: Self.autoAdvanceKey)
            if !autoAdvance { stopEndedCountdown() }
        }
    }

    /// How often the Inbox says how much data this month has used (`trafficReminder`).
    public var trafficReminderStep: TrafficReminderStep {
        didSet { defaults.set(trafficReminderStep.rawValue, forKey: Self.trafficReminderStepKey) }
    }

    /// The highest data-use reminder the reader closed, with its month. It and the lower ones stay away until the month
    /// ends; the next multiple of the step is a new reminder.
    public internal(set) var closedTrafficReminder: ClosedTrafficReminder? {
        didSet { defaults.set(closedTrafficReminder?.stored, forKey: Self.closedTrafficReminderKey) }
    }

    /// The countdown on the strip of the open page whose request ended elsewhere, while it runs (docs/specs/ios-answer-flow.md §3.8).
    public internal(set) var endedCountdown: EndedCountdown?
    /// How long that countdown is; tests shorten or stretch it.
    @ObservationIgnored public var endedCountdownLength = Duration.seconds(3)
    @ObservationIgnored var endedCountdownTask: Task<Void, Never>?
    @ObservationIgnored var pendingEndedCountdownId: String?
    /// Runs the change of page that the strip makes (its button, or its countdown running out) the way the app layer
    /// wants it drawn. Without it the change is made as it is.
    @ObservationIgnored public var animatePageMove: (@MainActor (_ change: () -> Void) -> Void)?
    /// Formats a submission error in the app’s language. Package clients can use the error’s own description.
    @ObservationIgnored public var describeError: (@MainActor (any Error) -> String)?
    /// Whether something is over the request page, or the reader is typing on it (a sheet, an alert, the keyboard).
    /// Set by the app layer, which can ask UIKit. Nothing counts down over it, and the page is not moved from under it.
    @ObservationIgnored public var pageIsCovered: (@MainActor () -> Bool)?
    /// Whether the app can show the current request page to the reader right now.
    @ObservationIgnored public var pageIsVisible: (@MainActor () -> Bool)?

    /// The Todos tab: the todos of the Macs, shown and edited from here.
    public let todos: TodosStore

    public func setTodoDetail(_ detail: TodoDetailStore, visible: Bool) {
        todos.todoDetails[ObjectIdentifier(detail)] = visible ? detail : nil
    }

    /// The developer mode: a floating button above every screen with shortcuts (quick-add of a todo).
    public let developer: DeveloperTools

    /// The developer mode's switch, for a settings toggle to bind to.
    public var developerMode: Bool {
        get { developer.enabled }
        set { developer.enabled = newValue }
    }

    @ObservationIgnored public let backend: RemoteBackend
    @ObservationIgnored public let drafts: DraftStore
    @ObservationIgnored let defaults: UserDefaults
    @ObservationIgnored private var composers: [String: AnswerComposer] = [:]
    @ObservationIgnored private var confirmComposers: [String: ConfirmComposer] = [:]
    /// The picker the open visit's one project Add editor writes through, and the card that owns it (that card can have left
    /// the page already). Tracked, because the page places the editor by it.
    private var projectPicker: (visit: String, owner: String, picker: RequestTodoPicker)?
    /// The todos a request can be answered with, by inbox item id (memory only; what is picked is the draft's). They are also
    /// what the request page completes, deletes and adds todos through.
    @ObservationIgnored private var todoPickers: [String: RequestTodoPicker] = [:]
    @ObservationIgnored private var tasks: [Task<Void, Never>] = []
    @ObservationIgnored private var lastHistoryRevision = -1
    @ObservationIgnored private var lastDiagnosticCounts = ""
    /// Every request seen in the inbox, kept while its page may still be open: when the request ends
    /// the page keeps showing it (with a notice) instead of going blank.
    @ObservationIgnored private var retained: [String: (item: InboxItem, at: Date)] = [:]
    /// What the notification that opened a page said, by inbox item id (set before the page is pushed).
    @ObservationIgnored var hints: [String: NotificationHint] = [:]
    @ObservationIgnored private var bannerTask: Task<Void, Never>?
    @ObservationIgnored private var advanceTask: Task<Void, Never>?
    @ObservationIgnored private var noteTask: Task<Void, Never>?
    @ObservationIgnored public var advanceTiming = AdvanceTiming.standard
    /// How long the notes over the list of a request page's todos stay ("Completed … · Undo", a refused write); tests
    /// stretch it to have time to look.
    @ObservationIgnored public var todoNoteHold = Duration.seconds(4)
    /// Arrivals whose request is not in the published state yet (events and states travel apart).
    @ObservationIgnored private var pendingArrivals: [String: RequestArrival] = [:]
    @ObservationIgnored private var presentedArrivalIds: [String: Date] = [:]
    /// Presentation follows the scene, independently of the backend's buffered foreground snapshots.
    @ObservationIgnored private var arrivalPresentationBegan: ContinuousClock.Instant? = .now
    /// Set when the inbox goes 0 → >0 while inactive or backgrounded so the sidebar reveals on return.
    @ObservationIgnored private var pendingInboxSidebarReveal = false
    /// Item IDs that already triggered a reveal, preventing duplicate ticks when state and event arrive separately.
    @ObservationIgnored private var revealedInboxIds: Set<String> = []
    /// Every Agent seen on the Agents tab, kept while its page may still be open.
    @ObservationIgnored var retainedAgents: [String: (item: AgentItem, at: Date)] = [:]
    @ObservationIgnored var interjectComposers: [String: InterjectComposer] = [:]

    private static let autoAdvanceKey = "ah.autoAdvance"
    private static let trafficReminderStepKey = "ah.trafficReminderStep"
    private static let closedTrafficReminderKey = "ah.closedTrafficReminder"

    public init(backend: RemoteBackend, drafts: DraftStore, defaults: UserDefaults = .standard) {
        self.backend = backend
        self.drafts = drafts
        self.defaults = defaults
        todos = TodosStore(backend: backend, defaults: defaults)
        developer = DeveloperTools(backend: backend, defaults: defaults)
        autoAdvance = defaults.object(forKey: Self.autoAdvanceKey) as? Bool ?? true
        trafficReminderStep = (defaults.object(forKey: Self.trafficReminderStepKey) as? Int)
            .flatMap(TrafficReminderStep.init(rawValue:)) ?? .standard
        closedTrafficReminder = defaults.string(forKey: Self.closedTrafficReminderKey).flatMap(ClosedTrafficReminder.init(stored:))
    }

    // MARK: lifecycle

    public func start() async {
        guard !started else { return }
        started = true
        // Subscribe before starting so that the first state is not missed.
        let states = backend.states
        let events = backend.events
        tasks.append(Task { [weak self] in
            for await next in states { await self?.apply(next) }
        })
        tasks.append(Task { [weak self] in
            for await event in events { await self?.handle(event) }
        })
        await backend.start()
    }

    public func setForeground(_ foreground: Bool) async {
        if !foreground { pageSubmission?.paused = true }
        Diagnostics.note("store", foreground ? "foreground" : "background")
        if foreground {
            if arrivalPresentationBegan == nil { arrivalPresentationBegan = .now }
            flushPendingInboxSidebarRevealIfReady()
        } else {
            arrivalPresentationBegan = nil
            clearRequestArrivals()
            for (id, composer) in composers where finished[id] == nil { composer.flush() }
            let drafts = self.drafts
            // Run engine departure immediately in parallel with disk flush so a quick foreground
            // return can never be overtaken by a delayed `backend.setForeground(false)` call.
            async let engineLeave: Void = backend.setForeground(false)
            async let diskFlush: Void = Task.detached(priority: .utility) { drafts.flushDrafts() }.value
            _ = await (engineLeave, diskFlush)
            return
        }
        await backend.setForeground(foreground)
    }

    public func setInactive() async {
        Diagnostics.note("store", "inactive")
        arrivalPresentationBegan = nil
        clearRequestArrivals()
        await backend.setInactive()
    }

    /// Pull to refresh. The spinner stays up while the lists catch up, and for a moment at least:
    /// it would vanish before it was seen otherwise, as if the pull had been ignored.
    public func refresh() async {
        let began = Date()
        await backend.refresh()
        while !Task.isCancelled {
            let elapsed = Date().timeIntervalSince(began)
            if elapsed >= 8 || (elapsed >= 0.6 && syncStatus != .updating) { break }
            try? await Task.sleep(for: .milliseconds(100))
        }
    }

    /// A line for the diagnostics when what the lists hold changes in number (not on every state: those come all the time).
    /// The Macs by the link they have and the Agents by their state are part of it: a list that is shorter than the
    /// Mac's is told from one that is out of date by which Macs were there and what the Agents were doing.
    private func noteDiagnostics(of next: EngineState) {
        let counts = "connection \(Self.diagnosticName(of: next.phase)), macs \(next.macs.count)\(Self.diagnosticLinks(of: next.macs)), inbox \(next.inbox.count), agents \(next.agents.count)\(Self.diagnosticStates(of: next.agents)), foreground \(next.foreground)"
        guard counts != lastDiagnosticCounts else { return }
        lastDiagnosticCounts = counts
        Diagnostics.note("state", counts)
    }

    /// The Macs by link, as ` (online direct ×2, offline ×1)`; empty when there are none.
    static func diagnosticLinks(of macs: [MacState]) -> String {
        let links = Dictionary(grouping: macs) { mac in
            if mac.isDirectMode { return "\(mac.link == .macOffline ? "offline" : String(describing: mac.link)) direct-mode" }
            return mac.link == .online ? (mac.directConnected ? "online direct" : "online broker") : String(describing: mac.link)
        }.map { "\($0.key) ×\($0.value.count)" }.sorted().joined(separator: ", ")
        return links.isEmpty ? "" : " (\(links))"
    }

    /// The Agents by state, as ` (working 2, waiting 0, idle 4, ended 9)`: counts only, no session or project is named.
    static func diagnosticStates(of agents: [AgentItem]) -> String {
        let counts = Dictionary(grouping: agents, by: \.view.state).mapValues(\.count)
        let states = ["working", "waiting", "idle", "ended"].map { "\($0) \(counts[$0] ?? 0)" }.joined(separator: ", ")
        return " (\(states))"
    }

    /// The phase without its payload (a host name, a reason): the diagnostics say states, not where the traffic goes.
    static func diagnosticName(of phase: ConnectionPhase) -> String {
        switch phase {
        case .idle: "idle"
        case .connecting: "connecting"
        case .connected: "connected"
        case .backoff: "backoff"
        case .refused: "refused"
        }
    }

    /// What the report says about the app's own state: names of states and counts, nothing that was written by a person.
    public func diagnosticSummary() -> String {
        var lines = [
            "tab \(tab.rawValue); inbox stack \(inboxPath.count), agents stack \(agentPath.count)",
            "connection \(Self.diagnosticName(of: state.phase)); sync \(syncStatus); lists \(listReadiness); foreground \(state.foreground)",
            "macs \(state.macs.count)\(Self.diagnosticLinks(of: state.macs)); inbox \(state.inbox.count) (unread \(unreadCount), without full request \(state.inbox.filter { $0.view == nil }.count)); agents \(state.agents.count)\(Self.diagnosticStates(of: state.agents)); history \(history.count)",
            "ended while open \(finished.count) (countdown \(endedCountdown != nil)); arrivals showing \(requestArrivals.count); banner \(banner != nil); receipt \(receipt != nil)",
            "new task sheet \(taskComposer != nil); task progress sheet \(viewingTask != nil)",
            "auto-advance \(autoAdvance); developer mode \(developer.enabled)",
        ]
        if !finished.isEmpty {
            let outcomes = finished.values.map { $0.outcome.rawValue }.sorted().joined(separator: ", ")
            lines.append("ended requests: \(outcomes)")
        }
        return lines.joined(separator: "\n")
    }

    private func apply(_ next: EngineState) async {
        let hadState = hasState
        let previousInboxCount = state.inbox.count
        noteDiagnostics(of: next)
        state = next
        if macsSlice != next.macs { macsSlice = next.macs }
        if inboxSlice != next.inbox { inboxSlice = next.inbox }
        if agentsSlice != next.agents { agentsSlice = next.agents }
        if watchesSlice != next.watches { watchesSlice = next.watches }
        if marksSlice != next.marks { marksSlice = next.marks }
        let nextSync = next.syncStatus
        if syncStatusSlice != nextSync { syncStatusSlice = nextSync }
        let nextReadiness = next.listReadiness
        if listReadinessSlice != nextReadiness { listReadinessSlice = nextReadiness }
        if foregroundSlice != next.foreground { foregroundSlice = next.foreground }
        if phaseSlice != next.phase { phaseSlice = next.phase }
        if pairingSlice != next.pairing { pairingSlice = next.pairing }
        let nextConnections = Dictionary(uniqueKeysWithValues: next.macs.map { ($0.id, next.requestConnection(macId: $0.id)) })
        if requestConnectionsSlice != nextConnections { requestConnectionsSlice = nextConnections }
        hasState = true
        let wasIdleOnInbox = isIdleOnInbox
        if !next.foreground { pageSubmission?.paused = true }
        // The ended strip or receipt belongs to the completed visit. A later note opens a fresh page.
        let previousSlot = noteVisit.map { readingSlot(of: $0.id) }
        if var visit = noteVisit, finished[visit.id] == nil {
            let projection = projectRequestPages(next.inbox, openVisit: visit) { _ in false }
            let writer = projectPicker.flatMap { $0.visit == visit.id ? $0 : nil }
            let editing = writer.flatMap { $0.picker.addFocused ? $0.owner : nil }
            visit.reconcile(projection: projection, editing: editing ?? visit.focusedReplyID) { composers[$0]?.hasActiveNoteReply == true }
            noteVisit = visit
            if let writer, !visit.admittedIDs.contains(writer.owner) {
                // This writer has a live card on the sibling page. Its draft stays with that card.
                leaveProjectPicker(for: visit.id)
            }
        }
        syncNoteVisit()
        if let operation = pageSubmission, operation.receivedOnly {
            // A swipe can be in flight in the list, with no open visit. Remember the split even
            // if its first acknowledgement removes the prefix before the next step runs.
            let rows = projectRequestPages(next.inbox, openVisit: noteVisit) { _ in false }.rowByMemberID
            if operation.batch.noteIDs.contains(where: { rows[$0]?.question != nil }) { operation.paused = true }
        }
        refreshRequestNavigation(appendArrivals: true)
        if let previousSlot, let visit = noteVisit {
            let currentSlot = readingSlot(of: visit.id)
            if previousSlot != currentSlot, let position = requestReadPositions.removeValue(forKey: previousSlot) {
                requestReadPositions[currentSlot] = position
            }
        }
        if let operation = pageSubmission {
            // Unpairing deletes the outbox and its timer, so these members can no longer get an ack.
            for waiter in operation.waiters.values where !next.macs.contains(where: { $0.id == waiter.item.macId }) {
                waiter.resolve(.blocked(.stopped(id: waiter.item.id, reason: BackendError.unknownMac.localizedDescription)))
            }
        }
        // The dialog says the Mac is offline: it goes with that (the Mac came back, or the request ended).
        if let id = removalPrompt {
            let target = noteVisit(for: id)?.anchor ?? item(id: id)
            if target.map(canRemoveForNow) != true { removalPrompt = nil }
        }
        todos.update(macs: next.macs, foreground: next.foreground)
        todos.update(agents: next.agents)
        developer.update(macs: next.macs)
        let visibleList = projectPicker.flatMap { noteVisit(for: $0.visit)?.newest?.id }
        for (id, picker) in todoPickers {
            picker.update(mac: next.macs.first { $0.id == picker.macId }, showsList: id == visibleList)
        }
        let now = Date()
        presentedArrivalIds = presentedArrivalIds.filter { now.timeIntervalSince($0.value) < 600 }
        let liveArrivalIds = Set(next.inbox.map(\.id))
        requestArrivals.removeAll { !liveArrivalIds.contains($0.id) || coversArrival($0.id) }
        for item in next.inbox { retained[item.id] = (item, now) }
        if !lateBatchGroups.isEmpty {
            for item in next.inbox {
                guard let subId = item.state.submissionId, lateBatchGroups[subId] == nil,
                      let colon = subId.firstIndex(of: ":"),
                      let group = lateBatchGroups[String(subId[..<colon])]
                else { continue }
                lateBatchGroups[subId] = group
            }
            pruneLateBatchGroups()
        }
        // A request taken off the lists is not one that just ended: its page has nothing to keep showing.
        for id in next.removedForNowIds where !inboxPath.contains(id) { retained[id] = nil }
        for (key, entry) in retained where now.timeIntervalSince(entry.at) > 600 && !inboxPath.contains(key) {
            retained[key] = nil
        }
        if next.historyRevision != lastHistoryRevision {
            let targetRevision = next.historyRevision
            lastHistoryRevision = targetRevision
            let backend = backend
            // Load history asynchronously so cold push launch never blocks EngineState application
            // waiting on PhoneEngine to read/decode up to 500 entries from history.json.
            Task { [weak self] in
                let loaded = await backend.history()
                let timelines = await backend.titleTimelines()
                guard let self, self.lastHistoryRevision == targetRevision else { return }
                self.history = loaded
                self.titleTimelines = timelines.mapValues(SessionTitleTimeline.init)
            }
        }
        // Drop composers of requests that left the inbox and are not open any more. One that was only taken off the
        // lists "for now" has not left: its form stays, and with it its draft.
        let live = Set(next.inbox.map(\.id)).union(next.removedForNowIds)
        var openForms = Set(inboxPath)
        if let visit = noteVisit {
            openForms.formUnion(visit.members.map(\.id))
            openForms.insert(visit.lastReadable.id)
        }
        for key in composers.keys where !live.contains(key) {
            if openForms.contains(key) {
                composers[key]?.retire()
            } else {
                composers[key]?.discard()
                composers[key] = nil
            }
        }
        for key in confirmComposers.keys where !live.contains(key) && !inboxPath.contains(key) {
            confirmComposers[key] = nil
        }
        for key in todoPickers.keys where !live.contains(key) && !inboxPath.contains(key) && key != projectPicker?.owner {
            todoPickers[key] = nil
        }
        taskOptionsArrived()
        consumePendingNewTaskPrefillIfReady()
        consumePendingOpenTopRequestIfReady()
        for item in next.agents { retainedAgents[item.id] = (item, now) }
        for (key, entry) in retainedAgents where now.timeIntervalSince(entry.at) > 600 && !agentPath.contains(key) {
            retainedAgents[key] = nil
        }
        for key in interjectComposers.keys where retainedAgents[key] == nil && !agentPath.contains(key) {
            interjectComposers[key] = nil
        }
        if next.inbox.isEmpty {
            pendingInboxSidebarReveal = false
            revealedInboxIds.removeAll()
        } else {
            revealedInboxIds.formIntersection(liveArrivalIds)
        }
        let revealedByArrival = presentArrivals()
        if hadState, previousInboxCount == 0, !next.inbox.isEmpty, !revealedByArrival, liveArrivalIds.isDisjoint(with: revealedInboxIds) {
            if wasIdleOnInbox && isIdleOnInbox {
                if isActiveForeground {
                    revealedInboxIds.formUnion(liveArrivalIds)
                    inboxSidebarRevealTick += 1
                } else {
                    pendingInboxSidebarReveal = true
                }
            }
        }
        flushPendingInboxSidebarRevealIfReady()
        await reconcilePageWaiter()
    }

    private var isIdleOnInbox: Bool {
        tab == .inbox && inboxPath.isEmpty && hasPairedMacs
    }

    private var isActiveForeground: Bool {
        arrivalPresentationBegan != nil && state.foreground
    }

    private func flushPendingInboxSidebarRevealIfReady() {
        guard pendingInboxSidebarReveal else { return }
        guard isIdleOnInbox, !state.inbox.isEmpty else {
            pendingInboxSidebarReveal = false
            return
        }
        guard isActiveForeground else { return }
        pendingInboxSidebarReveal = false
        revealedInboxIds.formUnion(state.inbox.map(\.id))
        inboxSidebarRevealTick += 1
    }

    private func coversArrival(_ id: String) -> Bool {
        (inboxPath.last == id || tab == .inbox) && showsRequest(id)
    }

    /// States and events can arrive in either order; release every ready event exactly once.
    @discardableResult
    private func presentArrivals() -> Bool {
        guard arrivalPresentationBegan != nil else { return false }
        var shouldRevealSidebar = false
        var presentedIds: [String] = []
        for arrival in pendingArrivals.values.sorted(by: { $0.receivedAt < $1.receivedAt }) {
            let key = arrival.id
            guard state.inbox.contains(where: { $0.id == key }) else { continue }
            pendingArrivals[key] = nil
            guard !coversArrival(key), presentedArrivalIds[key] == nil else { continue }
            presentedArrivalIds[key] = arrival.receivedAt
            requestArrivals.append(arrival)
            if arrival.glowOnly { continue }
            arrivalTick += 1
            presentedIds.append(key)
            if !revealedInboxIds.contains(key) {
                shouldRevealSidebar = true
            }
        }
        if shouldRevealSidebar, isIdleOnInbox, isActiveForeground {
            revealedInboxIds.formUnion(presentedIds)
            pendingInboxSidebarReveal = false
            inboxSidebarRevealTick += 1
            return true
        }
        return false
    }

    public func finishRequestArrival(id: String) {
        requestArrivals.removeAll { $0.id == id }
        pendingArrivals[id] = nil
    }

    private func clearRequestArrivals() {
        requestArrivals.removeAll()
        pendingArrivals.removeAll()
    }

    private func handle(_ event: EngineEvent) async {
        switch event {
        case .requestArrived(let macId, let requestId, let glowOnly, let observedAt):
            let key = CachedRequest.key(macId, requestId)
            guard let began = arrivalPresentationBegan, observedAt >= began, !coversArrival(key),
                  presentedArrivalIds[key] == nil, pendingArrivals[key] == nil else { return }
            pendingArrivals[key] = RequestArrival(macId: macId, requestId: requestId, glowOnly: glowOnly)
            presentArrivals()
        case .requestsFinished(let events):
            handleFinishedEvents(events)
        case .requestFinished(let macId, let requestId, let outcome, let by, let receivedOnly):
            handleFinishedEvents([.init(macId: macId, requestId: requestId, outcome: outcome, by: by, receivedOnly: receivedOnly)])
        case .submissionFailed:
            // A timeout event names the request. Its snapshot identifies the envelope the page is waiting for.
            break
        case .macUnpaired(let macId, let macName):
            pendingArrivals = pendingArrivals.filter { $0.value.macId != macId }
            requestArrivals.removeAll { $0.macId == macId }
            show(Banner(kind: .warning, title: macName))
        case .pairingFinished:
            break
        case .followEvent(let macId, let event):
            presentFollowEvent(macId: macId, event: event)
        case .followRefused:
            // The app does not ask for follows by itself any more: nothing to tell the user.
            break
        case .interjectConsumed(let macId, let agentKey):
            consumed[AgentItem.key(macId, agentKey)] = Date()
        case .todoChanged(let macId, let rev):
            todos.changed(macId: macId, rev: rev)
        }
    }

    func pruneLateBatchGroups() {
        guard !lateBatchGroups.isEmpty || !hapticFiredBatchGroups.isEmpty else { return }
        let tracked = submissionNavigationEpochs.keys.compactMap { retained[$0]?.item.state }
        if tracked.contains(.pending) { return }
        let outstanding = Set(tracked.compactMap(\.submissionId))
        lateBatchGroups = lateBatchGroups.filter { outstanding.contains($0.key) }
        hapticFiredBatchGroups.formIntersection(lateBatchGroups.values)
    }

    private func handleFinishedEvents(_ events: [RequestFinishedEvent]) {
        typealias Settlement = (end: FinishedRequest, operation: PageSubmission?, sentHere: Bool, receivedOnly: Bool, haptic: Bool)
        var pages: [String: Settlement] = [:]
        var intermediate = false
        var claimedGroups = Set<UUID>()
        let tickBefore = sentTick

        // A conflated snapshot may already have removed every member. Route all terminal events
        // through the visit's admitted IDs before deciding which receipt belongs to the page.
        for event in events {
            let key = CachedRequest.key(event.macId, event.requestId)
            let end = FinishedRequest(outcome: event.outcome, by: event.by, at: Date())
            let accepted = event.by == nil && [.answered, .cancelled, .dismissed].contains(event.outcome)
            let operation = pageSubmission.flatMap { $0.batch.ids.contains(key) ? $0 : nil }
            if accepted { operation?.acceptedAny = true }
            operation?.finish(key, end, receivedOnly: event.receivedOnly)
            let epoch = submissionNavigationEpochs.removeValue(forKey: key)
            let prior = retained[key]?.item.state
            let group = operation == nil && accepted ? prior?.submissionId.flatMap { lateBatchGroups[$0] } : nil
            let canTick = group.map { !hapticFiredBatchGroups.contains($0) } ?? true

            var pageID = noteVisit?.id != key && inboxPath.contains(key) ? key : nil
            if var visit = noteVisit, visit.admittedIDs.contains(key) {
                if key == visit.reservedQuestionID { visit.finishedQuestion = end }
                visit.markFinished(key)
                noteVisit = visit
                pageID = finished[visit.id] == nil ? visit.id : nil
                if operation == nil, accepted, canTick {
                    intermediate = true
                    if let group { claimedGroups.insert(group) }
                }
            }
            if let pageID {
                let sentHere: Bool
                if let operation {
                    sentHere = accepted && operation.batch.visitID == pageID && epoch == requestNavigationEpoch
                } else if group != nil {
                    sentHere = epoch == requestNavigationEpoch
                } else if case .sending = prior {
                    sentHere = accepted && (epoch == nil || epoch == requestNavigationEpoch)
                } else {
                    // The state stream can skip .sending. An answer from this visit still counts,
                    // but an unnamed cancellation can also come from the agent.
                    sentHere = event.outcome == .answered && event.by == nil && epoch == requestNavigationEpoch
                }
                if pages[pageID]?.sentHere != true || (sentHere && canTick && pages[pageID]?.haptic == false) {
                    pages[pageID] = (end, operation, sentHere, event.receivedOnly, canTick)
                }
            }
            pendingArrivals[key] = nil
            finishRequestArrival(id: key)
            Diagnostics.note("store", "request finished (\(event.outcome.rawValue)), page open: \(inboxPath.contains(key)), on top: \(inboxPath.last == key)")
            if case .request(let mac, let id)? = banner?.kind, mac == event.macId, id == event.requestId {
                banner = nil
            }
        }

        if intermediate, noteVisit?.isEmpty == false { sentTick += 1 }
        for (pageID, settlement) in pages {
            if let visit = noteVisit, visit.id == pageID, !visit.isEmpty { continue }
            // A mixed page settles once its question submission has returned.
            if let batch = pageSubmission?.batch, batch.ownsSettlement && batch.visitID == pageID { continue }
            let (end, operation, sentHere, receivedOnly, haptic) = settlement
            finished[pageID] = end
            if sentHere {
                let received = end.outcome == .answered && receivedOnly && operation?.batch.questionID == nil
                    && operation?.acceptedAgentReply != true
                if advance(from: pageID, outcome: end.outcome, receivedOnly: received, haptic: haptic) {
                    operation?.didAdvance = true
                }
            } else if operation == nil || operation?.batch.epoch == requestNavigationEpoch {
                prepareEndedCountdown(for: pageID)
            }
        }
        if sentTick != tickBefore { hapticFiredBatchGroups.formUnion(claimedGroups) }
        pruneLateBatchGroups()
    }

    func settleQuestion(_ operation: PageSubmission) {
        let batch = operation.batch
        let accepted = operation.acceptedQuestion ?? batch.cancelledQuestion
        guard batch.ownsSettlement, let visit = noteVisit, visit.id == batch.visitID else { return }
        if !visit.isEmpty {
            // Question finished while unseen notes remain on this page: confirm the send
            // non-destructively while keeping the surviving unread notes open to read.
            if accepted?.outcome == .answered, batch.epoch == requestNavigationEpoch, inboxPath.last == visit.id, state.foreground {
                showSentNote(remaining: inboxRowCount, receivedOnly: false)
            }
            return
        }
        guard let end = accepted ?? operation.questionFinish ?? (batch.intent == .cancel ? visit.finishedQuestion : nil) else { return }
        finished[visit.id] = end
        guard batch.epoch == requestNavigationEpoch else { return }
        if accepted != nil {
            let receipt = SentReceipt(from: visit.id, outcome: end.outcome, summary: batch.questionSummary)
            operation.didAdvance = advance(receipt, haptic: operation.acceptedQuestion != nil || operation.acceptedAny)
        } else {
            prepareEndedCountdown(for: visit.id)
        }
    }

    // MARK: banners

    public func show(_ banner: Banner, for seconds: Double = 5) {
        self.banner = banner
        bannerTask?.cancel()
        let id = banner.id
        bannerTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(seconds))
            guard !Task.isCancelled else { return }
            if self?.banner?.id == id { self?.banner = nil }
        }
    }

    public func dismissBanner() {
        banner = nil
    }

    // MARK: inbox

    public var macs: [MacState] { macsSlice }
    public var hasPairedMacs: Bool { !macsSlice.isEmpty }
    public var syncStatus: SyncStatus { syncStatusSlice }
    /// Whether an empty inbox or Agents list can be trusted (see `ListReadiness`).
    public var listReadiness: ListReadiness { listReadinessSlice }

    /// Fine-grained connection state for one Mac that changes only on reachability/phase/updating
    /// transitions (ignoring per-packet `lastSeenAt` and traffic updates).
    public func requestConnection(macId: String) -> RequestConnection {
        requestConnectionsSlice[macId] ?? .unavailable
    }

    /// Pending requests that satisfy the filter, newest first.
    public func inboxItems(filter: InboxFilter? = nil) -> [InboxItem] {
        let active = filter ?? self.filter
        return inboxSlice.filter { item in
            switch active {
            case .all: return true
            case .mac(let id): return item.macId == id
            case .asks: return item.summary.kind == "ask"
            case .confirms: return item.summary.kind == "confirm"
            }
        }
    }

    /// Requests grouped by project, groups and items newest first by when the Agent asked (spec §6.2).
    public func inboxSections(filter: InboxFilter? = nil) -> [InboxSection] {
        var order: [String] = []
        var groups: [String: InboxSection] = [:]
        for item in inboxItems(filter: filter) {
            let id = item.macId + "/" + item.summary.project.key
            if groups[id] == nil {
                order.append(id)
                groups[id] = InboxSection(
                    id: id, projectName: item.summary.project.name, macId: item.macId, macName: item.macName,
                    items: [], latest: item.createdAt
                )
            }
            groups[id]?.items.append(item)
            if let latest = groups[id]?.latest, item.createdAt > latest { groups[id]?.latest = item.createdAt }
        }
        return order.compactMap { groups[$0] }
            .map { section in
                var section = section
                section.items.sort { $0.createdAt > $1.createdAt }
                return section
            }
            .sorted { $0.latest > $1.latest }
    }

    public func item(id: String) -> InboxItem? {
        inboxSlice.first { $0.id == id }
    }

    /// The request for a page: the live one, or the last known version of one that just ended.
    public func displayItem(id: String) -> InboxItem? {
        item(id: id) ?? retained[id]?.item
    }

    public func noteVisit(for id: String) -> NoteVisit? {
        noteVisit?.id == id ? noteVisit : nil
    }

    public func requestPages(_ items: [InboxItem]) -> RequestPageProjection {
        projectRequestPages(items, openVisit: noteVisit, hasDraft: hasDraft(for:))
    }

    /// The whole inbox, even when the list is filtered. Session keys already include the Mac and project.
    private var inboxRows: [RequestPageRow] {
        projectRequestPages(inboxSlice, openVisit: noteVisit) { _ in false }.rows
    }

    public var inboxRowCount: Int { inboxRows.count }

    public var inboxRowCountsByMac: [String: Int] {
        inboxRows.reduce(into: [:]) { $0[$1.anchor.macId, default: 0] += 1 }
    }

    public func openNoteSlot(_ id: String) {
        noteVisit?.open(id)
        if let visit = noteVisit { recordSeenNotes(in: visit) }
    }

    public func noteReplyFocusChanged(_ id: String, focused: Bool) {
        if focused {
            noteVisit?.focusedReplyID = id
            if noteVisit?.key != nil { openNoteSlot(id) }
        } else if noteVisit?.focusedReplyID == id {
            noteVisit?.focusedReplyID = nil
        }
    }
    public func collapseNoteSlot() { noteVisit?.collapse() }
    public func clearNoteReply(_ item: InboxItem) { composer(for: item)?.clearReply() }

    /// A push may open the detail before the full request identifies its role.
    private func syncNoteVisit() {
        guard let id = inboxPath.last, let opener = displayItem(id: id), opener.view?.ask != nil else {
            noteVisit = nil
            return
        }
        if noteVisit?.id != id {
            let items = [opener] + state.inbox.filter { $0.id != id }
            let projection = projectRequestPages(items) { _ in false }
            var visit = NoteVisit(opener: opener, row: projection.rowByMemberID[id]!, epoch: requestNavigationEpoch)
            if !navigationSeenNoteIDs.isEmpty {
                visit.markNotesSeen(navigationSeenNoteIDs)
            }
            noteVisit = visit
        }
        // The sidebar reads drafts and attachment work alongside the detail, from the same live forms.
        if let visit = noteVisit, visit.isGroup {
            for card in visit.members where composers[card.id] == nil { _ = composer(for: card) }
        }
    }

    /// What a page says when its request ended while it was open. Nothing for a request we have just
    /// sent ourselves: that page shows its receipt, and the form fading out under the receipt has to
    /// keep looking as it did ("Waiting for your computer to confirm…"), not announce that the request ended.
    public func endedNotice(for id: String) -> FinishedRequest? {
        receipt?.from == id ? nil : finished[id]
    }

    /// Why a page has no request to show. "Gone" is only said once the request's Mac has answered
    /// and does not have it: a request that came by push is not on the phone until the Macs have
    /// answered, and that wait must not read as "unavailable".
    public func missingRequest(id: String) -> MissingRequest {
        guard hasState else { return .loading }
        let macId = id.split(separator: "/", maxSplits: 1).first.map(String.init)
        // A Mac that is not (or no longer) paired has no requests to wait for.
        guard let mac = state.macs.first(where: { $0.id == macId }) else { return .gone }
        switch mac.link {
        case .connecting: return .loading
        case .online: return .gone
        case .macOffline, .brokerDown: return .unreachable
        }
    }

    /// What the notification that opened this page said, for the time the request is not here yet.
    public func hint(for id: String) -> NotificationHint? {
        hints[id]
    }

    public func isOnline(macId: String) -> Bool {
        state.macs.first { $0.id == macId }?.link == .online
    }

    /// After a submission went through: the page shows its receipt for a moment, then the app moves on
    /// to the next pending request or back to the list.
    ///
    /// The next request takes the sent one's place on the stack (the path goes from `[sent]` to `[next]`
    /// in one step) and the page slides it in, which keeps the stack to one page for as long as the
    /// requests last: the system's own push would need the sent page kept underneath and dropped later,
    /// and dropping a page from under the visible one makes SwiftUI show the dropped page's last frame
    /// again and carries its scroll position over to the next request.
    @discardableResult
    public func advance(from id: String, outcome: HistoryOutcome = .answered, receivedOnly: Bool = false, haptic: Bool = true) -> Bool {
        advance(SentReceipt(from: id, outcome: outcome, receivedOnly: receivedOnly, summary: displayItem(id: id)?.summary), haptic: haptic)
    }

    @discardableResult
    private func advance(_ receipt: SentReceipt, haptic: Bool = true) -> Bool {
        let id = receipt.from
        guard inboxPath.last == id else { return false }
        self.receipt = receipt
        if haptic { sentTick += 1 }
        let timing = advanceTiming
        // Nobody watches while the app is in the background: skip the show.
        let watched = state.foreground
        advanceTask?.cancel()
        advanceTask = Task { [weak self] in
            if watched { try? await Task.sleep(for: timing.hold) }
            guard !Task.isCancelled, let self, self.receipt?.id == receipt.id else { return }
            await self.moveOn(from: id, receipt: receipt, watched: watched)
        }
        return true
    }

    private func moveOn(from id: String, receipt: SentReceipt, watched: Bool) async {
        let timing = advanceTiming
        // The reader left the page meanwhile (a tab switch, a banner, the back button): nothing to move.
        guard inboxPath.last == id else {
            if self.receipt?.id == receipt.id { self.receipt = nil }
            return
        }
        if autoAdvance, let next = nextPending(after: id) {
            // Said before the path changes: the next page is made with it.
            self.receipt?.next = next.id
            beginRequestNavigation(filter: .all, current: next.id)
            selectRequest(next.id)
            showSentNote(remaining: inboxRowCount, receivedOnly: receipt.receivedOnly)
        } else {
            inboxPath = []
        }
        // The receipt goes only now: until then it is what the next page slides in over (or what pops away).
        if watched { try? await Task.sleep(for: timing.settle) }
        if self.receipt?.id == receipt.id { self.receipt = nil }
    }

    private func showSentNote(remaining: Int, receivedOnly: Bool = false) {
        let note = SentNote(remaining: remaining, receivedOnly: receivedOnly)
        sentNote = note
        noteTask?.cancel()
        let duration = advanceTiming.note
        noteTask = Task { [weak self] in
            try? await Task.sleep(for: duration)
            guard !Task.isCancelled, self?.sentNote?.id == note.id else { return }
            self?.sentNote = nil
        }
    }

    public var pendingCount: Int { inboxSlice.count }
    public var unreadCount: Int { inboxSlice.filter(\.unread).count }

    public func hasDraft(for item: InboxItem) -> Bool {
        hasDraft(forItemId: item.id)
    }

    public func hasDraft(forItemId id: String) -> Bool {
        if hasTodoDraft(for: id) { return true }
        if let composer = composers[id] { return composer.hasContent || composer.directive != nil }
        return drafts.hasDraft(key: id)
    }

    /// The request shown first at the top of Inbox under the active filter, falling back to `.all`
    /// if the active filter currently has no matching items.
    public var topVisibleInboxItem: InboxItem? {
        func firstRow(for targetFilter: InboxFilter) -> InboxItem? {
            inboxSections(filter: targetFilter)
                .lazy
                .compactMap { self.requestPages($0.items).rows.first?.anchor }
                .first
        }
        return firstRow(for: filter) ?? (filter == .all ? nil : firstRow(for: .all))
    }

    /// A row can stand for several cards. The placement anchor is for navigation only.
    /// A row drop goes to the question or, on a notes page, the open reply or newest writable note.
    public func attachmentDestination(in row: RequestPageRow, from source: String?) -> InboxItem? {
        guard row.notes.isEmpty || !notePageBusy else { return nil }
        // A drag can outlive the row snapshot, including a submission on another card in the group.
        for member in row.members {
            guard member.id != source, composers[member.id]?.isSending != true else { return nil }
            if case .sending = item(id: member.id)?.state { return nil }
        }

        func writable(_ item: InboxItem) -> Bool {
            guard let live = self.item(id: item.id), let ask = live.view?.ask, !ask.questions.isEmpty else { return false }
            if ask.isNote {
                guard (live.noteReplyRejection?.mode ?? ask.noteReplyMode) != .off else { return false }
            }
            guard let composer = composer(for: live) else { return false }
            return composer.canAttachMore && !composer.attachmentPreparation(for: 0).working
        }

        if let question = row.question { return writable(question) ? question : nil }
        if let open = row.notes.first(where: { $0.id == noteVisit?.expandedID }), writable(open) { return open }
        return row.notes.last(where: writable)
    }

    /// Only live composers can have transient attachment work. A closed card can still have a saved draft.
    public func canReceiveAll(_ row: RequestPageRow) -> Bool {
        row.isGroup && row.question == nil && !notePageBusy && !row.hasDraft && !row.isSending && !row.hasFailure
            && state.requestConnection(macId: row.anchor.macId) == .ready
            && row.members.allSatisfy { item in
                guard let form = composers[item.id] else { return true }
                return !form.isSending && !form.isPreparingAttachments && form.uploadProgress == nil
            }
    }

    /// The next request to look at after `id` was dealt with: the oldest unread, else the newest.
    public func nextPending(after id: String?) -> InboxItem? {
        let finishedPage = id.flatMap { noteVisit(for: $0) }
        let candidates = state.inbox.filter { !(finishedPage?.contains($0.id) ?? ($0.id == id)) && ($0.state == .pending || $0.noteReplyRejection != nil) }
        let oldestUnread = candidates.filter(\.unread).min {
            ($0.summary.createdAt, $0.id) < ($1.summary.createdAt, $1.id)
        }
        return oldestUnread ?? candidates.first
    }

    private func beginRequestNavigation(filter: InboxFilter, current: String) {
        let sections = inboxSections(filter: filter)
        requestNavigation = RequestNavigation(filter: filter, ids: sections.flatMap { $0.items.map(\.id) }, current: current)
        requestReadPositions.removeAll()
        navigationSeenNoteIDs.removeAll()
    }

    private func refreshRequestNavigation(appendArrivals: Bool = false) {
        guard var navigation = requestNavigation else { return }
        let sections = inboxSections(filter: navigation.filter)
        if appendArrivals {
            let arrivals = sections.flatMap(\.items).sorted {
                ($0.receivedAt, $0.id) < ($1.receivedAt, $1.id)
            }
            navigation.append(arrivals.map(\.id))
        }
        registerNoteRows(in: sections, with: &navigation)
        if navigation != requestNavigation { requestNavigation = navigation }
    }

    /// Fold even pages that haven't been opened. Their position in the queue is their inbox anchor.
    private func registerNoteRows(in sections: [InboxSection], with navigation: inout RequestNavigation) {
        let projection = projectRequestPages(sections.flatMap(\.items), openVisit: noteVisit) { _ in false }
        navigation.registerRows(projection.rows, visit: noteVisit)
    }

    public func adjacentRequest(to id: String, direction: Int) -> String? {
        let rows = projectRequestPages(state.inbox, openVisit: noteVisit) { _ in false }.rowByMemberID
        guard let next = requestNavigation?.neighbor(of: navigationMember(for: id), direction: direction, live: Set(rows.keys)) else { return nil }
        return rows[next]!.id
    }

    /// Replaces the single detail page. The caller commits editing before calling this method.
    public func switchRequest(from id: String, direction: Int) {
        guard inboxPath.last == id, let next = adjacentRequest(to: id, direction: direction) else { return }
        cancelAdvance()
        selectRequest(next)
    }

    public func requestReadPosition(for id: String) -> RequestReadPosition? { requestReadPositions[readingSlot(of: id)] }

    public func saveRequestReadPosition(_ position: RequestReadPosition, for id: String) {
        guard inboxPath.last == id else { return }
        requestReadPositions[readingSlot(of: id)] = position
    }

    func recordSeenNotes(in visit: NoteVisit) {
        guard !visit.seenNoteIDs.isEmpty else { return }
        navigationSeenNoteIDs.formUnion(visit.seenNoteIDs)
    }

    /// A page is one place to read. The arrows bring it back at its queue entry, not at the member that opened it.
    private func readingSlot(of id: String) -> String {
        let member = navigationMember(for: id)
        return requestNavigation?.slot(of: member) ?? member
    }

    private func navigationMember(for id: String) -> String {
        guard let visit = noteVisit(for: id), !visit.admittedIDs.contains(id) else { return id }
        return (visit.anchor ?? visit.lastReadable).id
    }

    /// The route string can now name a live sibling. Keep its error separate from the displayed page's.
    public func requestPageErrorOwner(for id: String) -> String {
        guard let visit = noteVisit(for: id), !visit.admittedIDs.contains(id) else { return id }
        return readingSlot(of: id)
    }

    public func reportRequestError(_ error: String, for id: String) {
        requestErrors[id] = error
        if inboxPath.last.map(requestPageErrorOwner) != id {
            let source = displayItem(id: id)
            show(Banner(kind: .warning, title: source?.sessionTitle ?? source?.summary.agent.label ?? String(localized: "Could not send"), subtitle: error))
        }
    }

    public func clearRequestError(for id: String) { requestErrors[id] = nil }

    func clearSubmissionError(for id: String) {
        // A confirmed Cancel clears its visit error once. Its opener can be a later member of that same pass.
        if let batch = pageSubmission?.batch, batch.intent == .cancel, batch.visitID == id { return }
        clearRequestError(for: id)
    }

    /// A visit's fixed opener and every live card lead to the detail already on the stack.
    private func showsRequest(_ id: String) -> Bool {
        if inboxPath.last == id { return noteVisit?.admittedIDs.contains(id) != false }
        return noteVisit?.members.contains(where: { $0.id == id }) == true
    }

    // MARK: opening requests

    private func selectRequest(_ id: String) {
        // Hydration can assign the route's original request to the other row. Selecting it
        // now starts a new visit even though the route string is the same.
        if inboxPath.last == id {
            closed(id: id)
            leaveProjectPicker(for: id)
            finished[id] = nil
            noteVisit = nil
            requestNavigationEpoch &+= 1
        }
        inboxPath = [id]
    }

    /// Pushes a request on the inbox stack (from a tap, a banner or a notification).
    public func open(macId: String, requestId: String) {
        tab = .inbox
        let key = CachedRequest.key(macId, requestId)
        Task { await backend.prioritizeRequest(macId: macId, requestId: requestId) }
        guard !showsRequest(key) else { return }
        // Going elsewhere on purpose ends the show of a request just sent.
        cancelAdvance()
        beginRequestNavigation(filter: .all, current: key)
        selectRequest(key)
    }

    /// Opens a request picked in the list of a two-column layout, where the list stays on screen while
    /// a request is open. It is what the stack does when the reader goes back to the list and picks the
    /// next one: the queue the arrows walk is built again, from what the list shows now.
    public func openFromList(_ id: String) {
        if let sep = id.firstIndex(of: "/") {
            let macId = String(id[..<sep])
            let requestId = String(id[id.index(after: sep)...])
            Task { await backend.prioritizeRequest(macId: macId, requestId: requestId) }
        }
        guard !showsRequest(id) else { return }
        cancelAdvance()
        beginRequestNavigation(filter: filter, current: id)
        selectRequest(id)
    }

    func cancelAdvance() {
        advanceTask?.cancel()
        noteTask?.cancel()
        receipt = nil
        sentNote = nil
    }

    public func opened(_ item: InboxItem) async {
        if item.unread || item.view?.ask?.isNote == true {
            await backend.markSeen(macId: item.macId, requestId: item.requestId)
        }
    }

    /// A note takes annotations when its Mac takes both notes on messages and note replies. The note itself is never
    /// marked `annotatable`: a client that does not know notes would write on its fallback form and get the reply
    /// taken for an answer. A Mac that was downgraded after the note arrived no longer routes replies, so it says no.
    public func noteAllowsAnnotations(_ item: InboxItem) -> Bool {
        guard item.view?.ask?.isNote == true, let caps = macsSlice.first(where: { $0.id == item.macId })?.caps else { return false }
        return caps.notes && caps.annotations
    }

    /// Whether attachment & image annotations are supported for this request (spec `attachment-annotations` §8.1).
    /// Hidden automatically for older Macs that do not advertise `Caps.attachmentAnnotations`.
    public func allowsAttachmentAnnotations(_ item: InboxItem) -> Bool {
        guard let ask = item.view?.ask,
              let caps = macsSlice.first(where: { $0.id == item.macId })?.caps else { return false }
        guard caps.attachmentAnnotations else { return false }
        return ask.isNote ? (caps.notes && caps.annotations) : ask.annotatable
    }

    /// Whether rendered HTML attachment & inline HTML preview annotations are supported for this request
    /// (spec `html-annotations` §5.3). Hidden automatically for older Macs without `Caps.htmlAnnotations`.
    public func allowsHtmlAnnotations(macId: String, ask: AskView) -> Bool {
        guard let caps = macsSlice.first(where: { $0.id == macId })?.caps,
              caps.attachmentAnnotations && caps.htmlAnnotations else { return false }
        return ask.isNote ? (caps.notes && caps.annotations) : ask.annotatable
    }

    public func allowsHtmlAnnotations(_ item: InboxItem) -> Bool {
        guard let ask = item.view?.ask else { return false }
        return allowsHtmlAnnotations(macId: item.macId, ask: ask)
    }

    public func composer(for item: InboxItem) -> AnswerComposer? {
        guard let ask = item.view?.ask else { return nil }
        if let existing = composers[item.id] { return existing }
        let composer = AnswerComposer(key: item.id, ask: ask, drafts: drafts)
        composers[item.id] = composer
        return composer
    }

    public func confirmComposer(for item: InboxItem) -> ConfirmComposer? {
        guard let confirm = item.view?.confirm else { return nil }
        if let existing = confirmComposers[item.id] { return existing }
        let composer = ConfirmComposer(confirm: confirm)
        confirmComposers[item.id] = composer
        return composer
    }

    /// The todos of the request's project that can be picked while answering (docs/specs/special-replies.md D28), and
    /// completed, deleted and added in place (docs/specs/todo-list-actions.md): `nil` when there is nothing to list them
    /// for (no project, or a request that takes no answer form).
    public func todoPicker(for item: InboxItem) -> RequestTodoPicker? {
        guard item.hasProject, let composer = composer(for: item) else { return nil }
        if let existing = todoPickers[item.id] { return existing }
        let picker = RequestTodoPicker(
            backend: backend, composer: composer, macId: item.macId, projectKey: item.summary.project.key,
            mac: state.macs.first { $0.id == item.macId }
        )
        todoPickers[item.id] = picker
        return picker
    }

    /// The writer follows its visit even if the card that opened Add has finished.
    public func projectPicker(for visitID: String) -> RequestTodoPicker? {
        projectPicker.flatMap { $0.visit == visitID ? $0.picker : nil }
    }

    /// Draft owners in card order. A writer whose card left can still finish its project write.
    public func projectDrafts(for visit: NoteVisit) -> [(owner: String, picker: RequestTodoPicker)] {
        var owners = visit.members.map(\.id)
        if let writer = projectPicker, writer.visit == visit.id, !owners.contains(writer.owner) {
            owners.append(writer.owner)
        }
        return owners.compactMap { id in
            guard let picker = todoPickers[id], picker.hasDraft else { return nil }
            return (id, picker)
        }
    }

    public func bindProjectPicker(for visitID: String) {
        guard let visit = noteVisit(for: visitID) else { return }
        let item = visit.newest ?? visit.lastReadable
        let old = projectPicker
        let active = old.flatMap { $0.visit == visitID ? $0 : nil }
        // A move between sites never assigns text to another owner's picker.
        if active?.picker.hasDraft == true { return }
        let saved = projectDrafts(for: visit).first { $0.picker.canWrite }
        if saved == nil, active?.picker.isAdding == true { return }

        let target = saved ?? todoPicker(for: item).map { (owner: item.id, picker: $0) }
        if let active, target?.picker === active.picker { return }
        if let saved, let active {
            let focused = active.picker.addFocused
            active.picker.addFocusChanged(false)
            saved.picker.beginAdd()
            saved.picker.addFocusChanged(focused)
        }
        old?.picker.clearTransient()
        old?.picker.setOnScreen(false)
        target?.picker.setOnScreen(true)
        projectPicker = target.map { (visitID, $0.owner, $0.picker) }
    }

    /// Explicit Add or discard advances the field to the next saved draft.
    public func projectDraftDidEnd(in visitID: String) {
        guard let visit = noteVisit(for: visitID) else { return }
        if visit.notes.isEmpty, let question = visit.question, todoPicker(for: question)?.isVisible != true {
            projectPicker(for: visitID)?.addFocusChanged(false)
        }
        bindProjectPicker(for: visitID)
    }

    public func leaveProjectPicker(for visitID: String) {
        guard let picker = projectPicker(for: visitID) else { return }
        picker.clearTransient()
        picker.setOnScreen(false)
        projectPicker = nil
    }

    func hasTodoDraft(for id: String) -> Bool {
        if let visit = noteVisit, visit.members.contains(where: { $0.id == id }) { return !projectDrafts(for: visit).isEmpty }
        return todoPickers[id]?.hasDraft == true
    }

    func hasNoteComposerContent(for id: String) -> Bool {
        composers[id]?.hasContent == true || todoPickers[id]?.hasDraft == true
    }

    func discardContents(for visit: NoteVisit, includedIDs: Set<String>? = nil) -> [String: RequestCardDiscard] {
        let members = includedIDs ?? Set(visit.members.map(\.id))
        var draftOwners: [String: [String]] = [:]
        for draft in projectDrafts(for: visit) {
            if let card = members.contains(draft.owner) ? draft.owner : visit.newest?.id, members.contains(card) {
                draftOwners[card, default: []].append(draft.owner)
            }
        }
        return composers.filter { members.contains($0.key) }.mapValues { form in
            let owners = draftOwners[form.key, default: []]
            return RequestCardDiscard(counts: form.discardCounts(todoDrafts: owners.count),
                                      departedWriter: owners.first { $0 != form.key })
        }
    }

    public func discardProjectDraft(_ picker: RequestTodoPicker) {
        picker.discardDraft()
        if let writer = projectPicker, writer.picker === picker { projectDraftDidEnd(in: writer.visit) }
    }

    func discardCancelledDraft(for id: String, departedWriter: String?) {
        composers.removeValue(forKey: id)?.discard()
        if let picker = todoPickers.removeValue(forKey: id) { discardProjectDraft(picker) }
        if let departedWriter, let picker = todoPickers[departedWriter] { discardProjectDraft(picker) }
    }

    /// The form left the screen: save, and forget the in-memory state of finished requests.
    public func closed(id: String) {
        if removalPrompt == id { removalPrompt = nil }
        guard let visit = noteVisit(for: id) else { return closeForm(id: id) }
        var cards = Set(visit.members.map(\.id)).union([visit.lastReadable.id])
        if visit.admittedIDs.contains(id) { cards.insert(id) }
        for card in cards { closeForm(id: card) }
        finished[id] = nil
    }

    private func closeForm(id: String) {
        hints[id] = nil
        composers[id]?.flush()
        if item(id: id) == nil {
            if state.removedForNowIds.contains(id) {
                // Taken off the lists for now, not over: the draft stays (the form with it), and the page has nothing
                // to keep showing.
                retained[id] = nil
            } else {
                composers[id]?.discard()
                composers[id] = nil
                confirmComposers[id] = nil
                todoPickers[id] = nil
                finished[id] = nil
                retained[id] = nil
            }
        }
    }

    public func attachmentLink(macId: String, assetId: String, refKey: String, image: Bool = false) async throws -> AssetRef {
        try await backend.attachmentLink(macId: macId, assetId: assetId, refKey: refKey, image: image)
    }

    private func assetCacheKeys(for asset: AssetRef) -> [String] {
        guard let hash = PhoneEngine.contentHash(of: asset) else { return [asset.assetId] }
        return [asset.assetId, hash]
    }

    private func recordCachedAsset(_ asset: AssetRef, url: URL, isPreview: Bool) {
        let entry = ViewableAsset(url: url, isPreview: isPreview)
        for key in assetCacheKeys(for: asset) {
            if isPreview, cachedAssets[key]?.isPreview == false { continue }
            cachedAssets[key] = entry
        }
    }

    /// A different request may have downloaded the original while this one still has its preview.
    public func cachedAssetURL(for asset: AssetRef) -> URL? {
        let matches = assetCacheKeys(for: asset).compactMap { cachedAssets[$0] }
        if let original = matches.first(where: { !$0.isPreview }) { return original.url }
        return asset.preview ? matches.first?.url : nil
    }

    public func cachedAssetFile(for asset: AssetRef) async -> URL? {
        for key in assetCacheKeys(for: asset) {
            guard let entry = cachedAssets[key] else { continue }
            if !FileManager.default.fileExists(atPath: entry.url.path) {
                cachedAssets[key] = nil
            } else if !entry.isPreview {
                return entry.url
            }
        }
        if let url = await backend.cachedAssetFile(for: asset) {
            recordCachedAsset(asset, url: url, isPreview: url.lastPathComponent.hasSuffix(".preview"))
        }
        return cachedAssetURL(for: asset)
    }

    /// Downloads an attachment of a request. Always the file itself.
    public func download(macId: String, asset: AssetRef, progress: @escaping @Sendable (Double) -> Void) async throws -> URL {
        let url = try await backend.download(macId: macId, asset: asset, progress: progress)
        recordCachedAsset(asset, url: url, isPreview: false)
        return url
    }

    /// What an image viewer shows: the preview of a picture when the Mac offers one, the file otherwise.
    public func downloadForViewing(
        macId: String, asset: AssetRef, progress: @escaping @Sendable (Double) -> Void
    ) async throws -> ViewableAsset {
        let viewable = try await backend.downloadForViewing(macId: macId, asset: asset, progress: progress)
        recordCachedAsset(asset, url: viewable.url, isPreview: viewable.isPreview)
        return viewable
    }

    public func downloadForExport(macId: String, asset: AssetRef, progress: @escaping @Sendable (Double) -> Void) async throws -> URL {
        let url = try await backend.downloadForExport(macId: macId, asset: asset, progress: progress)
        recordCachedAsset(asset, url: url, isPreview: false)
        return url
    }

    // MARK: actions

    /// Uploads the attachments and sends the answers. `quickReply` is one of the replies of the bar menu: it becomes
    /// the answer of every question that has none yet, and what was answered stays (docs/specs/special-replies.md D18).
    public func send(
        _ composer: AnswerComposer, item: InboxItem, quickReply: String? = nil, noteAction: AnswerComposer.NoteAction? = nil
    ) async throws {
        _ = try await captureSend(composer, item: item, quickReply: quickReply, noteAction: noteAction)()
    }

    /// Freeze what the control authorizes before its Task starts. A singleton tap can precede a note arrival.
    public func captureSend(
        _ composer: AnswerComposer, item: InboxItem, quickReply: String? = nil, noteAction: AnswerComposer.NoteAction? = nil
    ) -> @MainActor () async throws -> NotePageSendResult? {
        if let visit = mixedVisit(forQuestion: item.id) {
            let batch = captureRequestPage(visit, intent: quickReply.map(RequestPageIntent.preset) ?? .answer)
            return { await self.sendPage(batch) }
        }
        let epoch = requestNavigationEpoch
        return {
            guard !self.isReservedForPage(item), noteAction == nil || !composer.isSending else { return .paused }
            _ = try await self.send(composer, item: item, quickReply: quickReply, noteAction: noteAction, epoch: epoch, operation: nil)
            return nil
        }
    }

    func send(
        _ composer: AnswerComposer, item: InboxItem, quickReply: String?, noteAction: AnswerComposer.NoteAction?,
        epoch: UInt64, operation: PageSubmission?
    ) async throws -> String? {
        clearSubmissionError(for: item.id)
        composer.isSending = true
        composer.uploadProgress = nil
        defer {
            composer.isSending = false
            composer.uploadProgress = nil
        }
        var uploads: [String: String] = [:]
        let attachments = noteAction == .received ? [] : composer.answers.flatMap(\.attachments)
        for (index, attachment) in attachments.enumerated() {
            let data = try Data(contentsOf: composer.url(of: attachment))
            let source = UploadSource(
                name: attachment.name, mime: attachment.mime, data: data, isImage: attachment.isImage,
                draftAttachmentId: noteAction == nil ? nil : attachment.id
            )
            let total = Double(attachments.count)
            let base = Double(index)
            uploads[attachment.id] = try await backend.upload(
                macId: item.macId, requestId: item.requestId, source: source,
                progress: { fraction in
                    Task { @MainActor in composer.uploadProgress = (base + fraction) / total }
                }
            )
            if let operation, !canSubmitAfterUpload(operation, item: item, form: composer, action: noteAction) {
                operation.waiters[item.id]?.resolve(.blocked(.paused))
                return nil
            }
        }
        submissionNavigationEpochs[item.id] = epoch
        if let noteAction {
            let submission = composer.noteSubmission(action: noteAction, uploads: uploads, allowsAnnotations: noteAllowsAnnotations(item))
            let id = try await backend.submitAnswer(
                macId: item.macId, requestId: item.requestId, action: "send", answers: submission.answers,
                todoIds: [], directive: nil, annotations: submission.annotations, wake: submission.wake
            )
            if operation == nil {
                if let old = item.state.submissionId { lateBatchGroups[old] = nil }
                if let live = self.item(id: item.id)?.state.submissionId { lateBatchGroups[live] = nil }
                lateBatchGroups[id] = nil
                pruneLateBatchGroups()
            }
            return id
        }
        return try await backend.submitAnswer(
            macId: item.macId, requestId: item.requestId, action: "send",
            answers: composer.items(uploads: uploads, fillingWith: quickReply),
            todoIds: macTakesPickedTodos(item.macId) ? composer.todoIds : [],
            directive: offersDirectives(for: item) ? composer.directive?.wire : nil,
            // Notes are written only where the Mac offered them (`AskView.annotatable`), so they go as they are.
            annotations: composer.annotationItems,
            attachmentAnnotations: allowsAttachmentAnnotations(item)
                ? composer.wireAttachmentAnnotations(uploads: uploads)
                : [],
            wake: false
        )
    }

    /// A Mac from before the todo picker would drop the ids, and the answer would go without them silently:
    /// the picker is not shown for it, and nothing picked earlier is sent to it.
    func macTakesPickedTodos(_ macId: String) -> Bool {
        state.macs.first { $0.id == macId }?.caps.answerTodos == true
    }

    public func cancel(_ item: InboxItem) async throws {
        if let visit = mixedVisit(forQuestion: item.id) {
            _ = await cancelPage(captureRequestPage(visit, intent: .cancel))
        } else {
            try await captureSingleCancel(item)()
        }
    }

    /// Opening the singleton dialog authorizes this envelope even if notes join before confirmation.
    public func captureSingleCancel(_ item: InboxItem) -> @MainActor () async throws -> Void {
        let epoch = requestNavigationEpoch
        return {
            guard !self.isReservedForPage(item) else { return }
            _ = try await self.cancel(item, epoch: epoch)
        }
    }

    func cancel(_ item: InboxItem, epoch: UInt64) async throws -> String {
        submissionNavigationEpochs[item.id] = epoch
        clearSubmissionError(for: item.id)
        return try await backend.submitAnswer(macId: item.macId, requestId: item.requestId, action: "cancel", answers: [])
    }

    /// Whether "Remove for now" is on offer for the request (docs/specs/ios-offline-remove.md): its Mac is offline, so
    /// nothing can be sent to it, and the request has not ended meanwhile. The other states of the connection mend
    /// themselves or need the settings of the Mac, and a Mac that can be reached cancels the request properly.
    public func canRemoveForNow(_ item: InboxItem) -> Bool {
        let endedHere = finished[item.id] != nil && noteVisit(for: item.id)?.admittedIDs.contains(item.id) != false
        return !endedHere && self.item(id: item.id) != nil && requestConnection(macId: item.macId) == .macOffline
    }

    func liveRow(matching row: RequestPageRow) -> RequestPageRow? {
        let current = requestPages(state.inbox).rowByMemberID[row.id]
        return current?.members.map(\.id) == row.members.map(\.id) ? current : nil
    }

    /// A list gesture authorizes exactly the row it began on.
    public func removeForNow(_ row: RequestPageRow) async {
        guard let current = liveRow(matching: row), canRemoveForNow(current.anchor) else { return }
        let live = current.members
        removalPrompt = nil
        let ids = Set(live.map(\.id))
        let showingRemoved = noteVisit.map { visit in visit.members.contains { ids.contains($0.id) } }
            ?? inboxPath.contains(where: ids.contains)
        if showingRemoved {
            cancelAdvance()
            inboxPath = []
        }
        for member in live {
            await backend.removeRequestForNow(macId: member.macId, requestId: member.requestId)
        }
    }

    public func decide(_ composer: ConfirmComposer, item: InboxItem) async throws {
        guard let wireIndex = composer.selectedWireIndex else { return }
        submissionNavigationEpochs[item.id] = requestNavigationEpoch
        clearRequestError(for: item.id)
        composer.isSending = true
        defer { composer.isSending = false }
        _ = try await backend.submitConfirm(
            macId: item.macId, requestId: item.requestId, wireIndex: wireIndex, dismiss: false, input: composer.inputToSend
        )
    }

    public func dismiss(_ composer: ConfirmComposer, item: InboxItem) async throws {
        submissionNavigationEpochs[item.id] = requestNavigationEpoch
        clearRequestError(for: item.id)
        composer.isSending = true
        defer { composer.isSending = false }
        _ = try await backend.submitConfirm(macId: item.macId, requestId: item.requestId, wireIndex: nil, dismiss: true, input: nil)
    }

    private func isReservedForPage(_ item: InboxItem) -> Bool {
        pageSubmission?.batch.ids.contains(item.id) == true
    }

    private func mixedVisit(forQuestion id: String) -> NoteVisit? {
        guard let visit = noteVisit, visit.question?.id == id, !visit.notes.isEmpty else { return nil }
        return visit
    }

    public func retry(_ item: InboxItem) async throws {
        _ = try await captureRetry(item)()
    }

    private func retryBatch(_ item: InboxItem, message: String) -> RequestPageBatch? {
        guard item.submissionAction != "cancel", let visit = noteVisit, visit.question != nil,
              !visit.notes.isEmpty, visit.members.contains(where: { $0.id == item.id }) else { return nil }
        let intent: RequestPageIntent = item.id == visit.questionID ? .retry(clientMsgId: message) : .answer
        return captureRequestPage(visit, intent: intent)
    }

    public func canRetry(_ item: InboxItem) -> Bool {
        guard case .failed(let message, _) = item.state, !isReservedForPage(item) else { return false }
        return retryBatch(item, message: message).map { !finishesOpenReply(in: noteVisit!) && pageSendBlock($0) == nil } ?? true
    }

    public func captureRetry(_ item: InboxItem) -> @MainActor () async throws -> NotePageSendResult? {
        guard case .failed(let message, _) = item.state else { return { .paused } }
        if let batch = retryBatch(item, message: message) {
            guard !finishesOpenReply(in: noteVisit!) else { return { .paused } }
            return { await self.sendPage(batch) }
        }
        let epoch = requestNavigationEpoch
        return {
            guard !self.isReservedForPage(item) else { return .paused }
            try await self.retry(message, item: item, epoch: epoch)
            return nil
        }
    }

    func retry(_ message: String, item: InboxItem, epoch: UInt64) async throws {
        lateBatchGroups[message] = nil
        pruneLateBatchGroups()
        submissionNavigationEpochs[item.id] = epoch
        clearRequestError(for: item.id)
        try await backend.retrySubmission(clientMsgId: message)
    }

    public func discardFailure(_ item: InboxItem) async {
        guard !isReservedForPage(item) else { return }
        if case .failed(let clientMsgId, _) = item.state {
            lateBatchGroups[clientMsgId] = nil
            pruneLateBatchGroups()
            await backend.discardSubmission(clientMsgId: clientMsgId)
        }
    }

    // MARK: history

    public func deleteHistory(id: String) async { await backend.deleteHistory(id: id) }
    public func clearHistory() async { await backend.clearHistory() }

    // MARK: pairing and Macs

    public func startPairing(code: String) async { await backend.startPairing(code: code) }
    public func cancelPairing() async { await backend.cancelPairing() }
    public func finishPairing() async { await backend.finishPairing() }
    public func unpair(_ mac: MacState) async { await backend.unpair(macId: mac.id) }
    public func rename(_ mac: MacState, to alias: String?) async { await backend.renameMac(macId: mac.id, alias: alias) }
    public func setIcon(_ mac: MacState, to icon: String?) async { await backend.setMacIcon(macId: mac.id, icon: icon) }
    public func macIcon(for macId: String) -> DeviceIcon {
        state.macs.first(where: { $0.id == macId })?.effectiveIcon ?? .defaultComputer
    }
    public func forgetAll() async {
        cancelAdvance()
        inboxPath = []
        agentPath = []
        taskComposer?.discard()
        taskComposer = nil
        await backend.forgetAll()
    }

    public func updatePushToken(_ token: Data?) async { await backend.updatePushToken(token) }
    public func setDeviceName(_ name: String) async { await backend.setDeviceName(name) }
    public func setDeviceIcon(_ icon: String?) async { await backend.setDeviceIcon(icon) }
}
