import Foundation
import AHProtocol
import AHStore

/// Streams a background command lease waits for before considering a Mac ready.
public struct BackgroundReadiness: OptionSet, Sendable, Hashable {
    public let rawValue: Int
    public init(rawValue: Int) { self.rawValue = rawValue }

    /// `mac.sync == .synced` (inbox snapshot received).
    public static let inbox = BackgroundReadiness(rawValue: 1 << 0)
    /// `agents.snapshot` received for the current session.
    public static let agents = BackgroundReadiness(rawValue: 1 << 1)
    /// `away.state` received for the current session (or Mac does not advertise `caps.away`).
    public static let away = BackgroundReadiness(rawValue: 1 << 2)
    /// `mac.sync == .synced` (ready for `todo.*` requests).
    public static let todos = BackgroundReadiness(rawValue: 1 << 3)
}

/// Snapshot captured after waiting on a background command lease.
public struct BackgroundLeaseSnapshot: Sendable, Equatable {
    public var state: EngineState
    /// Targeted Mac IDs that reached the requested readiness within the timeout.
    public var readyMacIds: Set<String>
    /// Targeted Mac IDs that were unreachable or did not become ready before timeout.
    public var unreachableMacIds: Set<String>
    /// Whether waiting stopped due to timeout rather than every targeted Mac settling.
    public var timedOut: Bool

    public init(
        state: EngineState, readyMacIds: Set<String>, unreachableMacIds: Set<String>, timedOut: Bool
    ) {
        self.state = state
        self.readyMacIds = readyMacIds
        self.unreachableMacIds = unreachableMacIds
        self.timedOut = timedOut
    }
}

/// What the UI layer needs from the world behind the phone: the real session engine
/// (`PhoneEngine`) or the in-memory mock (`AHMock`). Everything is `async`; results flow back as
/// `EngineState` snapshots and `EngineEvent`s.
public protocol RemoteBackend: AnyObject, Sendable {
    /// Conflated snapshots: a slow consumer only ever sees the latest one.
    var states: AsyncStream<EngineState> { get }
    var events: AsyncStream<EngineEvent> { get }

    /// Loads persisted data and publishes the first state.
    func start() async
    /// Returns the backend's current snapshot immediately without waiting on the async state stream.
    func currentState() async -> EngineState
    /// Acquires a ref-counted background command lease (`macIds == nil` targets all paired devices)
    /// without ever publishing foreground presence (`fg: 1`). Must be paired with `releaseBackgroundLease`.
    func acquireBackgroundLease(macIds: Set<String>?) async -> UUID
    /// Waits up to `timeout` seconds for targeted devices (`macIds == nil` means all paired) to reach
    /// `readiness` or settle as unreachable.
    func waitForReadiness(
        macIds: Set<String>?, readiness: BackgroundReadiness, timeout: TimeInterval
    ) async -> BackgroundLeaseSnapshot
    /// Releases a background command lease previously returned by `acquireBackgroundLease`.
    func releaseBackgroundLease(_ token: UUID) async
    /// `true` connects to the broker; `false` says goodbye and disconnects after any active file exports finish.
    func setForeground(_ foreground: Bool) async
    /// The app is on screen but not receiving events (Control Center, the notification center, the app
    /// switcher, a system alert): not a departure. The connection stays for a grace period and only a
    /// stay that outlasts it says goodbye, as `setForeground(false)` does at once. `setForeground(true)`
    /// in the meantime keeps the connection.
    func setInactive() async
    /// Pull to refresh: reconnects when the link is down and asks every reachable Mac for an
    /// authoritative inbox snapshot (or, for a Mac whose handshake never finished, starts it over).
    func refresh() async
    /// A notification about a request this phone does not hold reached the open app. A Mac pushes
    /// only when it got no acknowledgement for the request it sent live, so the link or the session
    /// to that Mac is not what both sides think it is. Probes the broker connection (a dead one is
    /// replaced at once), then starts the Mac's handshake over or asks for its inbox again.
    func checkLink(macId: String) async

    /// The name the Macs show for this phone (used by pairings made and sessions opened from now on).
    func setDeviceName(_ name: String) async
    /// The icon reported to Macs for this phone/iPad (canonical kebab-case value, or `nil` for auto-detected).
    func setDeviceIcon(_ icon: String?) async

