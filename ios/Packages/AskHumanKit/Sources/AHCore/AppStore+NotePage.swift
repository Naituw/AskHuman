import Foundation
import AHProtocol
import AHStore

public enum NotePageSendResult: Equatable, Sendable {
    case finished, needsWake, paused
    case stopped(id: String, reason: String)
}

public enum RequestPageIntent: Equatable, Sendable {
    case answer, preset(String), armed, retry(clientMsgId: String), cancel
}

/// The cards authorized by one tap, in submission order. A wake confirmation holds this same value.
public struct RequestPageBatch: Sendable {
    let visitID: String?
    let epoch: UInt64
    var noteIDs: [String]
    var questionID: String?
    let intent: RequestPageIntent
    var questionSummary: RequestSummary?
    /// Only a confirmed retry inherits the question's accepted cancellation. A fresh Cancel on the
    /// remaining notes starts with their ordinary completion, even when the earlier question was ours.
    var cancelledQuestion: FinishedRequest?
    var discardContents: [String: RequestCardDiscard] = [:]

    var ids: [String] { noteIDs + (questionID.map { [$0] } ?? []) }
    var allowsWakeConsent: Bool { questionID == nil && intent != .cancel }
    var ownsSettlement: Bool { questionSummary != nil }
    var questionOutcome: HistoryOutcome { intent == .cancel ? .cancelled : .answered }
}

enum PageMemberResult {
    case accepted, ended, blocked(NotePageSendResult)
}

/// An event can precede the return from upload or submit. Keep the first result for the send loop.
@MainActor
final class PageMemberWaiter {
    let item: InboxItem
    var clientMsgId: String?
    private var result: PageMemberResult?
    private var continuation: CheckedContinuation<PageMemberResult, Never>?

    init(_ item: InboxItem) { self.item = item }
    var isResolved: Bool { result != nil }

    func resolve(_ result: PageMemberResult) {
        guard self.result == nil else { return }
        self.result = result
        continuation?.resume(returning: result)
        continuation = nil
    }

    func value() async -> PageMemberResult {
        if let result { return result }
        return await withCheckedContinuation { continuation = $0 }
    }
}

/// The event stream follows these cards even if the reader opens a different visit.
@MainActor
final class PageSubmission {
    let batch: RequestPageBatch
    let receivedOnly: Bool
    var paused = false
    var terminalIDs: Set<String> = []
    var questionFinish: FinishedRequest?
    var submittedQuestion = false
    var acceptedAgentReply = false
    var failures: [RequestPageCancelResult.Failure] = []
    var acceptedAny = false
    var didAdvance = false
    var waiters: [String: PageMemberWaiter] = [:]

    init(_ batch: RequestPageBatch, receivedOnly: Bool) {
        self.batch = batch
        self.receivedOnly = receivedOnly
    }

    var acceptedQuestion: FinishedRequest? {
        guard submittedQuestion, let end = questionFinish, end.outcome == batch.questionOutcome, end.by == nil else { return nil }
        return end
    }

    func finish(_ id: String, _ end: FinishedRequest, receivedOnly: Bool) {
        terminalIDs.insert(id)
        if batch.questionID == id { questionFinish = end }
        if let waiter = waiters[id] {
            let expected = batch.questionID == id ? batch.questionOutcome : .answered
            let accepted = end.outcome == expected && end.by == nil
            if accepted, end.outcome == .answered, !receivedOnly {
                acceptedAgentReply = true
            }
            waiter.resolve(accepted ? .accepted : .ended)
        }
    }
}

extension AppStore {
    func reconcilePageWaiter() async {
        guard let operation = pageSubmission else { return }
        for waiter in operation.waiters.values where !waiter.isResolved {
            await reconcile(waiter, operation: operation)
        }
    }

