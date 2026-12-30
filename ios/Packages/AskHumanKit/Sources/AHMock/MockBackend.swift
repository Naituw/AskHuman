import Foundation
import AHProtocol
import AHCore
import AHStore

/// An in-memory `RemoteBackend` with sample data: the app's demo mode, previews, screenshots and
/// UI tests run on it. Delays are scaled by `latency` so that tests can run at full speed.
public actor MockBackend: RemoteBackend {
    public enum Scenario: String, Sendable, CaseIterable {
        /// Two paired Macs, a mixed inbox and some history.
        case demo
        /// Durable failed, incomplete, and interrupted results with native idle control.
        case agentResults
        /// A supervising session and a historical tree with folded children.
        case agentTree
        /// First launch: nothing paired.
        case empty
        /// Two paired online Macs with an empty inbox.
        case caughtUp
        /// Paired Macs that are not reachable.
        case offline
        /// The demo, with this month's traffic close to the broker's free quota.
        case quota
        /// The demo with one short question left: sending it empties the inbox.
        case single
        /// The demo with two long questions left: the second must start at its top whatever the first
        /// was scrolled to.
        case longs
        /// The demo with one request left: the Markdown showcase (soft breaks, a table, a diagram, code).
        case markdown
        /// The demo with one request left: a select-only form of three questions that needs a scroll.
        case strict
        /// The demo with one request left: two select-only questions whose options break lines on purpose, the taller card
        /// being the one that can give up less height (the shape in which a page that hands its content a height of its own
        /// squeezes the lines out of the options).
        case optionWrap
        /// The demo with one request left: the Markdown showcase's tall message over two short questions.
        case tall
        /// The demo with one request left: a message with a link of every kind (a web address, an app's scheme, a
        /// scheme no app has claimed, mail, one that is not followed) and a question with a link in it.
        case links
        /// The demo with one request left: a message with four pictures (wide, tall, square, panoramic)
        /// and a note file.
        case gallery
        /// The demo, with both Macs on an AskHuman that predates the todos (`caps.todos == false`).
        case outdated
        /// The demo, with both Macs syncing their todos through iCloud (the Office iMac has a project of its own).
        case bothSync
        /// The demo, with both Macs taking the todos picked while answering (`caps.answerTodos`) and a queue of seven
        /// todos for the project of the Home MacBook Pro's requests. The other scenarios have Macs from before that.
        case todoPick
        /// The demo with one request left, from Macs that open the todos a message links to (`caps.messageRefs`): its message
        /// and question link to a todo that waits for the person, one an Agent finished, one an Agent works on and one the Mac
        /// no longer has. The AskHuman project of the Home MacBook Pro holds todos Agents work on and talked about.
        case todoCollab
        /// Inline Agent session references (`caps.agentRefs`): a request and history entry showcasing all 7 Agent kinds,
        /// all 5 live/historical states, live title updates, and ambiguous prefix handling.
        case agentRefs
        /// The demo, with both Macs on an AskHuman that has away mode (`caps.away`); nothing is away yet.
        case away
        /// `away` with the Home MacBook Pro already away: for 40 minutes, with a note, one session of its own muted and
        /// another asking normally anyway, and the migration question an escalation.
        case awayOn
        /// Paired Macs that have not answered yet, as right after the app opened: the lists are
        /// still loading. They stay so unless a sync delay is given, after which the demo appears.
        case syncing
        /// Macs that take notes written on the message (`caps.annotations`) and three requests about a session cache:
        /// one that offers notes, one the Mac sent as plain text, one from a Mac that has none, and one whose message is
        /// taller than the screen.
        case annotations
        /// Interactive HTML attachment, inline HTML preview, and image annotations (`caps.htmlAnnotations`).
        case htmlAnnotations
        /// Inline local Markdown links, inline images, and anchored unavailable popovers (`caps.inlineAssets`).
        case inlineAssets
        /// An interjectable note beside the usual questions and confirmations.
        case notes
        case noteInterject
        case notesPage, notesPageMixedModes, singleNotePage
        case sessionPageMixed, sessionPageNotesFirst, sessionPageQuestionFirst, sessionPageWebLimit, sessionPageReading
        /// The note stops accepting replies while the app is in the background.
        case noteOffInBackground
        case noteWake
        case noteOff
        /// An inbox with one note for each reply mode.
        case notesOnly
        /// Macs that take notes and eight requests that have no message: a short question, a long one, a strict choice, plain
        /// text, a Mac without notes, What's next, two questions, and (for contrast) one with a message. The phone shows a
        /// request that is one question (and not What's next) with the question in the message area.
        case direct
        /// Macs that read a session's earlier exchanges back (`caps.sessionHistory`; the Home MacBook Pro only) and requests of
        /// four sessions: one with 23 exchanges, one with 3, one with none, a request that names no session, and one on the Mac
        /// that cannot read history. `demo` keeps its requests as they are: it is the page without an entry.
        case sessionHistory
        /// A short thread with a received note and replies by interject and wake.
        case sessionNotes
        /// `sessionHistory` with a Home MacBook Pro that also describes the pictures of the exchanges
        /// (`caps.historyPictures`), a session whose exchanges carry pictures of every kind (docs/specs/
        /// ios-history-pictures.md), and a finished request of the History tab whose pictures the Mac still has.
        case historyPictures
        /// The demo with one request left, from a Mac that makes previews of pictures (`caps.assetPreview`;
        /// docs/specs/ios-attachment-traffic.md): five pictures, two with a preview, one too small for one, one whose preview
        /// cannot be opened, and one whose file fails at the first try.
        case previews
        /// The demo with one request left, and a finished one in the History tab, whose texts and attachments (Markdown, text, HTML,
        /// a diff, a PDF, a file of 9 MB) all say "lighthouse" a known number of times (`MockData+Find.swift`): for the search.
        case find
        /// The demo, with both Macs on an AskHuman that marks sessions (`caps.sessionMarks`; docs/specs/session-marks.md):
        /// five sessions carry a mark (a letter, an icon, with and without a label) and the others can be given one.
        case marks

        var servesNotes: Bool {
            switch self {
            case .sessionPageMixed, .sessionPageNotesFirst, .sessionPageQuestionFirst, .sessionPageWebLimit, .sessionPageReading,
                 .notes, .notesPage, .notesPageMixedModes, .singleNotePage, .noteInterject, .noteOffInBackground, .noteWake, .noteOff, .notesOnly, .sessionNotes: return true
            default: return false
            }
        }
    }

    /// A submission as the mock received it (for tests).
    public struct Submission: Equatable, Sendable {
        public var macId: String
        public var requestId: String
        public var action: String
        public var answers: [AnswerItem]
        public var wireIndex: Int?
        public var dismiss: Bool
        public var input: String?
        /// Project todos picked with an answer.
        public var todoIds: [String] = []
        /// The one-shot instruction that went with the answer.
        public var directive: AnswerDirective?
        /// Notes written on passages of the message that went with the answer.
        public var annotations: [AnnotationItem] = []
        /// Notes and visual marks on attachments or reply images.
        public var attachmentAnnotations: [AttachmentAnnotationGroup] = []
        public var wake = false
    }

    public nonisolated let states: AsyncStream<EngineState>
    public nonisolated let events: AsyncStream<EngineEvent>

    /// A message to an Agent as the mock received it (for tests).
    public struct InterjectRecord: Equatable, Sendable {
        public var macId: String
        public var agentKey: String
        public var text: String
        public var files: Int
    }

    private let stateOut: AsyncStream<EngineState>.Continuation
    let eventOut: AsyncStream<EngineEvent>.Continuation
    var state: EngineState
    private var entries: [HistoryEntry]
    let latency: Double
    private let noteOffInBackground: Bool

    /// Real seconds until the `syncing` scenario turns into the demo; `nil` keeps it syncing.
    let syncDelay: Double?
    let now: @Sendable () -> Date
    private var pairingTask: Task<Void, Never>?
    var counter = 0

    // Agents, watches, interjections and tasks (`MockBackend+Agents.swift`).
    var watchTasks: [String: Task<Void, Never>] = [:]
    var interjectQueues: [String: [InterjectRecord]] = [:]
    var recallJournal: [String: [String: InterjectInfo]] = [:]
    var taskTasks: [String: Task<Void, Never>] = [:]
    var taskDrafts: [String: TaskDraft] = [:]
    var taskOptionsRequests: [String: String] = [:]
    var taskSkillsRequests: [TaskSkillsKey: String] = [:]
    public internal(set) var interjects: [InterjectRecord] = []
    public internal(set) var createdTasks: [TaskDraft] = []
    /// Makes the next new task fail with this reason (a one-shot).
    public var failNextTask: String?
    public var failNextInterject: String?
    var failNextInterjectQuery: BackendError?
    /// Whether the Macs list models for the new task form; `false` is a Mac that is too old to.
    public var offersModels = true
    public internal(set) var lastTaskOptionsRequest: TaskOptionsGet?
    /// Whether the Macs control Cursor's Max mode (an account on the old request-based plan).
    public var offersMaxControl = false
    public var offersTaskAttachments = true
    public var failNextTaskUpload = false
    /// The forms behind the Agents the mock started for new tasks (`macId|agentKey`).
    var launchedDrafts: [String: TaskDraft] = [:]
    /// How many Agents one Mac may follow (the real limit unless a test lowers it).
    public var followLimit = Wire.maxFollow
    /// The Agent picks queued messages up after this many seconds (scaled by the latency);
    /// `nil` keeps them queued until `consumeInterjects` is called.
    public var interjectConsumeDelay: Double? = 4

    // Away mode (`MockBackend+Away.swift`).
    /// A change of away mode as the mock received it (for tests); `setting` is `on` / `off` for the global switch.
    public struct AwayCall: Equatable, Sendable {
        public var macId: String
        public var sessionId: String?
        public var setting: String
        public var note: String?
    }
    public internal(set) var awayCalls: [AwayCall] = []

    // Session marks and titles (`MockBackend+Marks.swift`).
    /// A change of a mark or a title as the mock received it (for tests).
    public struct SessionEditCall: Equatable, Sendable {
        public var macId: String
        public var agentKey: String
        public var mark: MarkView?
        public var title: String?
    }
    public internal(set) var sessionEditCalls: [SessionEditCall] = []
    /// Makes the next session edit be refused with this reason, as a Mac would (a one-shot).
    public var failNextSessionEdit: String?

    // Todos (`MockBackend+Todos.swift`).
    var todoRows: [String: [TodoProjectRow]] = [:]
    /// What a Mac sends instead of `todoRows` while it syncs, when it has to say something else.
    var todoSyncedRows: [String: [TodoProjectRow]] = [:]
    /// The todos of each project, by `macId|projectId`.
    var todoLists: [String: ProjectTodos] = [:]
    var todoRev: UInt64 = 1
    var todoWatchers: Set<String> = []
    /// Answers already given, by `clientMsgId`: a repeated write gets the first answer again.
    var todoAcks: [String: TodoAck] = [:]
    public internal(set) var todoOps: [TodoOperation] = []
    /// Makes the next todo write fail the way a Mac that could not store it does (a one-shot).
    public var failNextTodoWrite: String?
    /// The next this many todo writes are done by the Mac, but its answer never arrives (the call times out).
    /// Asking again with the same `clientMsgId` gets the answer the Mac stored.
    public var loseNextTodoAnswers = 0
    /// The next this many asks for a Mac's todo projects get no answer (the call times out).
    public var loseNextTodoProjectAnswers = 0
    /// What the Home MacBook Pro's sync line says is wrong (`notSignedIn`, `quota`, …); `nil` when nothing is.
    var todoProjectCacheStore: LocalStore?
    public var todoSyncProblem: String?
    /// The Macs that sync their todos through iCloud (`mode: icloud`); the others keep their own.
    var syncingTodoMacs: Set<String> = [MockData.homeMacId]
    /// The claim, reminder mark and thread of todos, by todo id; laid over the lists the Macs send.
    var todoCollab: [String: MockTodoCollab] = [:]

    // Session history (`MockBackend+SessionHistory.swift`).
    /// What the Macs hold of each Agent session, newest first, by agent key.
    var sessionHistories: [String: [SessionExchange]] = [:]
    /// The titles each session has had, oldest first, by agent key: they ride on every page of the session.
    var sessionTitleHistories: [String: [SessionTitleChange]] = [:]
    /// What the phone was told of them (kept like the real phone keeps it), by `LocalStore.titleTimelineKey`.
    var toldTitleTimelines: [String: [SessionTitleChange]] = [:]
    /// A read of a session's history as the mock received it (for tests).
    public struct SessionHistoryCall: Equatable, Sendable {
        public var macId: String
        public var agentKey: String
        public var beforeMs: Int64
        public var beforeId: String?
        public var limit: Int
    }
    public internal(set) var sessionHistoryCalls: [SessionHistoryCall] = []
    /// A read of one exchange as the mock received it (for tests).
    public struct SessionExchangeCall: Equatable, Sendable {
        public var macId: String
        public var id: String

        public init(macId: String, id: String) {
            self.macId = macId
            self.id = id
        }
    }
    public internal(set) var sessionExchangeCalls: [SessionExchangeCall] = []
    /// The next this many reads get no answer from the Mac (the call times out); then it answers again.
    public var failNextSessionHistory = 0
    /// Seconds a read takes before the latency scales it.
    public var sessionHistoryDelay = 0.3
    /// A file a UI test makes to let the reads finish: until it exists a read waits (at most a minute).
    public var sessionHistoryGate: String?
    /// What the working Agent's live view says as its latest text (`MockData.watchLatest`): `thinking` or `answer`, both
    /// long, or `short`. Unset keeps the text of a Mac from before the latest text.
    public var watchText: String?
    /// What it says from the third frame on (`-AHWatchTextNext`): the next paragraph of the Agent, which the page shows
    /// when its replacement interval allows. Unset keeps the first text.
    public var watchTextNext: String?
    /// Seconds between the frames of the working Agent's live view (`-AHWatchTick`); unset: twice the latency, at least 0.05.
    public var watchTick: Double?

    public struct NoteAckBatchSubmission: Equatable, Sendable {
        public var macId: String
        public var requestIds: [String]
    }

    public private(set) var noteAckBatches: [NoteAckBatchSubmission] = []

    public func setBatchNoteAck(_ enabled: Bool, for macId: String = MockData.homeMacId) {
        guard let index = state.macs.firstIndex(where: { $0.id == macId }) else { return }
        state.macs[index].caps.batchNoteAck = enabled
        publish()
    }

    public private(set) var submissions: [Submission] = []
    private var pendingSubmissions: [String: Submission] = [:]
    public private(set) var uploads: [UploadSource] = []
    public private(set) var seen: [String] = []
    /// The requests taken off the lists with "Remove for now": out of `state.inbox` until their Mac is back (`setLink`).
    var removedForNow: [InboxItem] = []
    /// Mac ids the mock treats as unreachable: submissions to them throw `.macOffline`.
    public var unreachable: Set<String> = []
    /// Makes the next submission fail the way an unanswered one does.
    public var failNextSubmission = false
    private var submissionRefusals: [String: String] = [:]
    /// Tests can deliver the acknowledgement or an external finish themselves.
    var holdsSubmissionAcknowledgements = false
    #if DEBUG
    var holdProjectList = false
    var projectListRead: CheckedContinuation<Void, Never>?
    /// The next read of a single todo answers with the todo as it was when asked, but only once released: a slow answer.
    var holdNextTodoDetail = false
    var todoDetailRead: CheckedContinuation<Void, Never>?
    var todoDetailTestChannel: String?
    public private(set) var sessionRetries: [String] = []
    #endif
    var beforeSendingSnapshot: (@Sendable (InboxItem) async -> Void)?
    var beforeUploadReturns: (@Sendable () async -> Void)?

    // Previews (`MockBackend+Previews.swift`).
    /// The pictures whose file has been downloaded: a viewer shows that, whatever the Mac offers of a preview.
    var originalsOnPhone: Set<String> = []
    /// The pictures whose file the Mac fails to send at the next try (each fails once).
    public var failingOriginals: Set<String> = []
    /// A file a UI test makes to let the file of a picture that has a preview arrive: until it exists, that download waits
    /// (at most a minute), so that a test can look at the progress and at what is on the screen meanwhile.
    var originalGate: String?

    /// `syncDelay` (real seconds) ends the `syncing` scenario that long after the start; `cachedInbox`
    /// lets that scenario begin with the requests the phone kept from the last run. `summariesOnly` strips the full
    /// request from every inbox item, as a Mac's snapshot has them before the phone asks for the text (the mock never
    /// delivers it): the pages of those requests stay on the one that waits for it.
    public init(
        scenario: Scenario = .demo, latency: Double = 1, syncDelay: Double? = nil, cachedInbox: Bool = false,
        summariesOnly: Bool = false, now: @escaping @Sendable () -> Date = { Date() }
    ) {
        let (stateStream, stateContinuation) = AsyncStream<EngineState>.makeStream(bufferingPolicy: .bufferingNewest(1))
        let (eventStream, eventContinuation) = AsyncStream<EngineEvent>.makeStream()
        states = stateStream
        events = eventStream
        stateOut = stateContinuation
        eventOut = eventContinuation
        self.latency = latency
        self.syncDelay = scenario == .syncing ? syncDelay : nil
        self.noteOffInBackground = scenario == .noteOffInBackground
        self.now = now
        // Screenshot captures pin the fixture dates without changing the clock of the running mock.
        let date = ProcessInfo.processInfo.environment["AH_UI_FIXTURE_EPOCH"]
            .flatMap(Double.init).map(Date.init(timeIntervalSince1970:)) ?? now()
        var initial: EngineState
        switch scenario {
        case .demo, .agentResults, .agentTree, .caughtUp, .quota, .single, .longs, .markdown, .strict, .optionWrap, .tall, .links, .gallery, .outdated, .bothSync,
             .todoPick, .todoCollab, .agentRefs, .away, .awayOn, .annotations, .htmlAnnotations, .inlineAssets, .notes, .notesPage, .notesPageMixedModes, .singleNotePage, .noteInterject, .noteOffInBackground, .noteWake, .noteOff, .notesOnly,
             .sessionPageMixed, .sessionPageNotesFirst, .sessionPageQuestionFirst, .sessionPageWebLimit, .sessionPageReading,
             .direct, .sessionHistory, .sessionNotes, .historyPictures, .previews, .find, .marks:
            let inbox: [InboxItem]
            switch scenario {
            case .caughtUp: inbox = []
            case .single: inbox = MockData.inbox(now: date).filter { $0.requestId == "req-select" }
            case .longs: inbox = MockData.longPair(now: date)
            case .markdown: inbox = MockData.markdownOnly(now: date)
            case .strict: inbox = MockData.strictOnly(now: date)
            case .optionWrap: inbox = MockData.optionWrapOnly(now: date)
            case .tall: inbox = MockData.tallMessageOnly(now: date)
            case .links: inbox = MockData.linksOnly(now: date)
            case .gallery: inbox = MockData.galleryOnly(now: date)
            case .sessionPageMixed, .sessionPageNotesFirst, .sessionPageQuestionFirst, .sessionPageWebLimit, .sessionPageReading:
                inbox = MockData.sessionPageInbox(scenario)
            case .annotations: inbox = MockData.annotationsInbox(now: date)
            case .htmlAnnotations: inbox = MockData.htmlAnnotationsInbox(now: date)
            case .inlineAssets: inbox = MockData.inlineAssetsInbox(now: date)
            case .singleNotePage: inbox = Array(MockData.notesPageInbox(mixed: false, now: date).prefix(1))
            case .notesPage, .notesPageMixedModes: inbox = MockData.notesPageInbox(mixed: scenario == .notesPageMixedModes, now: date)
            case .notes: inbox = MockData.noteInbox([.interject], now: date) + MockData.inbox(now: date)
            case .noteInterject, .noteOffInBackground: inbox = MockData.noteInbox([.interject], now: date)
            case .noteWake: inbox = MockData.noteInbox([.wake], now: date)
            case .noteOff: inbox = MockData.noteInbox([.off], now: date)
            case .notesOnly: inbox = MockData.noteInbox([.interject, .wake, .off], now: date)
            case .direct: inbox = MockData.directInbox(now: date)
            case .sessionHistory: inbox = MockData.sessionHistoryInbox(now: date)
            case .sessionNotes: inbox = MockData.sessionNotesInbox(now: date)
            case .historyPictures: inbox = MockData.historyPicturesInbox(now: date)
            case .previews: inbox = MockData.previewsOnly(now: date)
            case .find: inbox = MockData.findOnly(now: date)
            case .todoPick: inbox = MockData.todoPickInbox(now: date)
            case .todoCollab: inbox = MockData.todoCollabInbox(now: date)
            case .agentRefs: inbox = MockData.agentRefsInbox(now: date)
            default: inbox = MockData.inbox(now: date)
            }
            let traffic = scenario == .quota
                ? TrafficStats(month: "2026-10", sentBytes: 460_000_000, receivedBytes: 480_000_000, sentMessages: 41_000, receivedMessages: 77_000)
                : TrafficStats(month: "2026-10", sentBytes: 18_432, receivedBytes: 96_210, sentMessages: 41, receivedMessages: 77)
            initial = EngineState(
                phase: .connected(via: "tcp"), foreground: true,
                macs: MockData.macs(
                    now: date, knowTodos: scenario != .outdated, pickTodos: scenario == .todoPick,
                    awayMode: scenario == .away || scenario == .awayOn,
                    annotations: scenario == .annotations || scenario == .htmlAnnotations || scenario == .inlineAssets || scenario == .direct || scenario.servesNotes,
                    attachmentAnnotations: scenario == .htmlAnnotations || scenario == .inlineAssets,
                    htmlAnnotations: scenario == .htmlAnnotations,
                    sessionHistoryMacs: [.sessionHistory, .sessionNotes, .historyPictures, .find].contains(scenario) ? [MockData.homeMacId] : [],
                    historyPictureMacs: scenario == .historyPictures ? [MockData.homeMacId] : [],
                    assetPreviewMacs: scenario == .previews || scenario == .historyPictures ? [MockData.homeMacId] : [],
                    notes: scenario.servesNotes, taskSkills: scenario != .outdated,
                    inlineAssets: scenario == .inlineAssets || scenario == .demo,
                    messageRefs: scenario == .todoCollab || scenario == .agentRefs,
                    agentRefs: scenario == .agentRefs,
                    sessionMarks: scenario == .marks
                ), inbox: scenario == .marks ? MockData.naming(sessionsOf: inbox) : inbox,
                push: .registered(expiresAt: date.addingTimeInterval(86_400 * 80)), historyRevision: 1,
                traffic: traffic,
                brokerHost: "broker.example.com",
                agents: scenario == .agentTree ? MockData.agentTreeAgents(now: date) : (scenario == .agentRefs ? MockData.agentRefsAgents(now: date) : MockData.agents(now: date)),
                marks: scenario == .marks ? MockData.marks(now: date) : MarkBook()
            )
            entries = scenario == .marks ? MockData.naming(sessionsOf: MockData.history(now: date)) : MockData.history(now: date)
            if scenario == .historyPictures { entries.insert(MockData.picturesHistoryEntry(now: date), at: 0) }
            if scenario == .find { entries.insert(MockData.findHistoryEntry(now: date), at: 0) }
            if scenario == .agentRefs { entries.insert(MockData.agentRefsHistoryEntry(now: date), at: 0) }
        case .empty:
            initial = EngineState(phase: .idle, foreground: true, push: .noToken)
            entries = []
        case .offline:
            initial = EngineState(
                phase: .backoff(retryAt: date.addingTimeInterval(20), reason: "network"), foreground: true,
                macs: MockData.macs(now: date, link: .brokerDown), inbox: MockData.inbox(now: date),
                push: .registered(expiresAt: date.addingTimeInterval(86_400 * 80)), historyRevision: 1, brokerHost: "broker.example.com"
            )
            entries = MockData.history(now: date)
        case .syncing:
            initial = EngineState(
                phase: .connecting(via: "tcp"), foreground: true,
                macs: MockData.macs(now: date, link: .connecting), inbox: cachedInbox ? MockData.inbox(now: date) : [],
                push: .registered(expiresAt: date.addingTimeInterval(86_400 * 80)), historyRevision: 1, brokerHost: "broker.example.com"
            )
            entries = MockData.history(now: date)
        }
        if scenario == .agentResults {
            for index in initial.agents.indices {
                let key = initial.agents[index].agentKey
                if key == MockData.endedAgentKey || key == MockData.idleAgentKey || key == MockData.unsupportedAgentKey {
                    initial.agents[index].view.state = "idle"
                    initial.agents[index].view.lastTurnFailed = key == MockData.endedAgentKey
                    initial.agents[index].view.lastTurnResult = AgentTurnResult(outcome: key == MockData.endedAgentKey ? "failed" : "incomplete", turnId: "previous",
                        reason: key == MockData.endedAgentKey ? "runtime_error" : "max_turns", at: UInt64(MockData.ms(date)), id: "result-" + key)
                    initial.agents[index].view.canInterject = CanInterject(ok: key != MockData.unsupportedAgentKey, reason: key == MockData.unsupportedAgentKey ? "idleUnsupported" : nil)
                }
                if key == MockData.officeAgentKey {
                    initial.agents[index].view.state = "idle"
                    initial.agents[index].view.lastTurnResult = AgentTurnResult(outcome: "interrupted", reason: "user_interrupt", at: UInt64(MockData.ms(date)), id: "interrupted")
                }
            }
        }
        if scenario == .away || scenario == .awayOn {
            // The Macs that know away mode are the ones that offer quick replies too.
            MockData.applyQuickReplies(to: &initial)
            for index in initial.macs.indices where initial.macs[index].caps.away {
                initial.macs[index].away = AwayState(rev: 0, muteAll: false)
            }
        }
        if scenario == .awayOn {
            MockData.applyAwayOn(to: &initial, now: date)
        }
        #if DEBUG
        if let value = UserDefaults.standard.string(forKey: "AHAwayReportScene"), let scene = MockData.ReportScene(rawValue: value) {
            let inbox = MockData.awayReportInbox(scene, now: date)
            if scene == .history {
                let question = inbox.last!
                initial.inbox = [question]
                entries = MockData.reportHistory(Array(inbox.dropLast()))
                sessionHistories[question.view!.agentKey!] = entries.map(MockData.reportExchange)
            } else {
                initial.inbox = inbox
            }
        }
        #endif
        if summariesOnly {
            for index in initial.inbox.indices { initial.inbox[index].view = nil }
        }
        for index in initial.macs.indices {
            initial.macs[index].pendingCount = initial.inbox.filter { $0.macId == initial.macs[index].id }.count
        }
        #if DEBUG
        if scenario.isSessionPage, UserDefaults.standard.bool(forKey: "AHReadingPassage") {
            let home = initial.macs.firstIndex { $0.id == MockData.homeMacId }!
            initial.macs[home].caps.sessionHistory = true
            if scenario == .sessionPageQuestionFirst { initial.inbox[0] = MockData.passageQuestion() }
            let earlier = MockData.sessionHistories(now: MockData.sessionPageDate.addingTimeInterval(-900))
            sessionHistories = ["codex:pairing-timeouts": earlier[MockData.longSessionKey]!]
        }
        #endif
        state = initial
        if scenario == .sessionHistory {
            sessionHistories = MockData.sessionHistories(now: date)
            sessionTitleHistories[MockData.longSessionKey] = MockData.longSessionTitles(now: date)
            entries.append(MockData.longSessionHistoryEntry(now: date))
        }
        if scenario == .sessionNotes { sessionHistories[MockData.notesSessionKey] = MockData.sessionNoteExchanges(now: date) }
        if scenario == .historyPictures { sessionHistories = MockData.sessionHistories(now: date, withPictures: true) }
        if scenario == .find { sessionHistories[MockData.findThreadSessionKey] = MockData.findThreadExchanges(now: date) }
        if scenario == .previews { failingOriginals = [MockData.flakyOriginalAssetId] }
        let sample = MockData.todoSample(now: date)
        todoRows = sample.rows
        todoSyncedRows = sample.syncedRows
        todoLists = sample.lists
        if scenario == .bothSync { syncingTodoMacs = [MockData.homeMacId, MockData.officeMacId] }
        if scenario == .todoCollab { todoCollab = MockData.todoCollabSample(now: date) }
        if scenario == .todoPick {
            todoCollab["todo-pick-4"] = MockTodoCollab(thread: [
                TodoThreadEntry(
                    id: "pick-note", atMs: UInt64(date.timeIntervalSince1970 * 1000), human: true, kind: "note",
                    text: "Keep the mobile layout compact."
                ),
            ])
            // The queue of the project the Home MacBook Pro's requests come from, under the id the Mac makes of its key.
            let projectId = TodoProjectId.of(key: "proj-humaninloop")
            todoLists[MockData.homeMacId + "|" + projectId] = ProjectTodos(
                id: projectId, rev: 1, name: "HumanInLoop", canAuto: false, pending: MockData.pickableTodos(now: date)
            )
        }
    }

    // MARK: lifecycle

    public func start() async {
        #if DEBUG && targetEnvironment(simulator)
        if let channel = UserDefaults.standard.string(forKey: "AHTodoDetailTest") {
            startTodoDetailTest(channel)
        }
        #endif
        publish()
        if let syncDelay {
            Task { [weak self] in
                try? await Task.sleep(for: .seconds(syncDelay))
                await self?.finishSync()
            }
        }
    }

    /// Ends the `syncing` scenario: the broker link is up, the Macs answered and the lists fill in.
    public func finishSync() {
        let date = now()
        state.phase = .connected(via: "tcp")
        state.macs = MockData.macs(now: date)
        if state.inbox.isEmpty { state.inbox = MockData.inbox(now: date) }
        state.agents = MockData.agents(now: date)
        state.traffic = TrafficStats(month: "2026-10", sentBytes: 18_432, receivedBytes: 96_210, sentMessages: 41, receivedMessages: 77)
        refreshCounts()
        publish()
    }

    public func setForeground(_ foreground: Bool) async {
        state.foreground = foreground
        if noteOffInBackground, !foreground, let index = state.inbox.firstIndex(where: { seen.contains($0.requestId) }) {
            state.inbox[index].view?.ask?.replyMode = NoteReplyMode.off.rawValue
        }
        publish()
    }

    /// The mock has no connection to keep: being inactive changes nothing.
    public func setInactive() async {}

    public func refresh() async {
        await pause(0.6)
        publish()
    }

    /// Mac ids the app asked to look into the link of (a notification arrived for a request the inbox lacks).
    public private(set) var linkChecks: [String] = []

    /// The mock has no link to repair: it only keeps the Mac ids for tests to see.
    public func checkLink(macId: String) async {
        linkChecks.append(macId)
    }

    public private(set) var deviceName = "iPhone"
    public private(set) var deviceIcon: String?

    public func setDeviceName(_ name: String) async {
        deviceName = name
    }

    public func setDeviceIcon(_ icon: String?) async {
        deviceIcon = DeviceIcon(wireValue: icon)?.rawValue
    }

    // MARK: pairing

    public func startPairing(code: String) async {
        pairingTask?.cancel()
        let expires = now().addingTimeInterval(300)
        guard code.hasPrefix("ahpair1.") else {
            state.pairing = PairingState(stage: .failed(.invalidCode), macName: "", sas: nil, expiresAt: expires)
            publish()
            return
        }
        state.pairing = PairingState(stage: .connecting, macName: "Travel MacBook Air", sas: nil, expiresAt: expires)
        publish()
        pairingTask = Task { [weak self] in
            guard let self else { return }
            await self.runPairing(expires: expires)
        }
    }

    private func runPairing(expires: Date) async {
        let name = "Travel MacBook Air"
        for (stage, sas, delay) in [
            (PairingStage.waitingForMac, String?.none, 0.8),
            (PairingStage.macConfirming, "428 913", 2.4),
            (PairingStage.finishing, "428 913", 0.8),
        ] {
            await pause(delay)
            if Task.isCancelled { return }
            state.pairing = PairingState(stage: stage, macName: name, sas: sas, expiresAt: expires)
            publish()
        }
        await pause(0.8)
        if Task.isCancelled { return }
        let macId = "mocktravelmacmacmacmacmac"
        state.macs.append(MacState(
            id: macId, name: name, macName: name, alias: nil, link: .online,
            caps: Caps(newTask: true, interject: true, watch: true), slot: SlotInfo(active: false, autoActivation: true),
            pairedAt: now(), lastSeenAt: now(), pendingCount: 0, pushStatus: "ok"
        ))
        state.brokerHost = state.brokerHost ?? "broker.example.com"
        state.pairing = PairingState(stage: .done(macId: macId), macName: name, sas: "428 913", expiresAt: expires)
        publish()
        eventOut.yield(.pairingFinished(macId: macId))
    }

    public func cancelPairing() async {
        pairingTask?.cancel()
        state.pairing = nil
        publish()
    }

    public func finishPairing() async {
        state.pairing = nil
        publish()
    }

    public func unpair(macId: String) async {
        guard let mac = state.macs.first(where: { $0.id == macId }) else { return }
        pendingSubmissions = pendingSubmissions.filter { $0.value.macId != macId }
        state.macs.removeAll { $0.id == macId }
        state.inbox.removeAll { $0.macId == macId }
        removedForNow.removeAll { $0.macId == macId }
        state.removedForNowIds = Set(removedForNow.map(\.id))
        dropAgents(of: macId)
        refreshCounts()
        publish()
        eventOut.yield(.macUnpaired(macId: macId, macName: mac.name))
    }

    public func forgetAll() async {
        pairingTask?.cancel()
        for mac in state.macs {
            eventOut.yield(.macUnpaired(macId: mac.id, macName: mac.name))
            dropAgents(of: mac.id)
        }
        pendingSubmissions.removeAll()
        state.macs = []
        state.inbox = []
        removedForNow = []
        state.removedForNowIds = []
        state.agents = []
        state.tasks = []
        state.pairing = nil
        state.brokerHost = nil
        state.phase = .idle
        publish()
    }

    public func renameMac(macId: String, alias: String?) async {
        guard let index = state.macs.firstIndex(where: { $0.id == macId }) else { return }
        let trimmed = alias?.trimmingCharacters(in: .whitespacesAndNewlines)
        state.macs[index].alias = (trimmed?.isEmpty ?? true) ? nil : trimmed
        state.macs[index].name = state.macs[index].alias ?? state.macs[index].macName
        for item in state.inbox.indices where state.inbox[item].macId == macId { state.inbox[item].macName = state.macs[index].name }
        publish()
    }

    public func setMacIcon(macId: String, icon: String?) async {
        guard let index = state.macs.firstIndex(where: { $0.id == macId }) else { return }
        state.macs[index].iconOverride = DeviceIcon(wireValue: icon)?.rawValue
        publish()
    }

    // MARK: requests

    public func requestState(id: String) -> RequestState? { state.inbox.first { $0.id == id }?.state }

    public func markSeen(macId: String, requestId: String) async {
        guard let index = state.inbox.firstIndex(where: { $0.macId == macId && $0.requestId == requestId }) else { return }
        seen.append(requestId)
        state.inbox[index].unread = false
        publish()
    }

    public func submitNoteAckBatch(macId: String, requestIds: [String]) async throws -> String {
        guard !requestIds.isEmpty, requestIds.count <= Wire.maxNoteAckBatch, Set(requestIds).count == requestIds.count
        else { throw BackendError.invalid("Invalid note batch.") }
        let indices = try requestIds.map { requestId in
            let index = try inboxIndex(macId: macId, requestId: requestId, kind: "ask")
            guard state.inbox[index].view?.ask?.isNote == true else { throw BackendError.invalid("Expected a note.") }
            return index
        }
        noteAckBatches.append(.init(macId: macId, requestIds: requestIds))
        counter += 1
        let id = "mock-msg-\(counter)"
        let since = now()
        var pending: [String] = []
        for index in indices {
            let item = state.inbox[index]
            pendingSubmissions[item.id] = Submission(macId: macId, requestId: item.requestId, action: "send",
                                                     answers: [AnswerItem(q: 0, sel: [0])], wireIndex: nil, dismiss: false, input: nil)
            state.inbox[index].submissionAction = "send"
            let refusal = submissionRefusals.removeValue(forKey: item.id)
            if let reason = refusal ?? (failNextSubmission ? "timeout" : nil) {
                let failedId = refusal == nil ? id : "\(id):\(item.requestId)"
                state.inbox[index].state = .failed(clientMsgId: failedId, reason: reason)
                eventOut.yield(.submissionFailed(macId: macId, requestId: item.requestId, reason: reason))
            } else {
                state.inbox[index].state = .sending(clientMsgId: id, since: since)
                pending.append(item.id)
            }
        }
        failNextSubmission = false
        publish()
        if !holdsSubmissionAcknowledgements, !pending.isEmpty {
            let delay = latency * 0.7
            Task { [weak self, pending] in
                if delay > 0 { try? await Task.sleep(for: .seconds(delay)) }
                await self?.finishBatch(pending, message: id)
            }
        }
        return id
    }

    public func simulateBatchAcknowledgement(containing requestId: String, macId: String = MockData.homeMacId) {
        guard let batch = noteAckBatches.last(where: { $0.macId == macId && $0.requestIds.contains(requestId) }),
              case .sending(let message, _) = requestState(id: CachedRequest.key(macId, requestId)) else { return }
        let ids = batch.requestIds.map { CachedRequest.key(macId, $0) }
        finishBatch(ids, message: message)
    }

    func finishBatch(_ ids: [String], message: String) {
        let events = ids.compactMap { id -> RequestFinishedEvent? in
            guard case .sending(message, _) = requestState(id: id) else { return nil }
            return recordFinish(id, outcome: .answered, submission: pendingSubmissions[id], by: nil)
        }
        guard !events.isEmpty else { return }
        refreshCounts()
        publish()
        eventOut.yield(.requestsFinished(events))
    }

    public func submitAnswer(
        macId: String, requestId: String, action: String, answers: [AnswerItem], todoIds: [String], directive: AnswerDirective?,
        annotations: [AnnotationItem], attachmentAnnotations: [AttachmentAnnotationGroup], wake: Bool
    ) async throws -> String {
        let index = try inboxIndex(macId: macId, requestId: requestId, kind: "ask")
        // As on the Mac, a cancellation drops the notes.
        let notes = action == "cancel" ? [] : annotations
        let attNotes = action == "cancel" ? [] : attachmentAnnotations
        let submission = Submission(
            macId: macId, requestId: requestId, action: action, answers: answers, wireIndex: nil, dismiss: false, input: nil,
            todoIds: todoIds, directive: action == "cancel" ? nil : directive, annotations: notes,
            attachmentAnnotations: attNotes, wake: wake
        )
        if let ask = state.inbox[index].view?.ask, ask.isNote,
           !notes.isEmpty || !attNotes.isEmpty || answers.contains(where: { $0.text != nil || !$0.images.isEmpty || !$0.files.isEmpty }) {
            let rejection: NoteReplyRejection?
            switch ask.noteReplyMode {
            case .off: rejection = .unavailable
            case .wake where !wake: rejection = .needsWake
            default: rejection = nil
            }
            if let rejection {
                return try await settle(
                    index: index, outcome: .answered, submission: submission, refusal: rejection.rawValue
                )
            }
        }
        if action != "cancel", let directive { applyDirective(directive, macId: macId, request: state.inbox[index]) }
        // The Mac looks the picked todos up before it takes the answer: when one is gone it refuses all of it.
        let refused = action == "send" && !todoIds.isEmpty
            && !hasPickedTodos(macId: macId, projectKey: state.inbox[index].summary.project.key, ids: todoIds)
        return try await settle(
            index: index, outcome: action == "cancel" ? .cancelled : .answered, submission: submission,
            refusal: refused ? Wire.todoGone : nil
        )
    }

    public func submitConfirm(macId: String, requestId: String, wireIndex: Int?, dismiss: Bool, input: String?) async throws -> String {
        let index = try inboxIndex(macId: macId, requestId: requestId, kind: "confirm")
        let submission = Submission(macId: macId, requestId: requestId, action: "decide", answers: [], wireIndex: wireIndex, dismiss: dismiss, input: input)
        return try await settle(index: index, outcome: dismiss ? .dismissed : .answered, submission: submission)
    }

    private func inboxIndex(macId: String, requestId: String, kind: String) throws -> Int {
        guard let index = state.inbox.firstIndex(where: { $0.macId == macId && $0.requestId == requestId }),
              state.inbox[index].view != nil, state.inbox[index].summary.kind == kind
        else { throw BackendError.unknownRequest }
        if unreachable.contains(macId) || state.macs.first(where: { $0.id == macId })?.link != .online { throw BackendError.macOffline }
        if case .sending = state.inbox[index].state { throw BackendError.invalid("This request is already being sent.") }
        return index
    }

    private func settle(
        index: Int, outcome: HistoryOutcome, submission: Submission, refusal: String? = nil
    ) async throws -> String {
        let item = state.inbox[index]
        counter += 1
        let clientMsgId = "mock-msg-\(counter)"
        let injected = submissionRefusals.removeValue(forKey: item.id)
        submissions.append(submission)
        pendingSubmissions[item.id] = submission
        state.inbox[index].submissionAction = injected == nil && refusal == nil && item.view?.ask != nil ? submission.action : nil
        if let rejection = injected.flatMap(NoteReplyRejection.init(rawValue:)) {
            state.inbox[index].view?.ask?.replyMode = rejection.mode.rawValue
        }
        if let reason = injected ?? refusal ?? (failNextSubmission ? "timeout" : nil) {
            if injected == nil && refusal == nil { failNextSubmission = false }
            state.inbox[index].state = .failed(clientMsgId: clientMsgId, reason: reason)
            publish()
            eventOut.yield(.submissionFailed(macId: item.macId, requestId: item.requestId, reason: reason))
            return clientMsgId
        }
        state.inbox[index].state = .sending(clientMsgId: clientMsgId, since: now())
        await beforeSendingSnapshot?(item)
        publish()
        scheduleFinish(item.id, outcome: outcome, submission: submission)
        return clientMsgId
    }

    private func scheduleFinish(_ id: String, outcome: HistoryOutcome, submission: Submission?) {
        if holdsSubmissionAcknowledgements { return }
        let delay = latency * 0.7
        Task { [weak self] in
            try? await Task.sleep(for: .seconds(delay))
            await self?.finish(id, outcome: outcome, submission: submission)
        }
    }

    /// `by` names the other phone that finished the request; it is `nil` when our own submission did.
    private func finish(_ id: String, outcome: HistoryOutcome, submission: Submission?, by: String? = nil) {
        guard let event = recordFinish(id, outcome: outcome, submission: submission, by: by) else { return }
        refreshCounts()
        publish()
        eventOut.yield(.requestFinished(macId: event.macId, requestId: event.requestId, outcome: outcome,
                                        by: by, receivedOnly: event.receivedOnly))
    }

    private func recordFinish(_ id: String, outcome: HistoryOutcome, submission: Submission?, by: String?) -> RequestFinishedEvent? {
        guard let index = state.inbox.firstIndex(where: { $0.id == id }), let view = state.inbox[index].view else { return nil }
        let item = state.inbox.remove(at: index)
        pendingSubmissions[id] = nil
        let choice = submission?.wireIndex.flatMap { index in view.confirm?.choices.first { $0.wireIndex == index }?.label }
        let entry = HistoryEntry(
            id: item.id, macId: item.macId, macName: item.macName, request: view, outcome: outcome, by: by,
            answers: submission?.answers ?? [], annotations: submission?.annotations ?? [],
            attachmentAnnotations: submission?.attachmentAnnotations ?? [], confirmChoice: choice,
            confirmInput: submission?.input, receivedAt: item.receivedAt, finishedAt: now()
        )
        entries.insert(entry, at: 0)
        state.historyRevision += 1
        return RequestFinishedEvent(macId: item.macId, requestId: item.requestId, outcome: outcome,
                                    by: by, receivedOnly: entry.isNoteReceivedOnly)
    }

    public func retrySubmission(clientMsgId: String) async throws {
        guard let index = state.inbox.firstIndex(where: {
            if case .failed(let id, _) = $0.state { return id == clientMsgId }
            return false
        }) else { throw BackendError.unknownRequest }
        let item = state.inbox[index]
        #if DEBUG
        sessionRetries.append(clientMsgId)
        #endif
        state.inbox[index].state = .sending(clientMsgId: clientMsgId, since: now())
        publish()
        scheduleFinish(
            item.id, outcome: item.submissionAction == "cancel" ? .cancelled : .answered,
            submission: pendingSubmissions[item.id]
        )
    }

    public func discardSubmission(clientMsgId: String) async {
        for index in state.inbox.indices {
            switch state.inbox[index].state {
            case .failed(let id, _) where id == clientMsgId, .sending(let id, _) where id == clientMsgId:
                state.inbox[index].state = .pending
                state.inbox[index].submissionAction = nil
                pendingSubmissions[state.inbox[index].id] = nil
            default: break
            }
        }
        publish()
    }

    /// As the engine does it: only for a Mac that is offline, nothing is sent, and the request waits off the lists.
    public func removeRequestForNow(macId: String, requestId: String) async {
        guard state.macs.first(where: { $0.id == macId })?.link == .macOffline,
              let index = state.inbox.firstIndex(where: { $0.macId == macId && $0.requestId == requestId })
        else { return }
        removedForNow.append(state.inbox.remove(at: index))
        state.removedForNowIds = Set(removedForNow.map(\.id))
        refreshCounts()
        publish()
    }

    /// The Mac is back: what was removed for now returns, as it does when the engine takes the Mac's next snapshot
    /// (a request that was only waiting for the user comes with the dot of a new one).
    func bringBackRemovedRequests(of macId: String) {
        let back = removedForNow.filter { $0.macId == macId }
        guard !back.isEmpty else { return }
        removedForNow.removeAll { $0.macId == macId }
        for var item in back {
            if case .pending = item.state { item.unread = true }
            state.inbox.append(item)
        }
        state.inbox.sort { $0.summary.createdAt > $1.summary.createdAt }
        state.removedForNowIds = Set(removedForNow.map(\.id))
        refreshCounts()
    }

    public func upload(
        macId: String, requestId: String, source: UploadSource, progress: @escaping @Sendable (Double) -> Void
    ) async throws -> String {
        guard !unreachable.contains(macId) else { throw BackendError.macOffline }
        uploads.append(source)
        for step in 1...4 {
            await pause(0.12)
            progress(Double(step) / 4)
        }
        await beforeUploadReturns?()
        counter += 1
        return "mock-upload-\(counter)"
    }

    public func download(macId: String, asset: AssetRef, progress: @escaping @Sendable (Double) -> Void) async throws -> URL {
        // The file of a picture that has a preview is what a test may hold back, and make fail once (`MockBackend+Previews`).
        if asset.preview { await waitForOriginalGate() }
        for step in 1...3 {
            await pause(0.15)
            progress(Double(step) / 3)
        }
        if failingOriginals.remove(asset.assetId) != nil { throw BackendError.timedOut }
        let url = try mockFile(for: asset, preview: false)
        originalsOnPhone.insert(asset.assetId)
        return url
    }

    public func cachedAssetFile(for asset: AssetRef) async -> URL? {
        let original = mockFileURL(for: asset, preview: false)
        if FileManager.default.fileExists(atPath: original.path) { return original }
        guard asset.preview else { return nil }
        let preview = mockFileURL(for: asset, preview: true)
        return FileManager.default.fileExists(atPath: preview.path) ? preview : nil
    }

    private func mockFileURL(for asset: AssetRef, preview: Bool) -> URL {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent("ah-mock-assets", isDirectory: true)
        let name = preview ? asset.assetId + ".preview" : asset.assetId + "-" + asset.name
        return directory.appendingPathComponent(name)
    }

    func mockFile(for asset: AssetRef, preview: Bool) throws -> URL {
        let url = mockFileURL(for: asset, preview: preview)
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        let data = preview ? MockData.previewContents(of: asset) : MockData.contents(of: asset)
        try data.write(to: url)
        return url
    }

    // MARK: history

    public func history() async -> [HistoryEntry] { entries }

    public func titleTimelines() async -> [String: [SessionTitleChange]] { toldTitleTimelines }

    public func deleteHistory(id: String) async {
        entries.removeAll { $0.id == id }
        state.historyRevision += 1
        publish()
    }

    public func clearHistory() async {
        entries.removeAll()
        toldTitleTimelines.removeAll()
        state.historyRevision += 1
        publish()
    }

    public func updatePushToken(_ token: Data?) async {
        state.push = token == nil ? .noToken : .registered(expiresAt: now().addingTimeInterval(86_400 * 90))
        publish()
    }

    // MARK: demo controls

    /// Ends a request as if another phone had answered it: it leaves the inbox and the finish event
    /// names who did it. `submitAnswer` cannot model this, because the end of our own submission
    /// carries no name and makes the app move on to the next request.
    public func simulateFinishedElsewhere(requestId: String, macId: String = MockData.homeMacId, by: String = "Another phone") {
        simulateFinished(requestId: requestId, macId: macId, outcome: .answered, by: by)
    }

    /// Ends a request with any outcome a Mac reports for one that was not ours to answer: answered on another
    /// surface (`by` names it), cancelled by the Agent, timed out, or ended some other way.
    public func simulateFinished(requestId: String, macId: String = MockData.homeMacId, outcome: HistoryOutcome, by: String? = nil) {
        guard let item = state.inbox.first(where: { $0.macId == macId && $0.requestId == requestId }) else { return }
        let submission = pendingSubmissions[item.id]
        finish(item.id, outcome: outcome, submission: by == nil && outcome == .answered ? submission : nil, by: by)
    }

    /// Delivers a new request, as if the Agent on `macId` had just asked (from a session called
    /// `sessionTitle`, when given).
    public func simulateArrival(
        macId: String = MockData.homeMacId, sessionTitle: String? = nil, kind: String = "ask",
        eventBeforeState: Bool = false, observedAt: ContinuousClock.Instant = .now
    ) async {
        counter += 1
        let date = now()
        let id = "req-live-\(counter)"
        var view = RequestView(
            id: id, kind: "ask", createdAt: MockData.ms(date), agent: AgentRef(kind: "cursor", label: "Cursor"),
            project: ProjectRef(key: "proj-humaninloop", name: "HumanInLoop"), sessionTitle: sessionTitle,
            source: "cursor", contentHash: "h-" + id,
            ask: AskView(
                isMarkdown: true,
                message: MessageView(text: "测试已通过，需要我提交这些改动吗？", files: []),
                questions: [QuestionView(text: "下一步", options: [
                    OptionView(text: "提交并推送", recommended: true), OptionView(text: "只提交，不推送", recommended: false),
                ])],
                selectOnly: false, single: true
            )
        )
        if kind == "permission" || kind == "stop" {
            view = kind == "permission" ? MockData.permissionConfirm(now: date) : MockData.stopConfirm(now: date)
            view.id = id
            view.createdAt = MockData.ms(date)
            view.contentHash = "h-" + id
            view.sessionTitle = sessionTitle
        }
        let name = state.macs.first { $0.id == macId }?.name ?? "Device"
        state.inbox.insert(
            InboxItem(
                macId: macId, macName: name, requestId: id,
                summary: RequestSummary(
                    id: id, kind: view.kind, project: view.project, agent: view.agent, sessionTitle: sessionTitle,
                    createdAt: view.createdAt, preview: view.previewLine, contentHash: view.contentHash, size: 1_024
                ),
                view: view, receivedAt: date, unread: true, state: .pending
            ),
            at: 0
        )
        refreshCounts()
        let arrival = EngineEvent.requestArrived(macId: macId, requestId: id, observedAt: observedAt)
        let notify = state.foreground
        if eventBeforeState && notify {
            eventOut.yield(arrival)
            try? await Task.sleep(for: .milliseconds(40))
        }
        publish()
        if !eventBeforeState && notify { eventOut.yield(arrival) }
    }

    public func simulateNoteArrival() {
        let item = MockData.groupNote(number: 5, mode: .interject, minutesAgo: 0, text: "The timeout review is ready.", now: now())
        state.inbox.insert(item, at: 0)
        refreshCounts()
        publish()
        if state.foreground {
            eventOut.yield(.requestArrived(macId: item.macId, requestId: item.requestId, glowOnly: item.view?.isQuietNote == true))
        }
    }

    public func setUnreachable(_ macIds: Set<String>) {
        unreachable = macIds
        for id in macIds { interruptTaskOptions(id) }
        publish()
    }

    public func setFailNextSubmission(_ fail: Bool) {
        failNextSubmission = fail
    }

    /// Refuses the next submission for this inbox item, even if other cards are sent first.
    public func failSubmission(id: String, reason: String) {
        submissionRefusals[id] = reason
    }

    public func setTodoProjectCacheStore(_ store: LocalStore?) {
        todoProjectCacheStore = store
    }

    // MARK: helpers

    func pause(_ seconds: Double) async {
        let scaled = seconds * latency
        if scaled > 0 { try? await Task.sleep(for: .seconds(scaled)) }
    }

    func refreshCounts() {
        for index in state.macs.indices {
            state.macs[index].pendingCount = state.inbox.filter { $0.macId == state.macs[index].id }.count
        }
    }

    func publish() {
        stateOut.yield(state)
    }
}