    // pairing
    func startPairing(code: String) async
    func cancelPairing() async
    /// Dismisses a finished (done or failed) pairing from the state.
    func finishPairing() async
    func unpair(macId: String) async
    func renameMac(macId: String, alias: String?) async
    func setMacIcon(macId: String, icon: String?) async
    /// Removes every pairing and the broker account (the phone is as after a fresh install).
    func forgetAll() async

    func openLocalPreview(macId: String, broker: Bool) async throws -> LocalPreviewChannel

    // requests
    /// The current state of one request, including changes still in the snapshot stream.
    func requestState(id: String) async -> RequestState?
    /// The request was opened in the UI: clears the unread flag and tells the Mac. For a note, also refreshes its reply mode.
    func markSeen(macId: String, requestId: String) async
    /// Hints that a specific request should be fetched first when an inbox snapshot arrives.
    func prioritizeRequest(macId: String, requestId: String) async
    /// Wakes reconnect backoff or probes a connected link when the system network path changes.
    func handleNetworkPathChanged(satisfied: Bool, interfaceFingerprint: String) async
    func submitNoteAckBatch(macId: String, requestIds: [String]) async throws -> String
    /// Sends an answer and returns its client message id. Throws `.macOffline` when the Mac cannot
    /// be reached (nothing is queued for later). `todoIds` are the project todos picked with the answer;
    /// `directive` is the one-shot instruction (away mode on, stop using AskHuman) the user attached;
    /// `annotations` are the notes written on passages of the message, in reading order.
    func submitAnswer(
        macId: String, requestId: String, action: String, answers: [AnswerItem], todoIds: [String],
        directive: AnswerDirective?, annotations: [AnnotationItem],
        attachmentAnnotations: [AttachmentAnnotationGroup], wake: Bool
    ) async throws -> String
    func submitConfirm(macId: String, requestId: String, wireIndex: Int?, dismiss: Bool, input: String?) async throws -> String
    /// Sends a failed submission again under the same client message id.
    func retrySubmission(clientMsgId: String) async throws
    /// Forgets a failed submission and makes the request answerable again.
    func discardSubmission(clientMsgId: String) async
    /// Takes a request off the lists of the phone until its Mac is back (docs/specs/ios-offline-remove.md). Nothing is
    /// sent: the Agent keeps waiting, the draft stays, and the Mac's next inbox snapshot brings the request back if it
    /// still waits. Does nothing unless the Mac is offline.
    func removeRequestForNow(macId: String, requestId: String) async
    /// Uploads a reply attachment; returns the upload id to put into the answer.
    func upload(macId: String, requestId: String, source: UploadSource, progress: @escaping @Sendable (Double) -> Void) async throws -> String
    /// The original or preview already on this phone, without requesting anything from the Mac.
    func cachedAssetFile(for asset: AssetRef) async -> URL?
    /// Downloads an attachment of a request into the cache. Always the file itself.
    func download(macId: String, asset: AssetRef, progress: @escaping @Sendable (Double) -> Void) async throws -> URL
    /// Resolve a single relative link on the originating Mac after a tap in a Markdown attachment.
    func attachmentLink(macId: String, assetId: String, refKey: String, image: Bool) async throws -> AssetRef
    /// What an image viewer shows of an attachment: the downscaled preview when the Mac offers one for it and the file is
    /// not on the phone yet, the file itself otherwise (docs/specs/ios-attachment-traffic.md §7.1). Sharing, saving and
    /// dragging never use this: they go through `download` and `downloadForExport`.
    func downloadForViewing(macId: String, asset: AssetRef, progress: @escaping @Sendable (Double) -> Void) async throws -> ViewableAsset
    /// Delivers a file requested by another app, including while this app is in the background.
    func downloadForExport(macId: String, asset: AssetRef, progress: @escaping @Sendable (Double) -> Void) async throws -> URL