    private func reconcile(_ waiter: PageMemberWaiter, operation: PageSubmission) async {
        guard let id = waiter.clientMsgId else { return }
        let requestID = waiter.item.id
        let downgraded = "\(id):\(waiter.item.requestId)"
        if case .sending(let current, _) = item(id: requestID)?.state, current == id || current == downgraded {
            waiter.clientMsgId = current
            return
        }
        // A conflated snapshot can still predate enqueue, or skip directly to an older envelope.
        // Read the current state before settling. Removal has its own ordered finish event.
        guard let current = await backend.requestState(id: requestID) else { return }
        switch current {
        case .sending(let message, _) where message == id || message == downgraded:
            waiter.clientMsgId = message
            return
        case .failed(let failedID, let reason):
            if failedID == downgraded { waiter.clientMsgId = failedID }
            let needsWake = failedID == waiter.clientMsgId && reason == NoteReplyRejection.needsWake.rawValue && operation.batch.allowsWakeConsent
            waiter.resolve(.blocked(needsWake ? .needsWake : .stopped(id: requestID, reason: reason)))
        case .pending, .sending:
            waiter.resolve(.blocked(.stopped(id: requestID, reason: "not sent")))
        }
    }

    public func isSubmittingPage(_ visitID: String) -> Bool { pageSubmission?.batch.visitID == visitID }

    public func isCurrentPage(_ batch: RequestPageBatch) -> Bool {
        batch.epoch == requestNavigationEpoch && batch.visitID == noteVisit?.id
    }

    public func primaryMode(for visit: NoteVisit, picker: RequestTodoPicker?, busy: Bool, ended: Bool) -> RequestPagePrimaryMode {
        guard !busy, !ended else { return .ordinary }
        if finishesOpenReply(in: visit) { return .finishReply }
        return picker?.hasDraft == true ? .addTodo : .ordinary
    }

    func finishesOpenReply(in visit: NoteVisit) -> Bool {
        guard visit.isGroup, let note = visit.notes.first(where: { $0.id == visit.expandedID }) else { return false }
        let form = composer(for: note)!
        let reply = form.answers[0]
        return !reply.text.isEmpty || form.replyHasMarkedText || !reply.attachments.isEmpty
    }

    public var notePagePlan: NotePagePlan {
        NotePagePlan(members: noteVisit?.notes ?? [], composer: composer(for:), allowsAnnotations: noteAllowsAnnotations)
    }

    /// Whether the user has explicitly interacted with a note (expanded reply slot, draft reply,
    /// attachments, annotations, todo draft, or a failed retryable submission on it).
    public func hasInteractedWithNote(_ item: InboxItem, in visit: NoteVisit) -> Bool {
        if visit.expandedID == item.id { return true }
        if hasNoteComposerContent(for: item.id) { return true }
        if case .failed = item.state, item.noteReplyRejection == nil { return true }
        return false
    }

    /// Whether a note on the active visit has been seen in the viewport or interacted with.
    public func isNoteEligibleForVisit(_ item: InboxItem, in visit: NoteVisit) -> Bool {
        visit.isNoteSeen(item.id) || hasInteractedWithNote(item, in: visit)
    }

    /// Notes eligible to accompany the page's primary action.
    /// On a note-only page ("All received"), all notes in the visit are included.
    /// On a mixed page with a blocking question, only notes the user actually saw in the viewport
    /// or explicitly interacted with are included — unseen off-screen notes are never silently acked.
    public func eligibleNotes(for visit: NoteVisit) -> [InboxItem] {
        guard visit.question != nil else { return visit.notes }
        return visit.notes.filter { isNoteEligibleForVisit($0, in: visit) }
    }

