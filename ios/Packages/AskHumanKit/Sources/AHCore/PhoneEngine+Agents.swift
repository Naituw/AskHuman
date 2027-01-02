import Foundation
import AHProtocol
import AHStore

// Agents (plan §4.4 – §4.6): the per-phone list with its deltas, Follow, live Watch frames and
// interjections. Like the inbox, the list is a stream of one snapshot and ordered deltas for the
// epoch the handshake named; a gap asks the Mac for a fresh snapshot.

/// Replies of one conversation with a Mac, queued until the sender asks for them.
struct ReplyMailbox<Reply: Sendable> {
    var owner: String
    var replies: [Reply] = []
    var waiter: CheckedContinuation<Reply, Error>?

    init(owner: String) { self.owner = owner }

    /// Hands the reply to the task that waits, or keeps it for the one that will.
    mutating func deliver(_ reply: Reply) {
        if let waiter {
            self.waiter = nil
            waiter.resume(returning: reply)
        } else {
            replies.append(reply)
        }
    }

    mutating func popReply() -> Reply? {
        replies.isEmpty ? nil : replies.removeFirst()
    }

    /// Wakes the waiting task with an error; does nothing when nobody waits.
    mutating func fail(_ error: Error) {
        guard let waiter else { return }
        self.waiter = nil
        waiter.resume(throwing: error)
    }
}

/// What the engine knows of how an open live view is doing, to notice one that has gone quiet while its Agent has not.
struct WatchHealth: Sendable {
    /// When the view was asked for (again): its first frame is due soon after.
    var openedAt: Date
    var lastFrameAt: Date?
    /// The last time the Agent list changed in a way a frame shows (state, title, steps), until a frame comes.
    var changedAt: Date?
    /// When the view was last asked for again by the watchdog, or because of a frame that could not be read.
    var askedAt: Date?
    /// The watchdog asked, and the Mac's answer has not come: what the view showed meanwhile, to tell whether it was news.
    var asking = false
    var shownWhenAsked: WatchFrameData?

    init(openedAt: Date) { self.openedAt = openedAt }
}

extension PhoneEngine {
    /// How often the open live views are looked at.
    static let watchdogInterval: TimeInterval = 5
    /// A view that was asked for and has had no frame after this long is asked for again.
    static let firstFrameWait: TimeInterval = 5
    /// A view whose Agent changed this long ago without a frame since is asked for again.
    static let silentFrameWait: TimeInterval = 20
    /// The watchdog asks for the same view again at most this often.
    static let watchdogSpacing: TimeInterval = 60
    /// A frame that refers to words the phone does not hold asks for them at most this often.
    static let repairSpacing: TimeInterval = 5

    /// How long an interjection waits for the Mac's acknowledgement.
    static let interjectAckTimeout: TimeInterval = 20
    /// Revalidate cached upload IDs before the Mac gateway's 30-minute idle prune window.
    static let interjectUploadCacheTTL: TimeInterval = 25 * 60
    /// How long a query or clear waits for the Mac's `interject.state`.
    static let interjectStateTimeout: TimeInterval = 8

    // MARK: list

    func onAgentsSnapshot(_ macId: String, _ snapshot: AgentsSnapshot) async {
        guard var mac = macs[macId], snapshot.epoch == mac.epoch else { return }
        if let last = mac.agentsRev, snapshot.rev < last { return }
        mac.agents = Dictionary(snapshot.agents.map { ($0.key, $0) }, uniquingKeysWith: { _, last in last })
        mac.agentsRev = snapshot.rev
        macs[macId] = mac
        await reopenWatches(macId)
    }

