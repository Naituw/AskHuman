import Foundation
import AHProtocol
import AHStore

// Requests: what the Macs send into the inbox, and how answers and confirmations travel back
// (plan §3.4, §3.5). Submissions go through the outbox: persisted, sent under a client message
// id, acknowledged by the Mac, and retried under the same id.

extension OutboxItem {
    var requestIds: [String] {
        switch kind {
        case .answer, .confirm: return subject.map { [$0] } ?? []
        case .noteAckBatch: return (try? AHJSON.value(NoteAckBatch.self, from: body))?.requestIds ?? []
        case .interject, .task: return []
        }
    }
}

extension PhoneEngine {
    private func removeSubmission(_ id: String) {
        outbox[id] = nil
        store.removeOutbox(id)
        cancelTimer("ack." + id)
    }

    private func hasRemainingRequest(_ item: OutboxItem) -> Bool {
        item.requestIds.contains { requests[CachedRequest.key(item.macId, $0)] != nil }
    }

    /// How long a submission waits for the Mac's acknowledgement before it is shown as failed.
    static let ackTimeout: TimeInterval = 30

    // MARK: inbound

    func onInboxSnapshot(_ macId: String, _ snapshot: InboxSnapshot) async {
        guard var mac = macs[macId], snapshot.epoch == mac.epoch else { return }
        if let last = mac.inboxRev, snapshot.rev < last { return }
        mac.inboxRev = snapshot.rev
        mac.sync = .synced
        let recoveredUpdate = mac.recoveringUpdate && mac.presence?.u != "updating" && mac.presence?.u != "recovering"
        if recoveredUpdate {
            mac.recoveringUpdate = false
            cancelTimer("update.timeout." + macId)
        }
        macs[macId] = mac
        let now = clock.now()

        let remote = Dictionary(snapshot.items.map { ($0.id, $0) }, uniquingKeysWith: { _, last in last })
        // Index any matching inline request bodies carried by the snapshot so newest small cards
        // hydrate immediately without waiting on `request.get -> request.full` round trips.
        var inlineById: [String: RequestView] = [:]
        for view in snapshot.inlineViews ?? [] {
            if let summary = remote[view.id], summary.kind == view.kind, summary.contentHash == view.contentHash {
                inlineById[view.id] = view
            }
        }
        // Requests that ended while we were away. One we answered stays until the Mac's reply to
        // that answer arrives (its journal knows who won, even for a request that is gone).
        for (key, runtime) in requests where runtime.cached.macId == macId && remote[runtime.cached.requestId] == nil {
            let hasSubmission = outbox.values.contains { $0.macId == macId && $0.requestIds.contains(runtime.cached.requestId) }
            if !hasSubmission { finish(key, outcome: .ended, by: nil) }
        }
        var fetch: [String] = []
        var inlineAckKeys: [String] = []
        // Snapshots restore inbox state; only ordered request.new deltas announce arrivals.
        for summary in snapshot.items {
            let key = CachedRequest.key(macId, summary.id)
            if var runtime = requests[key] {
                runtime.cached.summary = summary
                var dirty = false
                if runtime.cached.removedForNow {
                    // The Mac is back and the request is still waiting on it: it returns, with the dot of a request
                    // that is new to the list but without an arrival. One that went out meanwhile (a submission is
                    // being sent again) has no dot: nothing is left for the user to read.
                    runtime.cached.removedForNow = false
                    if case .pending = runtime.state { runtime.cached.unread = true }
                    dirty = true
                }
                // A view an older app stored lost the fields that app did not know (a note's `async` and reply mode), and the
                // Mac's hash cannot tell: what was stored under an older model is read again, once.
                if runtime.cached.view?.contentHash != summary.contentHash || runtime.cached.model < CachedRequest.currentModel {
                    if let inlined = inlineById[summary.id] {
                        runtime.cached.view = inlined
                        runtime.cached.model = CachedRequest.currentModel
                        runtime.cached.acked = false
                        macs[macId]?.ackSent.remove(summary.id)
                        dirty = true
                        inlineAckKeys.append(key)
                    } else {
                        fetch.append(summary.id)
                    }
                } else if !runtime.cached.acked || macs[macId]?.ackSent.contains(summary.id) != true {
                    // Valid body is cached, but either its receipt was not published or this is a new Mac session.
                    inlineAckKeys.append(key)
                }
                requests[key] = runtime
                if dirty { store.saveRequest(runtime.cached) }
            } else {
                let inlined = inlineById[summary.id]
                var cached = CachedRequest(
                    macId: macId, requestId: summary.id, summary: summary, view: inlined, receivedAt: now
                )
                cached.unread = true
                requests[key] = RequestRuntime(cached: cached, state: .pending)
                store.saveRequest(cached)
                if inlined != nil {
                    inlineAckKeys.append(key)
                } else {
                    fetch.append(summary.id)
                }
            }
        }
        for item in outbox.values where item.macId == macId && item.kind == .noteAckBatch {
            if !hasRemainingRequest(item) {
                removeSubmission(item.id)
            } else if mac.caps?.batchNoteAck != true {
                downgradeBatch(item, remote: remote)
            }
        }
        // Publish the updated inbox immediately so SwiftUI renders before any outbound PUBACK RTTs.
        publish()
        maybeAutoConnectDirect(macId)
        // Prioritize the currently open / notification-tapped request first, then newest-first.
        let orderedFetch = prioritizedFetchOrder(macId: macId, ids: fetch)
        // Snapshot outbox IDs synchronously with the snapshot so submissions added later are not
        // hijacked by this snapshot's deferred outbound task, while still re-reading live entries
        // right before transmission so discarded or already-acknowledged entries are never sent.
        let pendingOutboxIds = outbox.values
            .filter { $0.macId == macId && timers["ack." + $0.clientMsgId] == nil }
            .sorted { $0.createdAt < $1.createdAt }
            .map(\.clientMsgId)
        let epoch = macs[macId]?.epoch
        Task { [weak self] in
            await self?.runPostSnapshotOutbound(
                macId: macId, epoch: epoch, fetch: orderedFetch, pendingOutboxIds: pendingOutboxIds,
                inlineAckKeys: inlineAckKeys, recoveredUpdate: recoveredUpdate
            )
        }
    }