    /// Updates per-note viewport visibility for the active visit from a settled, post-correction layout.
    /// Notes positioned at or after the first unsettled web body (`pendingWebIDs`) wait until those
    /// bodies finish laying out; notes strictly above the first pending body already have stable frames
    /// and can register as seen immediately.
    public func updateVisitNoteVisibility(
        for visitID: String, layout: RequestReadLayout, canMarkSeen: Bool, pendingWebIDs: Set<String> = []
    ) {
        guard var visit = noteVisit(for: visitID) else { return }
        let noteIDs = visit.notes.map(\.id)
        guard !noteIDs.isEmpty else {
            if !visit.unseenAboveNoteIDs.isEmpty {
                visit.updateNoteVisibility(visible: [], unseenAbove: [])
                noteVisit = visit
            }
            return
        }
        var effectiveSeen = visit.seenNoteIDs
        for note in visit.notes where hasInteractedWithNote(note, in: visit) {
            effectiveSeen.insert(note.id)
        }
        let settledNoteIDs: [String]
        if canMarkSeen {
            if let firstPendingIndex = visit.members.firstIndex(where: { pendingWebIDs.contains($0.id) }) {
                let stablePrefix = Set(visit.members[..<firstPendingIndex].map(\.id))
                settledNoteIDs = noteIDs.filter { stablePrefix.contains($0) }
            } else {
                settledNoteIDs = noteIDs
            }
        } else {
            settledNoteIDs = []
        }
        let newlyVisible = settledNoteIDs.isEmpty ? [] : layout.visibleNoteIDs(among: settledNoteIDs)
        effectiveSeen.formUnion(newlyVisible)
        let unseenAbove = layout.unseenNoteIDsAbove(among: noteIDs, seen: effectiveSeen)
        let nextSeen = visit.seenNoteIDs.union(newlyVisible)
        if nextSeen != visit.seenNoteIDs || unseenAbove != visit.unseenAboveNoteIDs {
            visit.updateNoteVisibility(visible: newlyVisible, unseenAbove: unseenAbove)
            noteVisit = visit
            recordSeenNotes(in: visit)
        }
    }

    /// Marks specific notes in the active visit as seen (used by headless unit tests).
    func markVisitNotesSeen(_ ids: [String], for visitID: String? = nil) {
        let targetID = visitID ?? noteVisit?.id
        guard let targetID, var visit = noteVisit(for: targetID) else { return }
        let beforeSeen = visit.seenNoteIDs
        let beforeAbove = visit.unseenAboveNoteIDs
        visit.markNotesSeen(ids)
        if visit.seenNoteIDs != beforeSeen || visit.unseenAboveNoteIDs != beforeAbove {
            noteVisit = visit
            recordSeenNotes(in: visit)
        }
    }

    public func captureRequestPage(_ visit: NoteVisit, intent: RequestPageIntent = .answer) -> RequestPageBatch {
        var action = intent
        if intent == .answer, let question = visit.question, composer(for: question)!.directive != nil { action = .armed }
        let notes = eligibleNotes(for: visit)
        let noteIDs = notes.map(\.id)
        var batch = RequestPageBatch(visitID: visit.id, epoch: requestNavigationEpoch, noteIDs: noteIDs,
                                     questionID: visit.question?.id, intent: action, questionSummary: visit.question?.summary)
        if intent == .cancel {
            var included = Set(noteIDs)
            if let qid = visit.question?.id { included.insert(qid) }
            batch.discardContents = discardContents(for: visit, includedIDs: included)
        }
        return batch
    }

    public func discardSummary(for batch: RequestPageBatch) -> RequestPageDiscardSummary {
        var summary = RequestPageDiscardSummary()
        for (id, content) in batch.discardContents where !hasEnded(id, operation: pageSubmission) {
            if id == batch.questionID { summary.questionCount += 1 } else { summary.noteCount += 1 }
            summary.counts.merge(content.counts, uniquingKeysWith: +)
        }
        return summary
    }

    /// A swipe authorizes acknowledgements for exactly the group the person saw.
    @discardableResult
    public func receiveAll(_ row: RequestPageRow) async -> NotePageSendResult {
        return await runPage(noteBatch(row.members.map(\.id)), wakeConsented: false, receiptRow: row).result
    }

    private func noteBatch(_ ids: [String]) -> RequestPageBatch {
        let visitID = noteVisit.flatMap { visit in ids.contains(where: visit.contains) ? visit.id : nil }
        return RequestPageBatch(visitID: visitID, epoch: requestNavigationEpoch, noteIDs: ids, questionID: nil, intent: .answer)
    }