    func onAgentsDelta(_ macId: String, _ delta: AgentsDelta) async {
        guard var mac = macs[macId], mac.epoch != nil else { return }
        guard let last = mac.agentsRev else {
            await requestResync(macId, stream: "agents")
            return
        }
        if delta.rev <= last { return }
        if delta.rev != last + 1 {
            await requestResync(macId, stream: "agents")
            return
        }
        mac.agentsRev = delta.rev
        for key in delta.remove { mac.agents[key] = nil }
        var revivedWatchKeys: [String] = []
        for view in delta.upsert {
            let id = AgentItem.key(macId, view.key)
            if wantedWatches.contains(id), Self.changesTheFrame(from: mac.agents[view.key], to: view) {
                watchHealth[id]?.changedAt = clock.now()
            }
            if view.state != "ended", wantedWatches.contains(id), watches[id]?.closed == "ended" {
                revivedWatchKeys.append(view.key)
            }
            mac.agents[view.key] = view
        }
        macs[macId] = mac
        if !revivedWatchKeys.isEmpty {
            await reopenRevivedWatches(macId, agentKeys: revivedWatchKeys)
        }
    }

    /// Whether the change of an Agent in the list is one a live view shows too, so that a frame is due after it.
    static func changesTheFrame(from old: AgentView?, to new: AgentView) -> Bool {
        guard let old else { return false }
        return old.state != new.state || old.title != new.title || old.turnSteps != new.turnSteps || old.currentTool != new.currentTool
    }

    /// Orders the list: questions first, then running, idle and finished sessions; the most
    /// recent activity first within each.
    static func agentOrder(_ a: AgentItem, _ b: AgentItem) -> Bool {
        func rank(_ state: String) -> Int {
            switch state {
            case "waiting": return 0
            case "working": return 1
            case "idle": return 2
            default: return 3
            }
        }
        let (ra, rb) = (rank(a.effectiveBucket), rank(b.effectiveBucket))
        if ra != rb { return ra < rb }
        if a.view.lastActivityAt != b.view.lastActivityAt { return a.view.lastActivityAt > b.view.lastActivityAt }
        return a.id < b.id
    }

    func agentItems() -> [AgentItem] {
        var items: [AgentItem] = []
        for mac in macs.values where mac.sync == .synced {
            for var view in mac.agents.values {
                // The Mac's own Follow list is the truth once it was sent (the flag in the list can lag).
                if mac.followRev != nil { view.followed = mac.follow.contains(view.key) }
                items.append(AgentItem(macId: mac.record.macId, macName: mac.record.displayName, view: view))
            }
        }
        return items.sorted(by: Self.agentOrder)
    }

    // MARK: follow

    func onFollowState(_ macId: String, _ state: FollowState) {
        guard var mac = macs[macId], mac.epoch != nil else { return }
        if let last = mac.followRev, state.rev < last { return }
        mac.followRev = state.rev
        mac.follow = Set(state.keys)
        macs[macId] = mac
        var meta = store.meta(macId: macId)
        meta.follow = state.keys
        store.saveMeta(meta, macId: macId)
        if state.error != nil, let key = followRequests.removeValue(forKey: macId) {
            emit(.followRefused(macId: macId, agentKey: key))
        } else {
            followRequests[macId] = nil
        }
    }

    func onFollowEvent(_ macId: String, _ event: FollowEvent) {
        emit(.followEvent(macId: macId, event: event))
    }

    public func setFollow(macId: String, agentKey: String, on: Bool) async throws {
        guard var mac = macs[macId], mac.sync == .synced else { throw BackendError.macOffline }
        if on, !mac.follow.contains(agentKey), mac.follow.count >= Wire.maxFollow { throw BackendError.rejected("limit") }
        // Show the change at once; the Mac's `follow.state` has the last word.
        if on { mac.follow.insert(agentKey) } else { mac.follow.remove(agentKey) }
        if mac.followRev == nil { mac.followRev = 0 }
        macs[macId] = mac
        followRequests[macId] = on ? agentKey : nil
        publish()
        let sent = await send(FollowSet(clientMsgId: Bytes.newMsgId(), agentKey: agentKey, on: on), to: macId)
        if !sent { throw BackendError.macOffline }
    }

    // MARK: watch