    public func prioritizeRequest(macId: String, requestId: String) async {
        priorityRequestKey = CachedRequest.key(macId, requestId)
    }

    private func prioritizedFetchOrder(macId: String, ids: [String]) -> [String] {
        guard ids.count > 1 else { return ids }
        let priority = priorityRequestKey
        return ids.sorted { lhs, rhs in
            let lhsKey = CachedRequest.key(macId, lhs)
            let rhsKey = CachedRequest.key(macId, rhs)
            if lhsKey == priority { return true }
            if rhsKey == priority { return false }
            let lhsAt = requests[lhsKey]?.cached.summary.createdAt ?? 0
            let rhsAt = requests[rhsKey]?.cached.summary.createdAt ?? 0
            return lhsAt > rhsAt
        }
    }

    private func runPostSnapshotOutbound(
        macId: String, epoch: String?, fetch: [String], pendingOutboxIds: [String],
        inlineAckKeys: [String], recoveredUpdate: Bool
    ) async {
        guard let epoch, macs[macId]?.epoch == epoch else { return }
        // Reserve fetching state and rate-limit slots synchronously in priority order so the
        // notification/opened target and newest cards always take the earliest send slots.
        var preparedFetches: [(id: String, send: PreparedSend)] = []
        for id in fetch {
            guard requests[CachedRequest.key(macId, id)] != nil,
                  macs[macId]?.epoch == epoch,
                  macs[macId]?.fetching.contains(id) == false
            else { continue }
            macs[macId]?.fetching.insert(id)
            if let prepared = prepareSend(RequestGet(requestId: id), to: macId) {
                preparedFetches.append((id, prepared))
            } else {
                macs[macId]?.fetching.remove(id)
            }
        }
        // Dispatch the highest-priority request first when a notification/open target is first,
        // then pipeline remaining prepared request.get publishes concurrently.
        if !preparedFetches.isEmpty {
            let startIdx: Int
            if preparedFetches.count > 1,
               CachedRequest.key(macId, preparedFetches[0].id) == priorityRequestKey
            {
                let first = preparedFetches[0]
                if await publishPrepared(first.send) == false {
                    clearFetching(macId: macId, requestId: first.id)
                }
                startIdx = 1
            } else {
                startIdx = 0
            }
            if startIdx < preparedFetches.count {
                await withTaskGroup(of: Void.self) { group in
                    for item in preparedFetches[startIdx...] {
                        group.addTask { [weak self] in
                            guard let self else { return }
                            if await self.publishPrepared(item.send) == false {
                                await self.clearFetching(macId: macId, requestId: item.id)
                            }
                        }
                    }
                }
            }
        }
        guard macs[macId]?.epoch == epoch else { return }
        for id in pendingOutboxIds {
            guard macs[macId]?.epoch == epoch else { return }
            guard let live = outbox[id], timers["ack." + id] == nil else { continue }
            await transmit(live)
        }
        guard macs[macId]?.epoch == epoch else { return }
        let seenIds = requests.values
            .filter { $0.cached.macId == macId && !$0.cached.unread }
            .map { $0.cached.requestId }
        let shouldResumeTransfers = recoveredUpdate || resumeTransfersOnSync.remove(macId) != nil
        // Tell the Mac which requests are already read, ack newly inlined bodies, and publish fg:1 presence concurrently.
        await withTaskGroup(of: Void.self) { group in
            for ackKey in inlineAckKeys {
                group.addTask { [weak self] in
                    await self?.acknowledge(ackKey)
                }
            }
            for requestId in seenIds {
                group.addTask { [weak self] in
                    await self?.tellSeen(macId, requestId: requestId)
                }
            }
            if shouldResumeTransfers {
                group.addTask { [weak self] in
                    await self?.resumeTransfers(macId)
                }
            }
            if !isDirectMac(macId) {
                group.addTask { [weak self] in
                    await self?.ensureForegroundPresence()
                }
            }
        }
    }