    private enum PageStep {
        case ended, offline, undeliverableReply, blocked(NotePageSendResult)
        case ready(InboxItem, AnswerComposer, AnswerComposer.NoteAction?)
    }

    private func hasEnded(_ id: String, operation: PageSubmission?) -> Bool {
        operation?.terminalIDs.contains(id) == true || noteVisit?.terminalIDs.contains(id) == true
            || (item(id: id) == nil && history.contains { $0.id == id })
    }

    /// Hydration can move a still-pending card onto the sibling of the visit that captured it.
    private func reassigned(_ id: String, from batch: RequestPageBatch) -> Bool {
        guard item(id: id) != nil else { return false }
        if let visit = noteVisit, isCurrentPage(batch) { return !visit.admittedIDs.contains(id) }
        // The reader can leave while the authorized operation is waiting for an upload or acknowledgement.
        guard let question = batch.questionID, question != id else { return false }
        let rows = projectRequestPages(state.inbox, openVisit: noteVisit) { _ in false }.rowByMemberID
        return rows[question].map { !$0.members.contains { $0.id == id } } ?? false
    }

    private func step(_ id: String, in batch: RequestPageBatch, wakeConsented: Bool) -> PageStep {
        let question = id == batch.questionID
        if hasEnded(id, operation: pageSubmission) {
            return question && batch.intent != .cancel ? .blocked(.paused) : .ended
        }
        guard !reassigned(id, from: batch), let item = item(id: id) else { return .blocked(.paused) }
        if case .sending = item.state { return .blocked(.paused) }
        guard state.requestConnection(macId: item.macId) == .ready else { return .offline }
        guard let form = composer(for: item), form.uploadProgress == nil else { return .blocked(.paused) }
        if batch.intent == .cancel {
            return form.readyForSubmission ? .ready(item, form, question ? nil : .received) : .blocked(.paused)
        }
        guard form.canSend else { return .blocked(.paused) }
        if question {
            guard questionAllows(batch, form: form, item: item) else { return .blocked(.paused) }
            return .ready(item, form, nil)
        }
        let action = noteAction(item, form)
        if action == .received, form.noteAction(mode: .interject, allowsAnnotations: true) != .received {
            return .undeliverableReply
        }
        if action == .wake {
            if !batch.allowsWakeConsent { return .blocked(.stopped(id: id, reason: NoteReplyRejection.needsWake.rawValue)) }
            if !wakeConsented { return .blocked(.needsWake) }
        }
        return .ready(item, form, action)
    }

    private func noteAction(_ item: InboxItem, _ form: AnswerComposer) -> AnswerComposer.NoteAction {
        let mode = item.noteReplyRejection?.mode ?? item.view!.ask!.noteReplyMode
        return form.noteAction(mode: mode, allowsAnnotations: noteAllowsAnnotations(item))
    }

    private func questionAllows(_ batch: RequestPageBatch, form: AnswerComposer, item: InboxItem) -> Bool {
        let adding = projectPicker(for: batch.visitID!)?.hasDraft ?? hasTodoDraft(for: item.id)
        if adding { return false }
        let intent = batch.intent
        if case .retry(let id) = intent {
            guard case .failed(id, _) = item.state else { return false }
            return true
        }
        guard form.hasReachedEnd else { return false }
        let offersMenu = offersDirectives(for: item)
        if case .preset = intent, !offersMenu { return false }
        return form.wouldAnswer(intent, takesTodos: macTakesPickedTodos(item.macId),
                                takesAttachmentAnnotations: allowsAttachmentAnnotations(item), offersDirectives: offersMenu)
    }