    func onWatchFrame(_ macId: String, _ message: WatchFrame) async {
        let id = AgentItem.key(macId, message.agentKey)
        guard foreground, wantedWatches.contains(id) else {
            // Frames nobody asks for any more (the screen is gone): stop them.
            await send(WatchClose(agentKey: message.agentKey), to: macId)
            return
        }
        if let current = watches[id], message.seq <= current.seq, current.closed == nil { return }
        var data = WatchFrameData(json: message.frame)
        var held = watches[id]?.latestHeld
        var missing = false
        if let reference = data?.latestReference {
            // A lean frame: its words are the ones that came with an earlier frame.
            data?.latestReference = nil
            if let words = held, words.kind == reference.kind, words.revision == reference.revision {
                data?.latestText = words
            } else {
                data?.latestText = nil
                missing = true
            }
        } else if let words = data?.latestText {
            held = words
        }
        var state = WatchState(
            macId: macId, agentKey: message.agentKey, seq: message.seq, frame: data, closed: nil, receivedAt: clock.now()
        )
        state.latestHeld = held
        watches[id] = state
        noteFrame(of: id, data)
        if missing {
            // The frame that carried these words did not arrive. The rest of this one is shown, and the words are asked for.
            await askForTheViewAgain(id, because: "a frame refers to words the phone does not hold", spacing: Self.repairSpacing)
        }
    }

    func onWatchClosed(_ macId: String, _ message: WatchClosed) {
        let id = AgentItem.key(macId, message.agentKey)
        guard wantedWatches.contains(id) else { return }
        var state = watches[id] ?? WatchState(macId: macId, agentKey: message.agentKey, receivedAt: clock.now())
        state.closed = message.reason
        state.receivedAt = clock.now()
        watches[id] = state
    }

    /// Asks the Mac for the frames of every watch the user still has open (after a reconnect the
    /// Mac knows none of them).
    func reopenWatches(_ macId: String) async {
        guard foreground else { return }
        let mac = macs[macId]
        var reopened = false
        for id in wantedWatches.sorted() where id.hasPrefix(macId + "|") {
            let agentKey = String(id.dropFirst(macId.count + 1))
            if let closed = watches[id]?.closed {
                // Only reopen a watch closed with `"ended"` once the session has revived; never reopen `"limit"` or `"notFound"`.
                guard closed == "ended", let view = mac?.agents[agentKey], view.state != "ended" else { continue }
                watches[id]?.closed = nil
                watches[id]?.latestHeld = nil
                watches[id]?.frame = nil
            }
            // A Mac that restarted numbers its frames from 1 again: they are not old frames to be dropped, and without this
            // the page would stay as it was until the user left it and came back.
            watches[id]?.seq = 0
            watchHealth[id] = WatchHealth(openedAt: clock.now())
            reopened = true
            await send(WatchOpen(agentKey: agentKey), to: macId)
        }
        if reopened { armWatchdog() }
    }

    /// Reopens watches previously closed with `"ended"` when a session revives via `agents.delta`.
    func reopenRevivedWatches(_ macId: String, agentKeys: [String]) async {
        guard foreground, let mac = macs[macId], mac.sync == .synced else { return }
        var reopened = false
        for agentKey in agentKeys {
            let id = AgentItem.key(macId, agentKey)
            guard wantedWatches.contains(id), watches[id]?.closed == "ended",
                  let view = mac.agents[agentKey], view.state != "ended"
            else { continue }
            watches[id]?.seq = 0
            watches[id]?.closed = nil
            watches[id]?.latestHeld = nil
            watches[id]?.frame = nil
            watchHealth[id] = WatchHealth(openedAt: clock.now())
            reopened = true
            await send(WatchOpen(agentKey: agentKey), to: macId)
        }
        if reopened { armWatchdog() }
    }

    func suspendWatches() async {
        for macId in macs.keys where macs[macId]?.sync == .synced {
            for id in wantedWatches where id.hasPrefix(macId + "|") {
                await send(WatchClose(agentKey: String(id.dropFirst(macId.count + 1))), to: macId)
            }
        }
        watches = [:]
        watchHealth = [:]
        cancelTimer("watchdog")
    }

    public func watch(macId: String, agentKey: String, open: Bool) async {
        let id = AgentItem.key(macId, agentKey)
        if open {
            wantedWatches.insert(id)
            watchHealth[id] = WatchHealth(openedAt: clock.now())
            if macs[macId]?.sync == .synced { await send(WatchOpen(agentKey: agentKey), to: macId) }
            armWatchdog()
        } else {
            wantedWatches.remove(id)
            watches[id] = nil
            watchHealth[id] = nil
            if macs[macId]?.sync == .synced { await send(WatchClose(agentKey: agentKey), to: macId) }
        }
        publish()
    }