    private func clearFetching(macId: String, requestId: String) {
        macs[macId]?.fetching.remove(requestId)
    }

    func fetchFull(_ macId: String, requestId: String) async {
        // One question per request at a time, and only inside the session: a snapshot being worked through
        // when the link went away has nobody left to ask.
        guard requests[CachedRequest.key(macId, requestId)] != nil, macs[macId]?.epoch != nil,
              macs[macId]?.fetching.contains(requestId) == false
        else { return }
        macs[macId]?.fetching.insert(requestId)
        // A question that could not go out has no answer to wait for.
        if await send(RequestGet(requestId: requestId), to: macId) == false { macs[macId]?.fetching.remove(requestId) }
    }

    func onRequestNew(_ macId: String, _ message: RequestNew) async {
        guard var mac = macs[macId], mac.epoch != nil else { return }
        // Deltas apply in order: a repeat is dropped, a gap asks for a fresh snapshot.
        guard let last = mac.inboxRev else {
            await requestResync(macId, stream: "inbox")
            return
        }
        if message.rev <= last { return }
        if message.rev != last + 1 {
            await requestResync(macId, stream: "inbox")
            return
        }
        mac.inboxRev = message.rev
        macs[macId] = mac

        let view = message.request
        let key = CachedRequest.key(macId, view.id)
        let summary = summarize(view)
        if var existing = requests[key] {
            existing.cached.summary = summary
            if message.full {
                existing.cached.view = view
                existing.cached.model = CachedRequest.currentModel
            }
            requests[key] = existing
        } else {
            let cached = CachedRequest(
                macId: macId, requestId: view.id, summary: summary, view: message.full ? view : nil, receivedAt: clock.now()
            )
            requests[key] = RequestRuntime(cached: cached, state: .pending)
            if foreground { emit(.requestArrived(macId: macId, requestId: view.id, glowOnly: view.isQuietNote)) }
        }
        persistRequest(key)
        // Publish immediately so SwiftUI renders the new request before waiting on outbound PUBACK.
        publish()
        let isFull = message.full
        let reqId = view.id
        Task { [weak self] in
            if isFull {
                await self?.acknowledge(key)
            } else {
                await self?.fetchFull(macId, requestId: reqId)
            }
        }
    }

    func onRequestFull(_ macId: String, _ message: RequestFull) async {
        let view = message.request
        macs[macId]?.fetching.remove(view.id)
        let key = CachedRequest.key(macId, view.id)
        guard var runtime = requests[key] else { return }
        // Ignore a late stale `request.full` if the request already holds a newer hydrated body.
        if let existing = runtime.cached.view, existing.contentHash == runtime.cached.summary.contentHash,
           view.contentHash != runtime.cached.summary.contentHash
        {
            return
        }
        runtime.cached.view = view
        runtime.cached.model = CachedRequest.currentModel
        runtime.cached.summary = summarize(view, size: runtime.cached.summary.size)
        requests[key] = runtime
        persistRequest(key)
        // Publish full body to SwiftUI immediately before sending request.ack over MQTT.
        publish()
        Task { [weak self] in
            await self?.acknowledge(key)
        }
    }

    func onRequestResolved(_ macId: String, _ message: RequestResolved) async {
        guard var mac = macs[macId], mac.epoch != nil else { return }
        guard let last = mac.inboxRev else {
            await requestResync(macId, stream: "inbox")
            return
        }
        if message.rev <= last { return }
        if message.rev != last + 1 {
            mac.inboxRev = last
            macs[macId] = mac
            await requestResync(macId, stream: "inbox")
            return
        }
        mac.inboxRev = message.rev
        macs[macId] = mac
        let key = CachedRequest.key(macId, message.requestId)
        guard let request = requests[key] else { return }
        let outcome: HistoryOutcome
        switch message.how {
        case "answered": outcome = .answered
        case "cancelled": outcome = .cancelled
        case "expired": outcome = .expired
        case "answeredElsewhere": outcome = .answeredElsewhere
        default: outcome = .ended
        }
        if let by = message.by {
            finish(key, outcome: outcome, by: by)
            return
        }
        var choice: String?
        var input: String?
        if outcome == .answered {
            let submissions = outbox.values.lazy.filter { $0.macId == macId && $0.requestIds.contains(message.requestId) }
            // Only the answer ack identifies the winning envelope and whether it sent an answer or a cancellation.
            if submissions.contains(where: { $0.kind == .answer || $0.kind == .noteAckBatch }) { return }
            if let item = submissions.first, let decide = try? AHJSON.value(ConfirmDecide.self, from: item.body) {
                input = decide.input
                if let index = decide.wireIndex, let confirm = request.cached.view?.confirm {
                    choice = confirm.choices.first { $0.wireIndex == index }?.label
                }
            }
        }
        finish(key, outcome: outcome, by: nil, confirmChoice: choice, confirmInput: input)
    }

