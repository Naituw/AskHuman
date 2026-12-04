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
    var backgrounded = false
    var terminalIDs: Set<String> = []
    var questionFinish: FinishedRequest?
    var submittedQuestion = false
    var failures: [RequestPageCancelResult.Failure] = []
    var waiter: PageMemberWaiter?

    init(_ batch: RequestPageBatch) { self.batch = batch }

    var acceptedQuestion: FinishedRequest? {
        guard submittedQuestion, let end = questionFinish, end.outcome == batch.questionOutcome, end.by == nil else { return nil }
        return end
    }

    func finish(_ id: String, _ end: FinishedRequest) {
        terminalIDs.insert(id)
        if batch.questionID == id { questionFinish = end }
        if let waiter, waiter.item.id == id {
            let expected = batch.questionID == id ? batch.questionOutcome : .answered
            waiter.resolve(end.outcome == expected && end.by == nil ? .accepted : .ended)
        }
    }
}

extension AppStore {
    public func isSubmittingPage(_ visitID: String) -> Bool { pageSubmission?.batch.visitID == visitID }

    public func isCurrentPage(_ batch: RequestPageBatch) -> Bool {
        batch.epoch == requestNavigationEpoch && batch.visitID == noteVisit?.id
    }

    public var notePagePlan: NotePagePlan {
        NotePagePlan(members: noteVisit?.notes ?? [], composer: composer(for:), allowsAnnotations: noteAllowsAnnotations)
    }