    // MARK: the watchdog of the live views

    /// A live view that shows nothing, or that shows an Agent that has stopped moving while the list says it works, is a
    /// stream that broke somewhere unseen (a frame lost on the way, a Mac that forgot the view). Leaving the page and coming
    /// back repairs it, because it asks the Mac for the view again; the watchdog does that by itself, once a minute at most
    /// for a view, and writes down that it did (`Diagnostics`, category `live`) and whether the answer was news.
    func armWatchdog() {
        guard foreground, !wantedWatches.isEmpty, timers["watchdog"] == nil else { return }
        after("watchdog", Self.watchdogInterval) { engine in await engine.checkWatches() }
    }

    func checkWatches() async {
        defer { armWatchdog() }
        guard foreground else { return }
        let now = clock.now()
        for id in wantedWatches.sorted() {
            guard let health = watchHealth[id], watches[id]?.closed == nil else { continue }
            if let askedAt = health.askedAt, now.timeIntervalSince(askedAt) < Self.watchdogSpacing { continue }
            let reason: String
            if health.lastFrameAt != nil {
                // `changedAt` only stays set while no frame has come since the change.
                guard let changedAt = health.changedAt, now.timeIntervalSince(changedAt) >= Self.silentFrameWait else { continue }
                reason = "the Agent changed \(Int(now.timeIntervalSince(changedAt))) s ago and no frame came"
            } else {
                guard now.timeIntervalSince(health.openedAt) >= Self.firstFrameWait else { continue }
                reason = "no first frame \(Int(now.timeIntervalSince(health.openedAt))) s after the view was asked for"
            }
            await askForTheViewAgain(id, because: reason, spacing: Self.watchdogSpacing)
        }
    }

    /// Sends `watch.open` again for a wanted view: the Mac answers with a whole frame, words included.
    func askForTheViewAgain(_ id: String, because reason: String, spacing: TimeInterval) async {
        guard foreground, wantedWatches.contains(id), var health = watchHealth[id],
              let split = id.firstIndex(of: "|") else { return }
        let macId = String(id[..<split])
        guard macs[macId]?.sync == .synced else { return }
        let now = clock.now()
        if let askedAt = health.askedAt, now.timeIntervalSince(askedAt) < spacing { return }
        health.askedAt = now
        health.openedAt = now
        health.asking = true
        health.shownWhenAsked = watches[id]?.frame
        watchHealth[id] = health
        Diagnostics.note("live", "a live view is asked for again: \(reason)")
        await send(WatchOpen(agentKey: String(id[id.index(after: split)...])), to: macId)
    }

    /// A frame came for a view: it is alive, and a question the watchdog asked is answered.
    func noteFrame(of id: String, _ data: WatchFrameData?) {
        guard var health = watchHealth[id] else { return }
        health.lastFrameAt = clock.now()
        health.changedAt = nil
        if health.asking {
            health.asking = false
            let verdict = Self.isNews(data, after: health.shownWhenAsked) ? "news" : "nothing new"
            Diagnostics.note("live", "the answer to the question had \(verdict)")
            health.shownWhenAsked = nil
        }
        watchHealth[id] = health
    }

    /// Whether a frame says anything the view did not show: the clocks in it do not count.
    static func isNews(_ frame: WatchFrameData?, after shown: WatchFrameData?) -> Bool {
        guard var fresh = frame, var old = shown else { return frame != nil || shown != nil }
        fresh.at = nil
        fresh.activeElapsedSecs = nil
        old.at = nil
        old.activeElapsedSecs = nil
        return fresh != old
    }

    // MARK: interjections

    func onInterjectAck(_ macId: String, _ ack: InterjectAck) {
        guard interjectBoxes[ack.clientMsgId]?.owner == macId else { return }
        interjectBoxes[ack.clientMsgId]?.deliver(ack)
    }