    /// Tells the Mac the request is stored on the phone (so no push is needed).
    func acknowledge(_ key: String) async {
        guard let runtime = requests[key] else { return }
        let requestId = runtime.cached.requestId
        let macId = runtime.cached.macId
        if runtime.cached.acked, macs[macId]?.ackSent.contains(requestId) == true { return }
        let expectedHash = runtime.cached.view?.contentHash
        let expectedSession = macs[macId]?.sessionSeq
        guard await send(RequestAck(requestId: requestId), to: macId) else { return }
        // Persist acked only after publication succeeds, and track per-session delivery so a fresh
        // Mac handshake replays the idempotent receipt if the Mac's clean session dropped before arrival.
        guard var live = requests[key], live.cached.view?.contentHash == expectedHash else { return }
        if let expectedSession, macs[macId]?.sessionSeq == expectedSession {
            macs[macId]?.ackSent.insert(requestId)
        }
        let needsPersist = !live.cached.acked
        live.cached.acked = true
        requests[key] = live
        if needsPersist { persistRequest(key) }
    }

    func persistRequest(_ key: String) {
        guard let runtime = requests[key] else { return }
        store.saveRequest(runtime.cached)
    }

    func summarize(_ view: RequestView, size: UInt64 = 0) -> RequestSummary {
        RequestSummary(
            id: view.id, kind: view.kind, project: view.project, agent: view.agent, sessionTitle: view.sessionTitle,
            createdAt: view.createdAt, preview: view.previewLine, contentHash: view.contentHash, size: size
        )
    }

    // MARK: finishing

    /// Moves a request out of the inbox into the local history.
    func finish(
        _ key: String, outcome: HistoryOutcome, by: String?, answers: [AnswerItem] = [], annotations: [AnnotationItem] = [],
        attachmentAnnotations: [AttachmentAnnotationGroup] = [],
        confirmChoice: String? = nil, confirmInput: String? = nil
    ) {
        guard let entry = historyEntry(key, outcome: outcome, by: by, answers: answers, annotations: annotations,
                                       attachmentAnnotations: attachmentAnnotations, confirmChoice: confirmChoice,
                                       confirmInput: confirmInput) else { return }
        store.appendHistory(entry, now: clock.now())
        let event = settleMember(entry)
        emit(.requestFinished(macId: event.macId, requestId: event.requestId, outcome: outcome,
                              by: by, receivedOnly: event.receivedOnly))
    }

    private func historyEntry(
        _ key: String, outcome: HistoryOutcome, by: String?, answers: [AnswerItem] = [], annotations: [AnnotationItem] = [],
        attachmentAnnotations: [AttachmentAnnotationGroup] = [],
        confirmChoice: String? = nil, confirmInput: String? = nil
    ) -> HistoryEntry? {
        guard let cached = requests[key]?.cached else { return nil }
        let name = macs[cached.macId]?.record.displayName ?? ""
        let view = cached.view ?? Self.placeholderView(for: cached.summary)
        return HistoryEntry(
            id: key, macId: cached.macId, macName: name, request: view, outcome: outcome, by: by, answers: answers,
            annotations: annotations, attachmentAnnotations: attachmentAnnotations,
            confirmChoice: confirmChoice, confirmInput: confirmInput,
            receivedAt: cached.receivedAt, finishedAt: clock.now()
        )
    }

    private func settleMember(_ entry: HistoryEntry, preservingOutboxId: String? = nil) -> RequestFinishedEvent {
        requests[entry.id] = nil
        macs[entry.macId]?.fetching.remove(entry.request.id)
        macs[entry.macId]?.seenSent.remove(entry.request.id)
        macs[entry.macId]?.ackSent.remove(entry.request.id)
        for item in outbox.values where item.macId == entry.macId && item.requestIds.contains(entry.request.id) {
            if item.id != preservingOutboxId && !hasRemainingRequest(item) { removeSubmission(item.id) }
        }
        store.removeRequest(macId: entry.macId, requestId: entry.request.id)
        store.removeDraftInBackground(key: entry.id)
        historyRevision += 1
        return RequestFinishedEvent(macId: entry.macId, requestId: entry.request.id, outcome: entry.outcome,
                                    by: entry.by, receivedOnly: entry.isNoteReceivedOnly)
    }