    // agents
    /// Follows an Agent (the Mac tells the phone the first time it finishes or fails, and then drops the
    /// follow); at most `Wire.maxFollow` per Mac. Throws `.rejected("limit")` when the list is full. The
    /// app does not use it for a button any more: the Macs follow the tasks the phone starts.
    func setFollow(macId: String, agentKey: String, on: Bool) async throws
    /// Opens or closes the live frames of one Agent. A watch the user keeps open is asked for again
    /// after a reconnect.
    func watch(macId: String, agentKey: String, open: Bool) async
    /// Sends a message when the Mac allows it (also while idle for Desktop). `clientMsgId` makes a retry idempotent
    /// (pass the same one again). Throws `.rejected(reason)` when the Mac refused it.
    func sendInterject(
        macId: String, agentKey: String, text: String, files: [UploadSource], clientMsgId: String?,
        progress: @escaping @Sendable (Double) -> Void
    ) async throws -> InterjectOutcome
    /// Withdraws the messages still waiting for an Agent; returns how many are left.
    func clearInterject(macId: String, agentKey: String) async throws -> Int
    /// The messages still waiting for an Agent, with their text (to take them back into the editor).
    func queryInterject(macId: String, agentKey: String, editable: Bool, take: Bool, clientMsgId: String?) async throws -> InterjectInfo

    // tasks
    /// Asks a Mac for the workspaces and Agents a new task may use (answer lands in the state).
    func loadTaskOptions(macId: String, forceReload: Bool, agentKind: String?) async
    func loadTaskSkills(macId: String, workspaceId: String, agentKind: String, forceReload: Bool) async
    func loadTaskTodos(macId: String, workspaceId: String) async
    /// Sends a new task; returns its id (the progress is in `EngineState.tasks`).
    func createTask(macId: String, draft: TaskDraft, progress: @escaping @Sendable (Double) -> Void) async throws -> String
    /// Sends a task whose outcome is unknown again, under the same id.
    func retryTask(id: String) async throws
    func dismissTask(id: String) async
    /// Makes this phone the one that receives the Mac's questions now.
    func takeSlot(macId: String) async throws

    // away mode
    /// Turns the Mac's global away switch on (with a note the Agents see) or off. The new state comes back as
    /// `MacState.away`. Throws `.macOffline` when the Mac cannot be reached.
    func setAway(macId: String, on: Bool, note: String?, muteAll: Bool?) async throws
    /// Sends a global away/mode change and confirms persistence via `Resync("away")` so background (`fg == 0`)
    /// and no-op calls receive authoritative confirmation from deployed Macs.
    func setAwayConfirmed(macId: String, on: Bool, note: String?, muteAll: Bool?, timeout: TimeInterval) async throws -> AwayState
    /// Sets or clears what one Agent session does on its own (`sessionId` is the Agent's own id).
    func setSessionAway(macId: String, sessionId: String, setting: AwaySessionSetting, note: String?) async throws
    /// Sends a per-session away override and confirms persistence via `Resync("away")`.
    func setSessionAwayConfirmed(
        macId: String, sessionId: String, setting: AwaySessionSetting, note: String?, timeout: TimeInterval
    ) async throws -> AwayState

    // session marks and titles
    /// Puts a mark on a session of a Mac, or takes it off (`mark == nil`); the Mac that owns the session is the one that
    /// writes it. Returns the mark as the Mac stored it (`nil` when it was taken off); the new table follows as
    /// `EngineState.marks`. Throws `.macOffline`, `.rejected("unsupported")` for a Mac that does not announce
    /// `Caps.sessionMarks`, `.rejected(reason)` with the Mac's own words when it refused, and `.timedOut`.
    func editSessionMark(macId: String, agentKey: String, mark: MarkView?) async throws -> MarkView?
    /// Gives a session of a Mac the title the person typed: the title is pinned, so the Agent's own naming stops. Returns
    /// the title as the Mac stored it and how far each layer got. Throws like `editSessionMark`.
    func editSessionTitle(macId: String, agentKey: String, title: String) async throws -> SessionTitleView

    // todos
    /// The projects a Mac lists for its todos (`mode`, sync facts, rows).
    func todoProjects(macId: String) async throws -> TodoProjects
    /// The todos of one project.
    func todoList(macId: String, projectId: String) async throws -> ProjectTodos
    /// Applies a write. A refusal comes back as an acknowledgement (with the project's current list); only
    /// the lack of an answer throws, and then the same `operation` can be sent again safely.
    func todoApply(macId: String, operation: TodoOperation) async throws -> TodoAck
    /// One todo by its id alone, with its thread: what a link in a message names (docs/specs/todo-collaboration.md 6.3).
    /// A todo the Mac does not have is an answer (`found == false`). Throws `.macOffline`, `.timedOut`, and
    /// `.rejected("unsupported")` for a Mac that does not announce `Caps.messageRefs`.
    func todoDetail(macId: String, todoId: String) async throws -> TodoDetail
    /// Subscribes to (or leaves) the Mac's `todo.changed` nudges; the wish survives reconnects.
    func todoWatch(macId: String, on: Bool) async