    @discardableResult
    func onInterjectState(_ macId: String, _ state: InterjectState) -> EventPublication {
        let id: String
        if let echoed = state.clientMsgId {
            id = echoed
        } else {
            // An untagged reply cannot disambiguate overlapping requests.
            guard let ids = interjectStateBoxes[AgentItem.key(macId, state.agentKey)],
                  ids.count == 1, let only = ids.first else { return .normal }
            id = only
        }
        guard interjectStateByIdBoxes[id]?.owner == macId else { return .normal }
        defer { interjectStateByIdBoxes[id]?.deliver(state) }

        // The queue reply can arrive without a corresponding agents.delta.
        guard let cached = macs[macId]?.agents[state.agentKey] else { return .normal }
        var view = cached
        view.pendingInterject = state.pending
        if let editable = state.editable {
            view.editableInterject = editable
        } else if state.pending == 0 && view.editableInterject != nil {
            view.editableInterject = 0
        }
        guard view != cached else { return .normal }
        macs[macId]?.agents[state.agentKey] = view
        publish()
        return .published
    }

    func onInterjectConsumed(_ macId: String, _ message: InterjectConsumed) {
        emit(.interjectConsumed(macId: macId, agentKey: message.agentKey))
    }

    public func sendInterject(
        macId: String, agentKey: String, text: String, files: [UploadSource], clientMsgId: String?,
        progress: @escaping @Sendable (Double) -> Void
    ) async throws -> InterjectOutcome {
        guard macs[macId]?.sync == .synced else { throw BackendError.macOffline }
        let id = clientMsgId ?? Bytes.newMsgId()
        let uploadScopeKey = "\(macId)|\(agentKey)|\(id)"
        var uploadIds: [String] = []
        for (index, file) in files.enumerated() {
            let done = Double(index)
            let total = Double(files.count)
            let priorUploadAt = file.draftAttachmentId.flatMap { interjectUploadedIds[uploadScopeKey]?[$0] }
            if let draftId = file.draftAttachmentId,
               let uploadedAt = priorUploadAt,
               clock.now().timeIntervalSince(uploadedAt) < Self.interjectUploadCacheTTL {
                uploadIds.append(draftId)
                progress((done + 1) / total)
                continue
            }
            let uploadId: String
            do {
                uploadId = try await performUpload(
                    macId: macId, scope: UploadScope(agentKey: agentKey), source: file,
                    progress: { fraction in progress((done + fraction) / total) }
                )
            } catch BackendError.unavailable(let reason)
                where (reason == "internal" || reason == "invalid") && clientMsgId != nil && priorUploadAt != nil {
                // Older Macs reject an already-consumed upload path with "internal", and newer Macs
                // return "invalid" if the recipient already modified/removed the consumed file. Still
                // send InterjectSend under the same clientMsgId so the gateway journal can replay it.
                uploadId = file.draftAttachmentId!
                progress((done + 1) / total)
            }
            if clientMsgId != nil {
                interjectUploadedIds[uploadScopeKey, default: [:]][uploadId] = clock.now()
            }
            uploadIds.append(uploadId)
        }
        let message = InterjectSend(clientMsgId: id, agentKey: agentKey, text: text, files: uploadIds)
        guard interjectBoxes[id] == nil else { throw BackendError.unavailable("busy") }
        interjectBoxes[id] = ReplyMailbox(owner: macId)
        defer {
            interjectBoxes[id] = nil
            cancelTimer("iack." + id)
        }
        guard await send(message, to: macId) else { throw BackendError.macOffline }
        let ack = try await nextInterjectAck(id)
        interjectUploadedIds[uploadScopeKey] = nil
        if ack.status == "rejected" {
            let reason = ack.reason ?? "rejected"
            if !["desktopUnknown", "controlUnknown", "interrupted", "conflict", "terminalLeftover"].contains(reason) {
                for uploadId in uploadIds {
                    await send(UploadCancel(uploadId: uploadId), to: macId)
                }
            }
            throw BackendError.rejected(reason)
        }
        return InterjectOutcome(status: ack.status, pending: Int(ack.pending), notificationRegistered: ack.notificationRegistered)
    }