    static func placeholderView(for summary: RequestSummary) -> RequestView {
        RequestView(
            id: summary.id, kind: summary.kind, createdAt: summary.createdAt, agent: summary.agent, project: summary.project,
            sessionTitle: summary.sessionTitle, source: "", contentHash: summary.contentHash,
            ask: summary.kind == "ask"
                ? AskView(isMarkdown: false, message: MessageView(text: summary.preview, files: []), questions: [], selectOnly: false, single: false)
                : nil
        )
    }

    // MARK: user actions

    public func requestState(id: String) -> RequestState? { requests[id]?.state }

    /// Takes a request off the lists of the phone until its Mac is back (docs/specs/ios-offline-remove.md). Nothing is
    /// sent, so the Agent keeps waiting; the draft stays where it is; the next inbox snapshot of the Mac brings the
    /// request back if it is still there (`onInboxSnapshot`). Only while the Mac is known to be offline: a request of a
    /// reachable Mac is not stuck, and one removed then would stay away until a snapshot that may be a long way off.
    public func removeRequestForNow(macId: String, requestId: String) async {
        let key = CachedRequest.key(macId, requestId)
        guard var runtime = requests[key], !runtime.cached.removedForNow,
              let mac = macs[macId], link(of: mac) == .macOffline
        else { return }
        runtime.cached.removedForNow = true
        requests[key] = runtime
        persistRequest(key)
        publish()
    }

    public func markSeen(macId: String, requestId: String) async {
        let key = CachedRequest.key(macId, requestId)
        guard var runtime = requests[key] else { return }
        let refreshNote = runtime.cached.view?.ask?.isNote == true && macs[macId]?.sync == .synced
        if refreshNote, case .failed(_, let reason) = runtime.state, NoteReplyRejection(rawValue: reason) != nil {
            // Opening the page starts a fresh read of the mode; the previous refusal belonged to the last visit.
            runtime.state = .pending
        }
        let wasUnread = runtime.cached.unread
        runtime.cached.unread = false
        requests[key] = runtime
        if wasUnread {
            persistRequest(key)
        }
        await tellSeen(macId, requestId: requestId)
        if refreshNote { await fetchFull(macId, requestId: requestId) }
        publish()
    }

    /// Tells the Mac the user has seen the request, once per session. The user opens a request once, so
    /// this is the phone's to keep true: what could not be told (the Mac was away, the link was going
    /// down) or may not have been heard is told again when the next snapshot comes in.
    func tellSeen(_ macId: String, requestId: String) async {
        guard requests[CachedRequest.key(macId, requestId)] != nil, macs[macId]?.sync == .synced,
              macs[macId]?.seenSent.contains(requestId) == false
        else { return }
        macs[macId]?.seenSent.insert(requestId)
        if await send(RequestSeen(requestId: requestId), to: macId) == false { macs[macId]?.seenSent.remove(requestId) }
    }

    public func submitNoteAckBatch(macId: String, requestIds: [String]) async throws -> String {
        guard !requestIds.isEmpty, requestIds.count <= Wire.maxNoteAckBatch, Set(requestIds).count == requestIds.count
        else { throw BackendError.invalid("Invalid note batch.") }
        guard macs[macId]?.sync == .synced else { throw BackendError.macOffline }
        for id in requestIds {
            guard let request = requests[CachedRequest.key(macId, id)] else { throw BackendError.unknownRequest }
            guard request.cached.view?.ask?.isNote == true else { throw BackendError.invalid("Expected a note.") }
            if case .sending = request.state { throw BackendError.invalid("This request is already being sent.") }
        }
        if let existing = outbox.values.first(where: {
            $0.macId == macId && $0.kind == .noteAckBatch && $0.requestIds == requestIds
        }) {
            return await enqueue(existing)
        }
        let id = Bytes.newMsgId()
        let body = try AHJSON.tree(NoteAckBatch(clientMsgId: id, requestIds: requestIds))
        return await enqueue(OutboxItem(clientMsgId: id, macId: macId, kind: .noteAckBatch, subject: nil,
                                        type: NoteAckBatch.type, body: body, createdAt: clock.now()))
    }

    public func submitAnswer(
        macId: String, requestId: String, action: String, answers: [AnswerItem], todoIds: [String],
        directive: AnswerDirective?, annotations: [AnnotationItem],
        attachmentAnnotations: [AttachmentAnnotationGroup], wake: Bool
    ) async throws -> String {
        let key = CachedRequest.key(macId, requestId)
        guard let runtime = requests[key], runtime.cached.view?.ask != nil else { throw BackendError.unknownRequest }
        guard macs[macId]?.sync == .synced else { throw BackendError.macOffline }
        if case .sending = runtime.state { throw BackendError.invalid("This request is already being sent.") }
        var submit = AnswerSubmit(
            clientMsgId: "", requestId: requestId, action: action, answers: answers, todoIds: todoIds,
            directive: directive, annotations: annotations, attachmentAnnotations: attachmentAnnotations, wake: wake
        )
        if runtime.cached.view?.ask?.isNote == true {
            for item in outbox.values where item.macId == macId && item.subject == requestId {
                submit.clientMsgId = item.clientMsgId
                if try AHJSON.tree(submit) == item.body {
                    requests[key]?.state = .sending(clientMsgId: item.clientMsgId, since: clock.now())
                    await transmit(item)
                    return item.clientMsgId
                }
            }
        }
        let clientMsgId = Bytes.newMsgId()
        submit.clientMsgId = clientMsgId
        let body = try AHJSON.tree(submit)
        return await enqueue(
            OutboxItem(clientMsgId: clientMsgId, macId: macId, kind: .answer, subject: requestId, type: AnswerSubmit.type, body: body, createdAt: clock.now())
        )
    }