    public func captureRequestPage(_ visit: NoteVisit, intent: RequestPageIntent = .answer) -> RequestPageBatch {
        var action = intent
        if intent == .answer, let question = visit.question, composer(for: question)!.directive != nil { action = .armed }
        var batch = RequestPageBatch(visitID: visit.id, epoch: requestNavigationEpoch, noteIDs: visit.notes.map(\.id),
                                     questionID: visit.question?.id, intent: action, questionSummary: visit.question?.summary)
        if intent == .cancel { batch.discardContents = discardContents(for: visit) }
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
    public func receiveAll(_ row: NoteGroupRow) async -> NotePageSendResult {
        let ids = row.members.map(\.id)
        guard let live = requestPages(state.inbox).rowByMemberID[row.id],
              live.members.map(\.id) == ids, canReceiveAll(live) else { return .paused }
        return await runPage(noteBatch(ids), wakeConsented: false, receivedOnly: true).result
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

    private func step(_ id: String, in batch: RequestPageBatch, wakeConsented: Bool) -> PageStep {
        let question = id == batch.questionID
        if hasEnded(id, operation: pageSubmission) {
            return question && batch.intent != .cancel ? .blocked(.paused) : .ended
        }
        guard let item = item(id: id) else { return .blocked(.paused) }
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
        return form.wouldAnswer(intent, takesTodos: macTakesPickedTodos(item.macId), offersDirectives: offersMenu)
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
        await runPage(batch, wakeConsented: wakeConsented, receivedOnly: false).result
    }

    public func hasUnfinishedCancellation(_ batch: RequestPageBatch) -> Bool {
        batch.ids.contains { !hasEnded($0, operation: pageSubmission) }
    }

    public func pageCancelBlock(_ batch: RequestPageBatch) -> NotePageSendResult? {
        pageSendBlock(batch)
    }

    public func cancelPage(_ batch: RequestPageBatch) async -> RequestPageCancelResult {
        await runPage(batch, wakeConsented: false, receivedOnly: false).cancellation
    }

    private func survivors(of operation: PageSubmission) -> RequestPageBatch? {
        let batch = operation.batch
        var remaining = batch
        let observing = pageSubmission ?? operation
        remaining.noteIDs.removeAll { hasEnded($0, operation: observing) }
        if let id = batch.questionID, hasEnded(id, operation: observing) {
            remaining.questionID = nil
            remaining.cancelledQuestion = operation.acceptedQuestion
        }
        let ids = Set(remaining.ids)
        remaining.discardContents = remaining.discardContents.filter { ids.contains($0.key) }
        return ids.isEmpty ? nil : remaining
    }

    private func runPage(_ batch: RequestPageBatch, wakeConsented: Bool, receivedOnly: Bool) async
        -> (result: NotePageSendResult, cancellation: RequestPageCancelResult) {
        // Leaving the screen may cancel the caller. The store owns the already authorized operation.
        await Task {
            let block = pageSendBlock(batch, wakeConsented: wakeConsented)
            let operation = PageSubmission(batch)
            let result: NotePageSendResult
            if let block {
                result = block
            } else {
                pageSubmission = operation
                if batch.intent == .cancel { clearRequestError(for: batch.visitID!) }
                result = await sendMembers(operation, wakeConsented: wakeConsented, receivedOnly: receivedOnly)
                pageSubmission = nil
            }
            let remaining = batch.intent == .cancel ? survivors(of: operation) : nil
            if block == nil, remaining == nil { settleQuestion(operation) }
            return (result, RequestPageCancelResult(blockedBeforeStart: block != nil, failures: operation.failures, survivors: remaining))
        }.value
    }

    private func mayContinue(_ operation: PageSubmission) -> Bool {
        if operation.backgrounded { return false }
        guard operation.batch.intent != .cancel, let id = operation.batch.questionID else { return true }
        return operation.questionFinish == nil && item(id: id) != nil
    }

    private func sendMembers(_ operation: PageSubmission, wakeConsented: Bool, receivedOnly: Bool) async -> NotePageSendResult {
        let batch = operation.batch
        for id in batch.ids {
            guard mayContinue(operation) else { return .paused }
            let result: PageMemberResult
            switch step(id, in: batch, wakeConsented: wakeConsented) {
            case .ended: result = .ended
            case .undeliverableReply:
                return receivedOnly ? .paused : .stopped(id: id, reason: NoteReplyRejection.unavailable.rawValue)
            case .offline:
                guard batch.intent == .cancel else { return .paused }
                result = .blocked(.stopped(id: id, reason: BackendError.macOffline.localizedDescription))
            case .blocked(let result): return result
            case .ready(let item, let form, let action):
                if receivedOnly, form.hasContent || (item.state != .pending && item.noteReplyRejection == nil) { return .paused }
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

    /// Called after an attachment upload, before the next upload or the envelope. This step owns the form's
    /// isSending and uploadProgress. Other cards can finish or change mode on either engine stream meanwhile.
    func canSubmitAfterUpload(_ operation: PageSubmission, item: InboxItem, form: AnswerComposer, action: AnswerComposer.NoteAction?) -> Bool {
        guard mayContinue(operation), let live = self.item(id: item.id), state.requestConnection(macId: item.macId) == .ready else { return false }
        if let action { return !operation.terminalIDs.contains(item.id) && noteAction(live, form) == action }
        return questionAllows(operation.batch, form: form, item: live)
    }

    private func sendMember(
        _ item: InboxItem, form: AnswerComposer, action: AnswerComposer.NoteAction?, operation: PageSubmission
    ) async -> PageMemberResult {
        let batch = operation.batch
        let waiter = PageMemberWaiter(item)
        operation.waiter = waiter
        defer { operation.waiter = nil }
        do {
            if action == nil, batch.intent == .cancel {
                try await cancel(item, epoch: batch.epoch)
                operation.submittedQuestion = true
            } else if action == nil, case .retry(let message) = batch.intent {
                try await retry(message, item: item, epoch: batch.epoch)
                operation.submittedQuestion = true
            } else {
                let preset: String? = if case .preset(let text) = batch.intent { text } else { nil }
                try await send(form, item: item, quickReply: preset, noteAction: action, epoch: batch.epoch, operation: operation)
            }
        } catch {
            if error as? BackendError == .unknownRequest, await backend.history().contains(where: { $0.id == item.id }) {
                waiter.resolve(.ended)
            } else if error as? BackendError == .unknownRequest, batch.intent != .cancel {
                waiter.resolve(.blocked(.paused))
            } else if !waiter.isResolved {
                reportRequestError(describeError?(error) ?? error.localizedDescription, for: batch.visitID ?? item.id)
                waiter.resolve(.blocked(.stopped(id: item.id, reason: error.localizedDescription)))
            }
        }
        return await waiter.value()
    }
}