    /// nil enables this page action. A note-only wake confirmation and a blocked card keep their own result.
    public func pageSendBlock(_ batch: RequestPageBatch, wakeConsented: Bool = false) -> NotePageSendResult? {
        guard !notePageBusy, state.foreground, !batch.ids.isEmpty else { return .paused }
        var firstBlock: NotePageSendResult?
        for id in batch.ids {
            switch step(id, in: batch, wakeConsented: wakeConsented) {
            case .undeliverableReply:
                if batch.questionID != nil { firstBlock = firstBlock ?? .stopped(id: id, reason: NoteReplyRejection.unavailable.rawValue) }
            case .offline: return .paused
            case .blocked(let reason):
                if reason == .paused { return .paused }
                firstBlock = firstBlock ?? reason
            case .ready, .ended: continue
            }
        }
        return firstBlock
    }

    public func sendPage(_ batch: RequestPageBatch, wakeConsented: Bool = false) async -> NotePageSendResult {
        await runPage(batch, wakeConsented: wakeConsented, receiptRow: nil).result
    }

    public func cancellationRetry(_ batch: RequestPageBatch) -> RequestPageBatch? {
        guard isCurrentPage(batch) else { return nil }
        return survivors(of: batch, observing: pageSubmission)
    }

    public func pageCancelBlock(_ batch: RequestPageBatch) -> NotePageSendResult? {
        pageSendBlock(batch)
    }

    public func cancelPage(_ batch: RequestPageBatch) async -> RequestPageCancelResult {
        await runPage(batch, wakeConsented: false, receiptRow: nil).cancellation
    }

    private func survivors(of batch: RequestPageBatch, observing operation: PageSubmission?, accepted: FinishedRequest? = nil) -> RequestPageBatch? {
        var remaining = batch
        func left(_ id: String) -> Bool { hasEnded(id, operation: operation) || reassigned(id, from: batch) }
        remaining.noteIDs.removeAll(where: left)
        if let id = batch.questionID, left(id) {
            remaining.questionID = nil
            remaining.cancelledQuestion = accepted
        }
        let ids = Set(remaining.ids)
        remaining.discardContents = remaining.discardContents.filter { ids.contains($0.key) }
        return ids.isEmpty ? nil : remaining
    }

    private func runPage(_ batch: RequestPageBatch, wakeConsented: Bool, receiptRow: RequestPageRow?) async
        -> (result: NotePageSendResult, cancellation: RequestPageCancelResult) {
        // Leaving the screen may cancel the caller. The store owns the already authorized operation.
        await Task {
            let block: NotePageSendResult?
            if let receiptRow, liveRow(matching: receiptRow).map(canReceiveAll) != true {
                block = .paused
            } else {
                block = pageSendBlock(batch, wakeConsented: wakeConsented)
            }
            let operation = PageSubmission(batch, receivedOnly: receiptRow != nil)
            let result: NotePageSendResult
            if let block {
                result = block
            } else {
                pageSubmission = operation
                if batch.intent == .cancel { clearRequestError(for: requestPageErrorOwner(for: batch.visitID!)) }
                result = await sendMembers(operation, wakeConsented: wakeConsented)
                pageSubmission = nil
            }
            let remaining = batch.intent == .cancel ? survivors(of: batch, observing: pageSubmission ?? operation, accepted: operation.acceptedQuestion) : nil
            if block == nil {
                if remaining == nil { settleQuestion(operation) }
                if operation.acceptedAny && !operation.didAdvance { sentTick += 1 }
                let outstanding = operation.waiters.compactMap { id, waiter -> String? in
                    guard !operation.terminalIDs.contains(id), let message = waiter.clientMsgId else { return nil }
                    return message
                }
                if !outstanding.isEmpty {
                    let group = UUID()
                    for message in outstanding { lateBatchGroups[message] = group }
                    if operation.acceptedAny { hapticFiredBatchGroups.insert(group) }
                }
            }
            return (result, RequestPageCancelResult(blockedBeforeStart: block != nil, failures: operation.failures, survivors: remaining))
        }.value
    }