    public func submitConfirm(macId: String, requestId: String, wireIndex: Int?, dismiss: Bool, input: String?) async throws -> String {
        let key = CachedRequest.key(macId, requestId)
        guard let runtime = requests[key], runtime.cached.view?.confirm != nil else { throw BackendError.unknownRequest }
        guard macs[macId]?.sync == .synced else { throw BackendError.macOffline }
        if case .sending = runtime.state { throw BackendError.invalid("This request is already being sent.") }
        let clientMsgId = Bytes.newMsgId()
        let decide = ConfirmDecide(clientMsgId: clientMsgId, requestId: requestId, wireIndex: wireIndex, dismiss: dismiss, input: input)
        let body = try AHJSON.tree(decide)
        return await enqueue(
            OutboxItem(clientMsgId: clientMsgId, macId: macId, kind: .confirm, subject: requestId, type: ConfirmDecide.type, body: body, createdAt: clock.now())
        )
    }

    /// Stage all replacements before replay so the snapshot shows no partially converted batch.
    @discardableResult
    private func downgradeBatch(_ batch: OutboxItem, remote: [String: RequestSummary]? = nil) -> [OutboxItem] {
        removeSubmission(batch.id)
        return batch.requestIds.compactMap { requestId in
            let key = CachedRequest.key(batch.macId, requestId)
            guard let request = requests[key] else { return nil }
            if let remote, remote[requestId] == nil {
                if !handOffToRemainingSubmission(key: key, macId: batch.macId, requestId: requestId, excluding: batch.id) {
                    finish(key, outcome: .ended, by: nil)
                }
                return nil
            }
            guard request.state.submissionId == batch.id || request.state == .pending else { return nil }
            let id = "\(batch.id):\(requestId)"
            let answer = AnswerSubmit(clientMsgId: id, requestId: requestId, action: "send", answers: [AnswerItem(q: 0, sel: [0])])
            let item = OutboxItem(clientMsgId: id, macId: batch.macId, kind: .answer, subject: requestId,
                                  type: AnswerSubmit.type, body: try! AHJSON.tree(answer), createdAt: clock.now())
            stageSubmission(item)
            return item
        }
    }

    private func stageSubmission(_ item: OutboxItem) {
        outbox[item.clientMsgId] = item
        store.saveOutbox(item)
        for subject in item.requestIds {
            let key = CachedRequest.key(item.macId, subject)
            requests[key]?.rejectedNote = nil
            requests[key]?.state = .sending(clientMsgId: item.clientMsgId, since: clock.now())
        }
    }

    func enqueue(_ item: OutboxItem) async -> String {
        stageSubmission(item)
        publish()
        await transmit(item)
        return item.clientMsgId
    }

    /// Sends (or re-sends) an outbox item and starts its acknowledgement timer.
    func transmit(_ item: OutboxItem) async {
        let id = item.clientMsgId
        guard macs[item.macId]?.recoveringUpdate != true,
              var current = outbox[id],
              !transmittingOutboxIds.contains(id)
        else { return }
        transmittingOutboxIds.insert(id)
        defer { transmittingOutboxIds.remove(id) }
        current.attempts += 1
        outbox[id] = current
        store.saveOutbox(current)
        for subject in current.requestIds {
            let key = CachedRequest.key(current.macId, subject)
            if requests[key]?.state.submissionId == id {
                requests[key]?.state = .sending(clientMsgId: id, since: clock.now())
            }
        }
        let epoch = macs[current.macId]?.epoch
        let plain = Plain(t: current.type, ts: clock.nowMs(), b: current.body)
        let sent: Bool
        if let prepared = prepareSend(plain, to: current.macId) {
            let result = await tryDirectOrWaitForBroker(prepared) {
                outbox[id] != nil && macs[current.macId]?.recoveringUpdate != true && macs[current.macId]?.epoch == epoch
            }
            if result == .sent {
                sent = true
            } else {
                // Revalidate live outbox ownership and session epoch after throttling so a reply
                // discarded while waiting in the rate limiter is never handed to MQTT.
                guard outbox[id] != nil else { return }
                if macs[current.macId]?.recoveringUpdate == true {
                    publish()
                    return
                }
                if result == .aborted || macs[current.macId]?.epoch != epoch {
                    markFailed(id, reason: "not sent")
                    publish()
                    return
                }
                sent = await publishPayload(topic: prepared.topic, payload: prepared.bytes, retain: false, announce: prepared.announce)
            }
        } else {
            sent = false
        }
        guard outbox[id] != nil else { return }
        if sent {
            after("ack." + id, Self.ackTimeout) { engine in await engine.ackTimedOut(id) }
        } else {
            markFailed(id, reason: "not sent")
        }
        publish()
    }