    func nextInterjectAck(_ id: String) async throws -> InterjectAck {
        if let queued = interjectBoxes[id]?.popReply() { return queued }
        after("iack." + id, Self.interjectAckTimeout) { engine in await engine.failInterjectWait(id, with: BackendError.timedOut) }
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (cont: CheckedContinuation<InterjectAck, Error>) in
                if interjectBoxes[id] != nil {
                    interjectBoxes[id]?.waiter = cont
                } else {
                    cont.resume(throwing: BackendError.cancelled)
                }
            }
        } onCancel: {
            Task { await self.failInterjectWait(id, with: BackendError.cancelled) }
        }
    }

    func failInterjectWait(_ id: String, with error: BackendError) {
        interjectBoxes[id]?.fail(error)
    }

    public func clearInterject(macId: String, agentKey: String) async throws -> Int {
        let clear = InterjectClear(clientMsgId: Bytes.newMsgId(), agentKey: agentKey)
        let state = try await interjectStateRequest(macId: macId, agentKey: agentKey, id: clear.clientMsgId, message: clear)
        return Int(state.pending)
    }

    public func queryInterject(macId: String, agentKey: String, editable: Bool, take: Bool, clientMsgId: String? = nil) async throws -> InterjectInfo {
        let id = clientMsgId ?? Bytes.newMsgId()
        let query = InterjectQuery(agentKey: agentKey, editable: editable, take: take, clientMsgId: id)
        let state = try await interjectStateRequest(macId: macId, agentKey: agentKey, id: id, message: query)
        return InterjectInfo(
            pending: Int(state.pending), text: state.text, editable: state.editable.map(Int.init),
            revision: state.revision, recalled: state.recalled.map(Int.init)
        )
    }

    func interjectStateRequest<M: WireMessage>(macId: String, agentKey: String, id: String, message: M) async throws -> InterjectState {
        guard macs[macId]?.sync == .synced else { throw BackendError.macOffline }
        let key = AgentItem.key(macId, agentKey)
        guard interjectStateByIdBoxes[id] == nil else { throw BackendError.unavailable("busy") }
        interjectStateByIdBoxes[id] = ReplyMailbox(owner: macId)
        interjectStateBoxes[key, default: []].insert(id)
        defer {
            interjectStateByIdBoxes[id] = nil
            interjectStateBoxes[key]?.remove(id)
            if interjectStateBoxes[key]?.isEmpty == true { interjectStateBoxes[key] = nil }
            cancelTimer("istate." + id)
        }
        guard await send(message, to: macId) else { throw BackendError.macOffline }
        return try await nextInterjectState(id)
    }

    func nextInterjectState(_ id: String) async throws -> InterjectState {
        if let queued = interjectStateByIdBoxes[id]?.popReply() { return queued }
        after("istate." + id, Self.interjectStateTimeout) { engine in await engine.failInterjectStateWait(id, with: BackendError.timedOut) }
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (cont: CheckedContinuation<InterjectState, Error>) in
                if interjectStateByIdBoxes[id] != nil {
                    interjectStateByIdBoxes[id]?.waiter = cont
                } else {
                    cont.resume(throwing: BackendError.cancelled)
                }
            }
        } onCancel: {
            Task { await self.failInterjectStateWait(id, with: BackendError.cancelled) }
        }
    }

    func failInterjectStateWait(_ id: String, with error: BackendError) {
        interjectStateByIdBoxes[id]?.fail(error)
    }

    /// Fails the waiters of the interjections of a Mac that went away (all Macs when `macId` is `nil`).
    func failInterjects(for macId: String?, with error: BackendError) {
        if let macId, error == .unknownMac {
            interjectUploadedIds = interjectUploadedIds.filter { !$0.key.hasPrefix(macId + "|") }
        }
        for (id, box) in interjectBoxes where macId == nil || box.owner == macId {
            interjectBoxes[id]?.fail(error)
        }
        for (id, box) in interjectStateByIdBoxes where macId == nil || box.owner == macId {
            // A waiter means the request went out. Losing the reply must keep the recall ID.
            interjectStateByIdBoxes[id]?.fail(error == .macOffline ? BackendError.timedOut : error)
        }
    }
}