    // session history
    /// One page of the earlier exchanges of an Agent session, newest first, older than the cursor
    /// `(beforeMs, beforeId)` (docs/specs/ios-session-history.md). Throws `.macOffline` when the Mac cannot be
    /// reached, `.rejected("unsupported")` when it predates the feature and `.timedOut` when it does not answer.
    /// An unknown session is not an error: the page is empty and `more` is false.
    func sessionHistory(macId: String, agentKey: String, beforeMs: Int64, beforeId: String?, limit: Int) async throws -> SessionHistory
    /// One exchange of the Mac's history by its id (the id of the request it answered), with its pictures
    /// (docs/specs/ios-history-pictures.md HP9); `nil` when the Mac has no such record. Throws `.macOffline`,
    /// `.rejected("unsupported")` for a Mac that does not describe pictures, and `.timedOut`.
    func sessionExchange(macId: String, id: String) async throws -> SessionExchange?

    // history
    func history() async -> [HistoryEntry]
    /// The titles the sessions have had, as the Macs said them on the pages of session history the phone asked for
    /// (docs/specs/session-title-sync.md §7.5), by `LocalStore.titleTimelineKey`. Kept with the history: clearing it
    /// clears them.
    func titleTimelines() async -> [String: [SessionTitleChange]]
    func deleteHistory(id: String) async
    func clearHistory() async

    // push
    func updatePushToken(_ token: Data?) async

    // traffic
    /// Asks the Macs that keep the usage ledger for their records now: the usage page is on screen, and what it shows
    /// should be as new as they can say (docs/specs/ios-traffic.md). The answers land in `EngineState.brokerTraffic`.
    func refreshTraffic() async
}

public extension RemoteBackend {
    func acquireBackgroundLease(macIds: Set<String>?) async -> UUID { UUID() }

    func waitForReadiness(
        macIds: Set<String>?, readiness: BackgroundReadiness, timeout: TimeInterval
    ) async -> BackgroundLeaseSnapshot {
        let state = await currentState()
        let targets = macIds.map { Set($0).intersection(state.macs.map(\.id)) } ?? Set(state.macs.map(\.id))
        let ready = Set(state.macs.filter { targets.contains($0.id) && $0.link == .online }.map(\.id))
        return BackgroundLeaseSnapshot(
            state: state, readyMacIds: ready, unreachableMacIds: targets.subtracting(ready), timedOut: false
        )
    }

    func releaseBackgroundLease(_ token: UUID) async {}

    func withBackgroundLease<T: Sendable>(
        macIds: Set<String>? = nil,
        readiness: BackgroundReadiness = .inbox,
        timeout: TimeInterval = 13,
        _ body: (BackgroundLeaseSnapshot) async throws -> T
    ) async throws -> T {
        await start()
        let token = await acquireBackgroundLease(macIds: macIds)
        do {
            let snapshot = await waitForReadiness(macIds: macIds, readiness: readiness, timeout: timeout)
            let result = try await body(snapshot)
            await releaseBackgroundLease(token)
            return result
        } catch {
            await releaseBackgroundLease(token)
            throw error
        }
    }

    func setAwayConfirmed(
        macId: String, on: Bool, note: String?, muteAll: Bool? = nil, timeout: TimeInterval = 8
    ) async throws -> AwayState {
        try await setAway(macId: macId, on: on, note: note, muteAll: muteAll)
        return await currentState().macs.first { $0.id == macId }?.away ?? AwayState(rev: 0)
    }

    func setSessionAwayConfirmed(
        macId: String, sessionId: String, setting: AwaySessionSetting, note: String?, timeout: TimeInterval = 8
    ) async throws -> AwayState {
        try await setSessionAway(macId: macId, sessionId: sessionId, setting: setting, note: note)
        return await currentState().macs.first { $0.id == macId }?.away ?? AwayState(rev: 0)
    }