    func ackTimedOut(_ clientMsgId: String) {
        if let item = outbox[clientMsgId], macs[item.macId]?.recoveringUpdate == true { return }
        markFailed(clientMsgId, reason: "timeout")
        publish()
    }

    func markFailed(_ clientMsgId: String, reason: String) {
        guard var item = outbox[clientMsgId] else { return }
        item.failure = reason
        outbox[clientMsgId] = item
        store.saveOutbox(item)
        for subject in item.requestIds {
            let key = CachedRequest.key(item.macId, subject)
            failRequest(key, item: item, reason: reason)
        }
    }

    public func retrySubmission(clientMsgId: String) async throws {
        if let item = outbox[clientMsgId] {
            guard macs[item.macId]?.sync == .synced else { throw BackendError.macOffline }
            if item.kind == .noteAckBatch, macs[item.macId]?.caps?.batchNoteAck != true {
                let replacements = downgradeBatch(item)
                publish()
                for replacement in replacements { await transmit(replacement) }
            } else {
                await transmit(item)
            }
        } else {
            guard let runtime = requests.values.first(where: { $0.state.submissionId == clientMsgId }),
                  let rejected = runtime.rejectedNote, rejected.clientMsgId == clientMsgId else { throw BackendError.unknownRequest }
            // The Mac can journal an invalid result. This is a new send and has no wake consent of its own.
            _ = try await submitAnswer(
                macId: runtime.cached.macId, requestId: rejected.requestId, action: rejected.action, answers: rejected.answers,
                todoIds: rejected.todoIds, directive: rejected.directive, annotations: rejected.annotations,
                attachmentAnnotations: rejected.attachmentAnnotations, wake: false
            )
        }
    }

    public func discardSubmission(clientMsgId: String) async {
        if outbox[clientMsgId] != nil { removeSubmission(clientMsgId) }
        // The request goes back to being answerable, whether or not the submission was still queued
        // (a rejected one is already gone from the outbox).
        for (key, runtime) in requests where runtime.state.submissionId == clientMsgId {
            requests[key]?.state = .pending
            requests[key]?.rejectedNote = nil
        }
        publish()
    }

    // MARK: acknowledgements

    @discardableResult
    func onNoteAckBatchAck(_ macId: String, _ ack: NoteAckBatchAck) async -> EventPublication {
        guard let item = outbox[ack.clientMsgId], item.macId == macId, item.kind == .noteAckBatch else { return .normal }
        let ids = item.requestIds
        var missing = Set(ids)
        let answers = [AnswerItem(q: 0, sel: [0])]
        var entries: [HistoryEntry] = []
        var acceptedCount: UInt64 = 0

        func reject(_ key: String, _ requestId: String, _ reason: String) {
            guard requests[key]?.state.submissionId == item.id else { return }
            let retryId = "\(item.id):\(requestId)"
            requests[key]?.rejectedNote = AnswerSubmit(clientMsgId: retryId, requestId: requestId, action: "send", answers: answers)
            requests[key]?.state = .failed(clientMsgId: retryId, reason: reason)
            emit(.submissionFailed(macId: macId, requestId: requestId, reason: reason))
        }

        for result in ack.results where missing.remove(result.requestId) != nil {
            let key = CachedRequest.key(macId, result.requestId)
            let outcome: HistoryOutcome
            switch result.status {
            case "accepted":
                acceptedCount += 1
                outcome = .answered
            case "lost", "expired":
                if handOffToRemainingSubmission(key: key, macId: macId, requestId: result.requestId, excluding: item.id) { continue }
                outcome = result.status == "lost" ? .answeredElsewhere : .expired
            default:
                reject(key, result.requestId, result.reason ?? result.status)
                continue
            }
            if let entry = historyEntry(key, outcome: outcome, by: outcome == .answeredElsewhere ? result.reason : nil,
                                        answers: outcome == .answered ? answers : []) {
                entries.append(entry)
            }
        }
        for id in ids where missing.contains(id) { reject(CachedRequest.key(macId, id), id, "invalid") }

        // Keep the cached requests and replay envelope intact until the entire history is durable.
        if !entries.isEmpty && !store.appendHistory(entries, now: clock.now()) {
            cancelTimer("ack." + item.id)
            markFailed(item.id, reason: "history write failed")
            publish()
            return .published
        }
        let finished = entries.map { settleMember($0, preservingOutboxId: item.id) }
        removeSubmission(item.id)

        var needsResync = false
        if let rev = ack.rev, let last = macs[macId]?.inboxRev, rev > last {
            if rev == last + acceptedCount {
                macs[macId]?.inboxRev = rev
            } else {
                needsResync = true
            }
        }
        if !finished.isEmpty { emit(.requestsFinished(finished)) }
        publish()
        if needsResync { await requestResync(macId, stream: "inbox") }
        return .published
    }