    private func mayContinue(_ operation: PageSubmission) -> Bool {
        if operation.paused { return false }
        guard operation.batch.intent != .cancel, let id = operation.batch.questionID else { return true }
        return operation.questionFinish == nil && item(id: id) != nil
    }

    private func sendMembers(_ operation: PageSubmission, wakeConsented: Bool) async -> NotePageSendResult {
        let batch = operation.batch
        let ids = batch.ids
        var index = 0
        var continuation = false
        while index < ids.count {
            guard mayContinue(operation) else { return .paused }
            let id = ids[index]
            index += 1
            let continuesRun = continuation
            continuation = false
            let result: PageMemberResult
            switch step(id, in: batch, wakeConsented: wakeConsented) {
            case .ended: result = .ended
            case .undeliverableReply:
                return operation.receivedOnly ? .paused : .stopped(id: id, reason: NoteReplyRejection.unavailable.rawValue)
            case .offline:
                guard batch.intent == .cancel else { return .paused }
                result = .blocked(.stopped(id: id, reason: BackendError.macOffline.localizedDescription))
            case .blocked(let result): return result
            case .ready(let item, let form, let action):
                guard allowsReceipt(item, operation: operation) else { return .paused }
                if action == .received {
                    let modern = state.macs.first { $0.id == item.macId }?.caps.batchNoteAck == true
                    var run = [item]
                    // Look one card past the limit. A trailing singleton still uses the batch protocol,
                    // but every card beyond the boundary must pass step again after the previous ack.
                    while index < ids.count,
                          case .ready(let next, _, .received) = step(ids[index], in: batch, wakeConsented: wakeConsented),
                          next.macId == item.macId, allowsReceipt(next, operation: operation) {
                        if modern && run.count == Wire.maxNoteAckBatch {
                            continuation = true
                            break
                        }
                        run.append(next)
                        index += 1
                    }
                    if run.count > 1 || continuesRun {
                        if let block = await sendNoteAckBatch(run, modern: modern, operation: operation) { return block }
                        continue
                    }
                }
                result = await sendMember(item, form: form, action: action, operation: operation)
            }
            switch result {
            case .blocked(.stopped(let id, let reason)) where batch.intent == .cancel:
                operation.failures.append(.init(id: id, reason: reason))
            case .blocked(let reason): return reason
            case .ended:
                operation.terminalIDs.insert(id)
                // The question is last. Its external terminal satisfies Cancel and leaves the Send verdict paused.
                if id == batch.questionID { return .paused }
            case .accepted:
                // An older local envelope can win during this question's upload, before this batch enqueues.
                if id == batch.questionID, !operation.submittedQuestion { return .paused }
                if batch.intent == .cancel { discardCancelledDraft(for: id, departedWriter: batch.discardContents[id]?.departedWriter) }
            }
        }
        return .finished
    }

    private func allowsReceipt(_ item: InboxItem, operation: PageSubmission) -> Bool {
        !operation.receivedOnly || (!hasDraft(for: item) && (item.state == .pending || item.noteReplyRejection != nil))
    }