    func queryInterject(macId: String, agentKey: String, editable: Bool = false, take: Bool = false, clientMsgId: String? = nil) async throws -> InterjectInfo {
        try await queryInterject(macId: macId, agentKey: agentKey, editable: editable, take: take, clientMsgId: clientMsgId)
    }

    func loadTaskOptions(macId: String, forceReload: Bool = false, agentKind: String? = nil) async {
        await loadTaskOptions(macId: macId, forceReload: forceReload, agentKind: agentKind)
    }

    func openLocalPreview(macId: String, broker: Bool) async throws -> LocalPreviewChannel {
        throw LocalPreviewError.unsupported
    }

    func prioritizeRequest(macId: String, requestId: String) async {}

    /// A backend that does not edit sessions (the Macs it talks to predate marks).
    func editSessionMark(macId: String, agentKey: String, mark: MarkView?) async throws -> MarkView? {
        throw BackendError.rejected("unsupported")
    }

    func editSessionTitle(macId: String, agentKey: String, title: String) async throws -> SessionTitleView {
        throw BackendError.rejected("unsupported")
    }

    /// A backend that does not serve single todos (the Macs it talks to predate the link to a todo).
    func todoDetail(macId: String, todoId: String) async throws -> TodoDetail {
        throw BackendError.rejected("unsupported")
    }

    func attachmentLink(macId: String, assetId: String, refKey: String, image: Bool) async throws -> AssetRef {
        throw BackendError.rejected("unsupported")
    }

    func cachedAssetFile(for asset: AssetRef) async -> URL? { nil }

    func downloadForExport(macId: String, asset: AssetRef, progress: @escaping @Sendable (Double) -> Void) async throws -> URL {
        try await download(macId: macId, asset: asset, progress: progress)
    }

    func downloadForViewing(macId: String, asset: AssetRef, progress: @escaping @Sendable (Double) -> Void) async throws -> ViewableAsset {
        ViewableAsset(url: try await download(macId: macId, asset: asset, progress: progress), isPreview: false)
    }

    func createTask(macId: String, draft: TaskDraft) async throws -> String {
        try await createTask(macId: macId, draft: draft, progress: { _ in })
    }
}

extension RemoteBackend {
    /// An answer with wake flag and no attachment annotations.
    public func submitAnswer(
        macId: String, requestId: String, action: String, answers: [AnswerItem], todoIds: [String],
        directive: AnswerDirective?, annotations: [AnnotationItem], wake: Bool
    ) async throws -> String {
        try await submitAnswer(
            macId: macId, requestId: requestId, action: action, answers: answers, todoIds: todoIds,
            directive: directive, annotations: annotations, attachmentAnnotations: [], wake: wake
        )
    }

    /// An answer that does not ask to start a new Agent turn.
    public func submitAnswer(
        macId: String, requestId: String, action: String, answers: [AnswerItem], todoIds: [String],
        directive: AnswerDirective?, annotations: [AnnotationItem]
    ) async throws -> String {
        try await submitAnswer(
            macId: macId, requestId: requestId, action: action, answers: answers, todoIds: todoIds,
            directive: directive, annotations: annotations, attachmentAnnotations: [], wake: false
        )
    }

    public func handleNetworkPathChanged(satisfied: Bool, interfaceFingerprint: String) async {}

    /// An answer that picks no todos and carries no directive or notes.
    public func submitAnswer(macId: String, requestId: String, action: String, answers: [AnswerItem]) async throws -> String {
        try await submitAnswer(
            macId: macId, requestId: requestId, action: action, answers: answers, todoIds: [], directive: nil, annotations: []
        )
    }

    /// An answer with todos and no directive or notes.
    public func submitAnswer(
        macId: String, requestId: String, action: String, answers: [AnswerItem], todoIds: [String]
    ) async throws -> String {
        try await submitAnswer(
            macId: macId, requestId: requestId, action: action, answers: answers, todoIds: todoIds, directive: nil,
            annotations: []
        )
    }

    /// An answer with todos and a directive, and no notes.
    public func submitAnswer(
        macId: String, requestId: String, action: String, answers: [AnswerItem], todoIds: [String],
        directive: AnswerDirective?
    ) async throws -> String {
        try await submitAnswer(
            macId: macId, requestId: requestId, action: action, answers: answers, todoIds: todoIds, directive: directive,
            annotations: []
        )
    }
}