    func onAnswerAck(_ macId: String, _ ack: AnswerAck) async {
        guard let item = outbox[ack.clientMsgId], item.macId == macId, item.kind == .answer else { return }
        let key = CachedRequest.key(macId, item.subject ?? "")
        let submit = try? AHJSON.value(AnswerSubmit.self, from: item.body)
        if ack.status == "invalid", requests[key]?.state.submissionId == item.clientMsgId, requests[key]?.cached.view?.ask?.isNote == true {
            if let rejection = ack.reason.flatMap(NoteReplyRejection.init(rawValue:)) {
                requests[key]?.cached.view?.ask?.replyMode = rejection.mode.rawValue
                persistRequest(key)
            } else {
                requests[key]?.rejectedNote = submit
            }
        }
        resolveSubmission(
            item, status: ack.status, reason: ack.reason, answers: submit?.answers ?? [],
            annotations: submit?.annotations ?? [],
            attachmentAnnotations: submit?.attachmentAnnotations ?? [],
            cancelled: submit?.action == "cancel"
        )
    }

    func onConfirmAck(_ macId: String, _ ack: ConfirmAck) async {
        guard let item = outbox[ack.clientMsgId], item.macId == macId, item.kind == .confirm else { return }
        let decide = try? AHJSON.value(ConfirmDecide.self, from: item.body)
        let key = CachedRequest.key(macId, item.subject ?? "")
        var choice: String?
        if let index = decide?.wireIndex, let confirm = requests[key]?.cached.view?.confirm {
            choice = confirm.choices.first { $0.wireIndex == index }?.label
        }
        resolveSubmission(
            item, status: ack.status, reason: ack.reason, answers: [], cancelled: decide?.dismiss == true,
            confirmChoice: choice, confirmInput: decide?.input
        )
    }

    /// A negative ack settles only this envelope. A different attempt can still have an accepted receipt.
    private func handOffToRemainingSubmission(key: String, macId: String, requestId: String, excluding id: String) -> Bool {
        guard let remaining = outbox.values.filter({
            $0.macId == macId && $0.id != id && $0.requestIds.contains(requestId)
        }).max(by: { $0.createdAt < $1.createdAt }) else { return false }
        if requests[key]?.state.submissionId == id {
            if let failure = remaining.failure, timers["ack." + remaining.id] == nil {
                requests[key]?.state = .failed(clientMsgId: remaining.id, reason: failure)
            } else {
                requests[key]?.state = .sending(clientMsgId: remaining.id, since: clock.now())
            }
        }
        return true
    }

    func resolveSubmission(
        _ item: OutboxItem, status: String, reason: String?, answers: [AnswerItem], annotations: [AnnotationItem] = [],
        attachmentAnnotations: [AttachmentAnnotationGroup] = [],
        cancelled: Bool, confirmChoice: String? = nil, confirmInput: String? = nil
    ) {
        cancelTimer("ack." + item.clientMsgId)
        let key = CachedRequest.key(item.macId, item.subject ?? "")
        switch status {
        case "accepted":
            finish(
                key, outcome: cancelled ? .cancelled : .answered, by: nil, answers: answers, annotations: annotations,
                attachmentAnnotations: attachmentAnnotations,
                confirmChoice: confirmChoice, confirmInput: confirmInput
            )
        case "lost", "expired":
            if item.kind == .answer, let requestId = item.subject,
               handOffToRemainingSubmission(key: key, macId: item.macId, requestId: requestId, excluding: item.id) {
                removeSubmission(item.id)
                return
            }
            finish(key, outcome: status == "lost" ? .answeredElsewhere : .expired, by: nil)
        default:
            outbox[item.clientMsgId] = nil
            store.removeOutbox(item.clientMsgId)
            failRequest(key, item: item, reason: reason ?? status)
        }
    }

    private func failRequest(_ key: String, item: OutboxItem, reason: String) {
        guard let request = requests[key], request.state.submissionId == item.clientMsgId else { return }
        let failure = RequestState.failed(clientMsgId: item.clientMsgId, reason: reason)
        guard request.state != failure else { return }
        requests[key]?.state = failure
        emit(.submissionFailed(macId: item.macId, requestId: request.cached.requestId, reason: reason))
    }

    // MARK: history

    public func history() async -> [HistoryEntry] { store.history() }

    public func deleteHistory(id: String) async {
        store.removeHistory(id: id)
        historyRevision += 1
        publish()
    }

    public func clearHistory() async {
        store.clearHistory()
        historyRevision += 1
        publish()
    }
}