    private func sendNoteAckBatch(_ items: [InboxItem], modern: Bool, operation: PageSubmission) async -> NotePageSendResult? {
        let batch = operation.batch
        let waiters = items.map(PageMemberWaiter.init)
        for waiter in waiters {
            let id = waiter.item.id
            operation.waiters[id] = waiter
            submissionNavigationEpochs[id] = batch.epoch
            clearSubmissionError(for: id)
        }

        if modern {
            var pending = waiters
            while !pending.isEmpty {
                do {
                    let message = try await backend.submitNoteAckBatch(
                        macId: items[0].macId, requestIds: pending.map(\.item.requestId)
                    )
                    for waiter in pending { waiter.clientMsgId = message }
                    break
                } catch {
                    if error as? BackendError == .unknownRequest {
                        var survivors: [PageMemberWaiter] = []
                        for waiter in pending {
                            if await backend.requestState(id: waiter.item.id) == nil {
                                await submissionError(error, waiter: waiter, batch: batch)
                            } else {
                                survivors.append(waiter)
                            }
                        }
                        if survivors.count < pending.count {
                            pending = survivors
                            continue
                        }
                    }
                    for waiter in pending { await submissionError(error, waiter: waiter, batch: batch) }
                    break
                }
            }
        } else {
            // A slow publish must not delay dispatch of the other legacy envelopes.
            await withTaskGroup(of: Void.self) { group in
                for waiter in waiters {
                    group.addTask { @MainActor in
                        guard !waiter.isResolved else { return }
                        let item = waiter.item
                        do {
                            waiter.clientMsgId = try await self.backend.submitAnswer(
                                macId: item.macId, requestId: item.requestId, action: "send", answers: [AnswerItem(q: 0, sel: [0])]
                            )
                        } catch {
                            await self.submissionError(error, waiter: waiter, batch: batch)
                        }
                    }
                }
            }
        }
        await reconcilePageWaiter()
        var block: NotePageSendResult?
        for waiter in waiters {
            let id = waiter.item.id
            switch await waiter.value() {
            case .accepted:
                if batch.intent == .cancel { discardCancelledDraft(for: id, departedWriter: batch.discardContents[id]?.departedWriter) }
            case .ended:
                operation.terminalIDs.insert(id)
            case .blocked(.stopped(_, let reason)) where batch.intent == .cancel:
                operation.failures.append(.init(id: id, reason: reason))
            case .blocked(let reason):
                block = block ?? reason
            }
        }
        return block
    }

    /// Called after an attachment upload, before the next upload or the envelope. This step owns the form's
    /// isSending and uploadProgress. Other cards can finish or change mode on either engine stream meanwhile.
    func canSubmitAfterUpload(_ operation: PageSubmission, item: InboxItem, form: AnswerComposer, action: AnswerComposer.NoteAction?) -> Bool {
        guard mayContinue(operation), !reassigned(item.id, from: operation.batch), let live = self.item(id: item.id), state.requestConnection(macId: item.macId) == .ready else { return false }
        if let action { return !operation.terminalIDs.contains(item.id) && noteAction(live, form) == action }
        return questionAllows(operation.batch, form: form, item: live)
    }

    private func sendMember(
        _ item: InboxItem, form: AnswerComposer, action: AnswerComposer.NoteAction?, operation: PageSubmission
    ) async -> PageMemberResult {
        let batch = operation.batch
        let waiter = PageMemberWaiter(item)
        operation.waiters[item.id] = waiter
        do {
            if action == nil, batch.intent == .cancel {
                waiter.clientMsgId = try await cancel(item, epoch: batch.epoch)
            } else if action == nil, case .retry(let message) = batch.intent {
                try await retry(message, item: item, epoch: batch.epoch)
                waiter.clientMsgId = message
            } else {
                let preset: String? = if case .preset(let text) = batch.intent { text } else { nil }
                waiter.clientMsgId = try await send(form, item: item, quickReply: preset, noteAction: action, epoch: batch.epoch, operation: operation)
            }
            if action == nil { operation.submittedQuestion = waiter.clientMsgId != nil }
            await reconcilePageWaiter()
        } catch {
            await submissionError(error, waiter: waiter, batch: batch)
        }
        return await waiter.value()
    }

    private func submissionError(_ error: Error, waiter: PageMemberWaiter, batch: RequestPageBatch) async {
        let item = waiter.item
        if error as? BackendError == .unknownRequest, await backend.history().contains(where: { $0.id == item.id }) {
            waiter.resolve(.ended)
        } else if error as? BackendError == .unknownRequest, batch.intent != .cancel {
            waiter.resolve(.blocked(.paused))
        } else if !waiter.isResolved {
            let owner = batch.visitID.map(requestPageErrorOwner) ?? item.id
            reportRequestError(describeError?(error) ?? error.localizedDescription, for: owner)
            waiter.resolve(.blocked(.stopped(id: item.id, reason: error.localizedDescription)))
        }
    }
}
